//! Contest snapshot publication. Member markers precede the completion manifest.
use super::*;
use crate::names::Identifier;
use serde_json::Value as Json;
use std::io::Read;
use storage::WorkspaceGuard;

pub(in crate::archive) mod retirement;

const SID: &str = "c-20000101T000000000Z-0000000000000000";
const MEMBER_SID: &str = "p-20000101T000000000Z-0000000000000000";
const TIME: &str = "2000-01-01T00:00:00.000Z";
const HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

pub(super) struct Context {
    pub name: String,
    contest_id: String,
    label: Option<String>,
}
impl Context {
    pub fn values(&self) -> Vec<(&'static str, String)> {
        let mut values = vec![("contest_id", self.contest_id.clone())];
        if let Some(label) = &self.label {
            values.push(("label", label.clone()));
        }
        values
    }
}

pub(super) fn check_jobs(guard: &WorkspaceGuard<'_>) -> Result<(), Error> {
    for path in list(&guard.check_path(guard.root().join(".cpforge").join("runs"))?)? {
        let path = guard.check_path(path)?;
        if matches!(
            storage::job::probe(&path),
            storage::job::ProbeOutcome::Held | storage::job::ProbeOutcome::Failed(_)
        ) {
            return Err(Error::Workspace(format!("lease_held: {}", path.display())));
        }
    }
    Ok(())
}

fn json(value: &Value) -> Result<Json, Error> {
    wire::read::read_json(&encode(value)).map_err(|e| Error::Internal(e.to_string()))
}
fn value(value: &Json) -> Value {
    // This value was admitted by the dedicated JSON reader or constructed here.
    Value::Verbatim(serde_json::to_vec(value).expect("JSON value"))
}
fn bytes(root: &Path, path: &Path, limit: usize) -> Result<Vec<u8>, Error> {
    storage::checked_path(root, path, false)?;
    let directory = storage::StorageDirectory::open(path.parent().expect("record parent"))
        .map_err(|e| io(path, e))?;
    let mut result = Vec::new();
    directory
        .open_file(path.file_name().expect("record name"))
        .map_err(|e| io(path, e))?
        .take(limit as u64 + 1)
        .read_to_end(&mut result)
        .map_err(|e| io(path, e))?;
    if result.len() > limit {
        return Err(Error::Workspace(format!(
            "record_too_large: {}",
            path.display()
        )));
    }
    Ok(result)
}
fn read(root: &Path, path: &Path) -> Result<Json, Error> {
    wire::read::read_json(&bytes(root, path, manifest::BYTE_LIMIT)?)
        .map_err(|e| Error::Workspace(format!("{}: {e}", path.display())))
}
fn missing(path: &Path) -> Result<bool, Error> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(io(path, e)),
        Ok(_) => Ok(false),
    }
}
fn field<'a>(value: &'a Json, key: &str) -> Result<&'a str, Error> {
    value
        .get(key)
        .and_then(Json::as_str)
        .ok_or_else(|| Error::Workspace(format!("contest_record_invalid: {key}")))
}

struct Member {
    label: Option<String>,
    planned: Planned,
}
struct Plan {
    snapshot: publish::SnapshotPlan,
    members: Vec<Member>,
    document: Value,
    intent: Value,
}

fn plan_contest(args: &crate::cli::ArchiveArgs, config: Option<PathBuf>) -> Result<Plan, Error> {
    let name = args
        .target
        .as_deref()
        .and_then(|t| t.strip_prefix("contest:"))
        .expect("contest target");
    Identifier::new(name).map_err(|e| Error::Workspace(format!("invalid contest: {e}")))?;
    let cwd = std::env::current_dir().map_err(|e| Error::Workspace(e.to_string()))?;
    let workspace = crate::workspace::find_root(&cwd)?;
    let lock = storage::WorkspaceLock::new(&workspace)?;
    let guard = lock.acquire("contest archive plan")?;
    crate::workspace_commands::recovery_warnings(&guard);
    check_jobs(&guard)?;
    let (contests, invalid) = crate::organisation_read::contests(&workspace)?;
    let contest = contests.iter().find(|c| c.name == name).ok_or_else(|| {
        Error::Workspace(format!("contest {name}: no valid contest: {invalid:?}"))
    })?;
    let identity = contest
        .identity()
        .map(str::to_owned)
        .unwrap_or_else(|| format!("local:{name}"));
    if identity.len() > 256 {
        return Err(Error::Workspace("identity_too_long".into()));
    }
    let native = identity
        .split_once(':')
        .expect("contest identity")
        .1
        .to_owned();
    let records: Vec<_> = contest
        .document
        .get("problem")
        .and_then(toml_edit::Item::as_array_of_tables)
        .into_iter()
        .flatten()
        .map(|record| {
            (
                record["id"].as_str().expect("valid member").to_owned(),
                record
                    .get("label")
                    .and_then(toml_edit::Item::as_str)
                    .map(str::to_owned),
            )
        })
        .collect();
    if records.len() > 256 {
        return Err(Error::Workspace(
            "contest_member_limit: at most 256 members".into(),
        ));
    }
    let mut request = crate::workspace_files::request(&workspace, &cwd, &workspace, config.clone());
    request.problem_file = None;
    let loaded = config::load_config(&request);
    let mut settings = Settings::load(&loaded, args, request.environment.home.as_deref())?;
    settings.layout = settings.contest_layout.clone();
    if settings.layout.contains("{problem_id}") {
        return Err(Error::Config("layout_value_missing: problem_id".into()));
    }
    settings.values.push(("contest_id", native.clone()));
    let source = guard.check_path(workspace.join("contests").join(name))?;
    let expected = storage::source_object(&workspace, &source).map_err(|e| io(&source, e))?;
    drop(guard);
    // No root is acquired or written until all member and contest plans succeed.
    let mut members = Vec::new();
    let mut refusals = Vec::new();
    for (id, label) in records {
        let mut member_args = args.clone();
        member_args.target = Some(id.clone());
        let context = Context {
            name: name.to_owned(),
            contest_id: native.clone(),
            label: label.clone(),
        };
        match super::plan(&member_args, config.clone(), Some(&context)) {
            Ok(planned) => members.push(Member { label, planned }),
            Err(error) if error.exit_code() == ExitCode::Config => return Err(error),
            Err(error) => refusals.push(format!("{id}: {error}")),
        }
    }
    let (root, layout) = settings::destination(&workspace, &settings, &identity, args.apply)?;
    let mut remaining = 20_000;
    let inventory =
        storage::inventory(&workspace, &source, &mut remaining).map_err(|e| io(&source, e))?;
    refusals.extend(inventory.refusals);
    if expected.as_deref() != Some(inventory.source_object.as_str()) {
        refusals.push("source_changed: contest directory".into());
    }
    if !refusals.is_empty() {
        return Err(Error::Workspace(refusals.join("\n")));
    }
    let entries: Vec<_> = inventory
        .entries
        .into_iter()
        .map(|data| Entry {
            tree: "contest",
            class: if data.directory {
                None
            } else if data.path == "contest.toml" {
                Some("metadata")
            } else {
                Some("other")
            },
            decision: "keep",
            data,
        })
        .collect();
    let reader = inventory
        .reader
        .ok_or_else(|| Error::Workspace("source_changed: contest".into()))?;
    let metadata = entries
        .iter()
        .find(|e| e.data.path == "contest.toml")
        .ok_or_else(|| Error::Workspace("source_changed: contest.toml".into()))?;
    let current = reader
        .read(&metadata.data, storage::RECORD_SIZE_LIMIT)
        .map_err(|e| io(&source.join("contest.toml"), e))?;
    // Parsing and inventory must describe the same record, including unknown keys.
    let current_document = std::str::from_utf8(&current)
        .ok()
        .and_then(|text| text.parse::<toml_edit::DocumentMut>().ok());
    if current_document.is_none_or(|doc| doc.to_string() != contest.document.to_string()) {
        return Err(Error::Workspace("source_changed: contest.toml".into()));
    }
    let binding = obj([
        ("cpf_version", s(env!("CARGO_PKG_VERSION"))),
        ("identity", s(&identity)),
        ("dir", s(name)),
        ("source_object", s(&inventory.source_object)),
        ("entries", array(&entries, Entry::binding)),
        (
            "members",
            array(&members, |m| {
                obj([
                    ("label", opt(m.label.as_deref(), s)),
                    ("plan", s(&m.planned.snapshot.plan)),
                    ("identity", s(&m.planned.snapshot.identity)),
                ])
            }),
        ),
        ("layout", s(&settings.layout)),
        ("destination", s(&layout)),
        ("root", native_path(&root)),
        ("cleanup", s(&settings.cleanup)),
        ("profile", opt(settings.profile.as_deref(), s)),
        ("on_existing", s(&settings.on_existing)),
    ]);
    let plan_hash = hash(&encode(&binding));
    let text = |key| {
        contest
            .document
            .get("contest")
            .and_then(|c| c.get(key))
            .and_then(toml_edit::Item::as_str)
    };
    let truncate = |key, max| {
        text(key)
            .map(|text| {
                let mut end = text.len().min(max);
                while !text.is_char_boundary(end) {
                    end -= 1;
                }
                s(&text[..end])
            })
            .unwrap_or(Null)
    };
    let summary = document(
        "archive_summary",
        transport::platform(),
        vec![
            ("snapshot", s(SID)),
            ("kind", s("contest")),
            ("identity", s(&identity)),
            ("dir", s(name)),
            ("title", truncate("title", 1024)),
            ("url", truncate("url", 2048)),
            (
                "tags",
                array(
                    crate::organisation::tags(contest.document.get("tags")).unwrap_or_default(),
                    s,
                ),
            ),
            ("status", Null),
            ("created_at", Null),
            ("updated_at", Null),
            ("solved_at", Null),
            ("archived_at", s(TIME)),
            ("contests", Value::Array(Vec::new())),
            ("layout_path", s(&layout)),
            ("members", n(members.len() as u32)),
            ("complete", b(false)),
            (
                "title_truncated",
                b(text("title").is_some_and(|s| s.len() > 1024)),
            ),
            (
                "url_truncated",
                b(text("url").is_some_and(|s| s.len() > 2048)),
            ),
        ],
    )
    .map_err(|e| Error::Internal(e.to_string()))?;
    let summary_bytes = payload::encode_summary(&summary)?;
    let bounds = payload::Bounds::shared();
    let mut total = 0;
    let payload_entries = array(&entries, |e| {
        total += e.data.size;
        obj([
            ("tree", s("contest")),
            ("path", s(&e.data.path)),
            ("kind", s(if e.data.directory { "dir" } else { "file" })),
            ("class", opt(e.class, s)),
            ("size", u(e.data.size)),
            ("sha256", opt(e.data.sha256.as_deref(), s)),
            ("source_sha256", Null),
            ("exec", b(e.data.exec)),
        ])
    });
    for e in &entries {
        payload::limit("file_bytes", e.data.size, bounds.file)?;
    }
    payload::limit("entries", entries.len() as u64, bounds.entries as u64)?;
    payload::limit("total_bytes", total, bounds.total)?;
    let placeholders = array(&members, |m| member_reference(m, MEMBER_SID, HASH));
    let manifest = document(
        "archive_contest_manifest",
        transport::platform(),
        vec![
            ("snapshot", s(SID)),
            ("kind", s("contest")),
            ("created_at", s(TIME)),
            ("cpf_version", s(env!("CARGO_PKG_VERSION"))),
            ("identity", s(&identity)),
            ("dir", s(name)),
            (
                "layout",
                obj([
                    ("template", s(&settings.layout)),
                    (
                        "values",
                        array(
                            [
                                ("site", identity.split_once(':').expect("identity").0),
                                ("contest_id", native.as_str()),
                            ]
                            .into_iter()
                            .filter(|(key, _)| settings.layout.contains(&format!("{{{key}}}"))),
                            |(key, value)| obj([("name", s(key)), ("value", s(value))]),
                        ),
                    ),
                    ("path", s(&layout)),
                ]),
            ),
            ("plan", s(&plan_hash)),
            ("profile", opt(settings.profile.as_deref(), s)),
            ("cleanup", s(&settings.cleanup)),
            ("contests", Value::Array(Vec::new())),
            ("contests_dropped", n(0)),
            ("source_object", s(&inventory.source_object)),
            ("entries", payload_entries),
            ("omissions", Value::Array(Vec::new())),
            ("externals", Value::Array(Vec::new())),
            ("externals_dropped", n(0)),
            ("summary_sha256", s(hash(&summary_bytes))),
            ("config_sha256", Null),
            ("members", placeholders),
        ],
    )
    .map_err(|e| Error::Internal(e.to_string()))?;
    let manifest = json(&manifest)?;
    let manifest_len = manifest::encode(&manifest)
        .map_err(|e| Error::Workspace(e.into()))?
        .len();
    let intent = document(
        "archive_contest_intent",
        transport::platform(),
        vec![
            ("identity", s(&identity)),
            ("dir", s(name)),
            ("plan", s(&plan_hash)),
            (
                "members",
                array(&members, |m| {
                    obj([
                        ("label", opt(m.label.as_deref(), s)),
                        ("identity", s(&m.planned.snapshot.identity)),
                        ("dir", m.planned.document_dir()),
                        ("plan", s(&m.planned.snapshot.plan)),
                    ])
                }),
            ),
            ("manifest", value(&manifest)),
        ],
    )
    .map_err(|e| Error::Internal(e.to_string()))?;
    payload::limit(
        "intent_bytes",
        encode(&intent).len() as u64,
        manifest::BYTE_LIMIT as u64,
    )?;
    let mut problems = Vec::new();
    let mut warnings = Vec::new();
    for m in &members {
        if let Value::Object(fields) = &m.planned.document {
            if let Some((_, Value::Array(items))) =
                fields.iter().find(|(key, _)| *key == "problems")
            {
                for item in items {
                    problems.push(item.clone());
                }
            }
        }
        for warning in publish::warnings(&m.planned.document) {
            if !warnings
                .iter()
                .any(|v| matches!(v, Value::String(s) if s == warning))
            {
                warnings.push(s(warning));
            }
        }
    }
    problems.push(obj([
        ("problem", s(&identity)),
        ("dir", s(name)),
        (
            "decision",
            s(if settings.cleanup == "keep" {
                "export"
            } else {
                "retire"
            }),
        ),
        ("reason", Null),
        (
            "destination",
            obj([("root", native_path(&root)), ("path", s(&layout))]),
        ),
        ("cleanup", s(&settings.cleanup)),
        (
            "classes",
            array(["metadata", "other"], |class| {
                obj([
                    ("class", s(class)),
                    (
                        "files",
                        n(entries.iter().filter(|e| e.class == Some(class)).count() as u32),
                    ),
                    (
                        "bytes",
                        u(entries
                            .iter()
                            .filter(|e| e.class == Some(class))
                            .map(|e| e.data.size)
                            .sum()),
                    ),
                    ("kept", b(true)),
                ])
            }),
        ),
        (
            "other_files",
            array(entries.iter().filter(|e| e.class == Some("other")), |e| {
                s(&e.data.path)
            }),
        ),
        ("omissions", Value::Array(Vec::new())),
        ("externals", Value::Array(Vec::new())),
        ("selection", b(false)),
        ("contests", Value::Array(Vec::new())),
        (
            "delete_warning",
            if settings.cleanup == "delete" {
                s(DELETE_WARNING)
            } else {
                Null
            },
        ),
    ]));
    if storage::archive_network_root(&root)?
        && !warnings
            .iter()
            .any(|v| matches!(v, Value::String(s) if s == "network_root"))
    {
        warnings.push(s("network_root"));
    }
    if args.to.is_some()
        && !settings
            .roots
            .iter()
            .any(|p| fs::canonicalize(p).is_ok_and(|p| storage::paths::plain(&p) == root))
        && !warnings
            .iter()
            .any(|v| matches!(v, Value::String(s) if s == "root_not_in_roots"))
    {
        warnings.push(s("root_not_in_roots"));
    }
    let document = document(
        "archive_plan",
        transport::platform(),
        vec![
            ("plan", s(&plan_hash)),
            (
                "target",
                obj([
                    ("kind", s("contest")),
                    ("identity", s(&identity)),
                    ("dir", s(name)),
                ]),
            ),
            ("problems", Value::Array(problems)),
            ("warnings", Value::Array(warnings)),
        ],
    )
    .map_err(|e| Error::Internal(e.to_string()))?;
    Ok(Plan {
        members,
        document,
        intent,
        snapshot: publish::SnapshotPlan {
            workspace,
            source_objects: vec![expected],
            cleanup: settings.cleanup,
            root,
            layout,
            entries,
            readers: BTreeMap::from([("contest", reader)]),
            documents: payload::Prepared {
                summary,
                manifest,
                summary_len: summary_bytes.len(),
                manifest_len,
            },
            config: Vec::new(),
            identity,
            plan: plan_hash,
            decision: "export",
            on_existing: settings.on_existing,
        },
    })
}

// Keep native roots in the same wire representation as problem plans.
fn native_path(path: &Path) -> Value {
    super::native(path)
}
impl Planned {
    fn document_dir(&self) -> Value {
        s(self.snapshot.documents.manifest["dir"]
            .as_str()
            .expect("planned dir"))
    }
}
fn member_reference(member: &Member, sid: &str, digest: &str) -> Value {
    obj([
        ("label", opt(member.label.as_deref(), s)),
        ("identity", s(&member.planned.snapshot.identity)),
        ("dir", member.planned.document_dir()),
        ("snapshot", s(sid)),
        (
            "path",
            s(format!("{}/{sid}", member.planned.snapshot.layout)),
        ),
        ("manifest_sha256", s(digest)),
    ])
}

pub(in crate::archive) fn matching_intent(
    root: &Path,
    path: &Path,
    wanted: &Json,
) -> Result<Option<Json>, Error> {
    if !missing(&path.join("manifest.json"))? {
        return Ok(None);
    }
    let intent = read(root, &path.join("intent.json"))?;
    if intent["schema"].as_u64() != Some(1) || intent["document"] != "archive_contest_intent" {
        return Err(Error::Workspace("contest_intent_invalid".into()));
    }
    for key in ["identity", "dir"] {
        if intent[key] != wanted[key] {
            return Ok(None);
        }
    }
    let same = intent["members"]
        .as_array()
        .zip(wanted["members"].as_array())
        .is_some_and(|(a, b)| {
            a.len() == b.len()
                && a.iter().zip(b).all(|(a, b)| {
                    ["label", "identity", "dir"]
                        .iter()
                        .all(|key| a[*key] == b[*key])
                })
        });
    if !same {
        return Ok(None);
    }
    let sid = path.file_name().and_then(|s| s.to_str()).expect("snapshot");
    manifest::validate_restore_manifest(&intent["manifest"], sid)
        .map_err(|e| Error::Workspace(format!("contest_intent_invalid: {e}")))?;
    if intent["manifest"]["identity"] != intent["identity"]
        || intent["manifest"]["dir"] != intent["dir"]
        || intent["manifest"]["plan"] != intent["plan"]
        || intent["manifest"]["members"]
            .as_array()
            .is_none_or(|members| {
                members.len() != wanted["members"].as_array().expect("members").len()
                    || members
                        .iter()
                        .zip(wanted["members"].as_array().expect("members"))
                        .any(|(a, b)| {
                            ["label", "identity", "dir"]
                                .iter()
                                .any(|key| a[*key] != b[*key])
                        })
            })
    {
        return Err(Error::Workspace("contest_intent_invalid: binding".into()));
    }
    Ok(Some(intent))
}

pub(in crate::archive) fn marker(
    root: &Path,
    path: &Path,
    member: &Json,
) -> Result<Option<Json>, Error> {
    let file = path
        .join("members")
        .join(format!("{}.json", field(member, "dir")?));
    if missing(&file)? {
        return Ok(None);
    }
    let marker = read(root, &file)?;
    if marker["schema"].as_u64() != Some(1)
        || marker["document"] != "archive_member"
        || marker["identity"] != member["identity"]
    {
        return Err(Error::Workspace("member_marker_invalid".into()));
    }
    // Validate the path and id by replacing a single reference in an admitted envelope.
    let sid = field(&marker, "snapshot")?;
    let relative = field(&marker, "path")?;
    if !sid.starts_with("p-")
        || !manifest::snapshot_id(sid)
        || relative.len() > payload::PATH_BYTES + 39
        || relative.split('/').count() > payload::LAYOUT_COMPONENTS + 1
        || relative
            .split('/')
            .any(|c| c.starts_with('.') || crate::names::PortableComponent::new(c).is_err())
        || relative.rsplit('/').next() != Some(sid)
    {
        return Err(Error::Workspace("member_marker_invalid: path".into()));
    }
    let snapshot = publish::child(root, relative);
    let raw = bytes(root, &snapshot.join("manifest.json"), manifest::BYTE_LIMIT)?;
    let manifest = manifest::decode(raw.as_slice(), sid).map_err(|e| Error::Workspace(e.into()))?;
    if manifest["identity"] != member["identity"]
        || manifest["dir"] != member["dir"]
        || manifest["source_object"] != marker["source_object"]
        || marker["manifest_sha256"] != hash(&raw)
    {
        return Err(Error::Workspace("member_marker_invalid: manifest".into()));
    }
    eprintln!(
        "cpf: member_snapshot_reused: {sid}: {}",
        field(&manifest, "created_at")?
    );
    Ok(Some(marker))
}

fn publish_record(
    guard: &ArchiveRootGuard<'_>,
    path: &Path,
    mut bytes: &[u8],
) -> Result<bool, Error> {
    let published = guard
        .publish_file(path, &mut bytes)
        .map_err(publish::storage_error)?;
    Ok(matches!(published.durability, storage::Durability::Ok))
}

fn equivalent(plan: &Plan, path: &Path, existing: &Json) -> Result<bool, Error> {
    let wanted = &plan.snapshot.documents.manifest;
    for key in [
        "identity",
        "dir",
        "kind",
        "entries",
        "omissions",
        "config_sha256",
    ] {
        if existing[key] != wanted[key] {
            return Ok(false);
        }
    }
    let actual = storage::inventory(&plan.snapshot.root, &path.join("contest"), &mut 20_000)
        .map_err(|e| io(path, e))?;
    let entries = existing["entries"].as_array().expect("validated entries");
    if !actual.refusals.is_empty()
        || actual.entries.len() != entries.len()
        || actual.entries.iter().zip(entries).any(|(a, b)| {
            Some(a.path.as_str()) != b["path"].as_str()
                || a.directory != (b["kind"] == "dir")
                || a.sha256.as_deref() != b["sha256"].as_str()
                || a.exec != b["exec"].as_bool().expect("exec")
        })
    {
        return Ok(false);
    }
    let members = existing["members"].as_array().expect("validated members");
    if members.len() != plan.members.len() {
        return Ok(false);
    }
    for (reference, member) in members.iter().zip(&plan.members) {
        if reference["identity"].as_str() != Some(member.planned.snapshot.identity.as_str())
            || reference["label"].as_str() != member.label.as_deref()
            || reference["dir"] != member.planned.snapshot.documents.manifest["dir"]
        {
            return Ok(false);
        }
        let path = publish::child(&plan.snapshot.root, field(reference, "path")?);
        let raw = bytes(
            &plan.snapshot.root,
            &path.join("manifest.json"),
            manifest::BYTE_LIMIT,
        )?;
        if reference["manifest_sha256"] != hash(&raw) {
            return Ok(false);
        }
        let manifest = manifest::decode(raw.as_slice(), field(reference, "snapshot")?)
            .map_err(|e| Error::Workspace(e.into()))?;
        let snapshot = snapshots::Existing {
            sid: field(reference, "snapshot")?.to_owned(),
            path,
            created_at: field(&manifest, "created_at")?.to_owned(),
            manifest,
        };
        if !publish::equivalent(&member.planned.snapshot, &snapshot) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn apply(mut plan: Plan) -> Result<(Value, ExitCode), Error> {
    let mut durable = true;
    let active_plan = plan.snapshot.plan.clone();
    let time = crate::organisation::now()?;
    let lock = ArchiveRootLock::new(&plan.snapshot.workspace, &plan.snapshot.root)
        .map_err(publish::storage_error)?;
    let guard = lock
        .acquire_with_options("contest snapshot", publish::options())
        .map_err(publish::storage_error)?;
    let parent = guard
        .check_layout(&plan.snapshot.layout)
        .map_err(publish::storage_error)?;
    let wanted = json(&plan.intent)?;
    let mut resumed = None;
    let mut existing_contests = Vec::new();
    for path in list(&parent)? {
        let Some(_sid) = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| s.starts_with("c-") && manifest::snapshot_id(s))
        else {
            continue;
        };
        storage::checked_path(&plan.snapshot.root, &path, false)?;
        if !missing(&path.join("manifest.json"))? {
            let existing = snapshots::read(&plan.snapshot.root, &path.join("manifest.json"))
                .map_err(Error::Workspace)?;
            if existing["identity"].as_str() == Some(plan.snapshot.identity.as_str()) {
                existing_contests.push((path, existing));
            }
        } else if resumed.is_none() {
            if let Some(intent) = matching_intent(&plan.snapshot.root, &path, &wanted)? {
                resumed = Some((path, intent));
            }
        }
    }
    if resumed.is_none() && plan.snapshot.on_existing != "new" {
        existing_contests.sort_by(|(a_path, a), (b_path, b)| {
            (b["created_at"].as_str(), b_path).cmp(&(a["created_at"].as_str(), a_path))
        });
        if let Some((path, existing)) = existing_contests.first() {
            if plan.snapshot.on_existing != "reuse-identical" || !equivalent(&plan, path, existing)?
            {
                return Err(Error::Workspace(format!(
                    "snapshot_exists: {}",
                    field(existing, "snapshot")?
                )));
            }
            let intent = read(&plan.snapshot.root, &path.join("intent.json"))?;
            resumed = Some((path.clone(), intent));
        }
    }
    let resuming = resumed.is_some();
    // Existing-member refusals belong to the whole plan, before contest publication.
    if !resuming {
        for member in &plan.members {
            let member_plan = &member.planned.snapshot;
            let (existing, _) = snapshots::discover(
                &member_plan.root,
                &member_plan.layout,
                &member_plan.identity,
            )?;
            if let Some(newest) = existing.first() {
                if member_plan.on_existing != "new"
                    && !(member_plan.on_existing == "reuse-identical"
                        && publish::equivalent(member_plan, newest))
                {
                    return Err(Error::Workspace(format!("snapshot_exists: {}", newest.sid)));
                }
            }
        }
    }
    let (path, intent) = if let Some(resumed) = resumed {
        resumed
    } else {
        let (sid, stage) = loop {
            let mut sid = publish::sid(&time)?;
            sid.replace_range(..1, "c");
            if !missing(&parent.join(&sid))? {
                continue;
            }
            match guard.stage(&sid) {
                Ok(stage) => break (sid, stage),
                Err(error) if matches!(&error.kind, storage::ErrorKind::Io { source, .. } if source.kind() == std::io::ErrorKind::AlreadyExists) =>
                {
                    continue;
                }
                Err(error) => return Err(publish::storage_error(error)),
            }
        };
        let result = (|| {
            plan.snapshot.copy(&stage, &time)?;
            plan.snapshot.recheck()?;
            let directory = storage::StorageDirectory::open(&stage).map_err(|e| io(&stage, e))?;
            directory
                .create_directory(std::ffi::OsStr::new("members"))
                .map_err(|e| io(&stage, e))?;
            let mut summary = plan.snapshot.documents.summary.clone();
            publish::set(&mut summary, "snapshot", s(&sid));
            publish::set(&mut summary, "archived_at", s(&time));
            let summary = payload::encode_summary(&summary)?;
            if summary.len() != plan.snapshot.documents.summary_len {
                return Err(Error::Workspace("source_changed: summary.json".into()));
            }
            publish::write_file(&directory, "summary.json", &summary)?;
            let mut intent = wanted.clone();
            intent["manifest"]["snapshot"] = sid.clone().into();
            intent["manifest"]["created_at"] = time.clone().into();
            intent["manifest"]["summary_sha256"] = hash(&summary).into();
            publish::write_file(&directory, "intent.json", &encode(&value(&intent)))?;
            drop(directory);
            guard.sync_stage(&sid).map_err(publish::storage_error)?;
            let published = guard
                .publish_directory(&sid, &plan.snapshot.layout)
                .map_err(publish::storage_error)?;
            durable &= matches!(published.durability, storage::Durability::Ok);
            Ok::<_, Error>(intent)
        })();
        let intent = match result {
            Ok(intent) => intent,
            Err(error) => {
                publish::discard(&guard, &sid);
                return Err(error);
            }
        };
        storage::crash::point("archive.contest_published");
        storage::crash::barrier("archive.contest_published");
        (parent.join(sid), intent)
    };
    drop(guard);
    plan.snapshot.readers.clear();
    let mut complete = intent["manifest"].clone();
    let mut references = Vec::new();
    let mut outcomes = Vec::new();
    let mut retirement_plans = BTreeMap::new();
    for (index, mut member) in plan.members.into_iter().enumerate() {
        let guard = lock
            .acquire("contest member marker read")
            .map_err(publish::storage_error)?;
        let previous = marker(&plan.snapshot.root, &path, &intent["members"][index])?;
        drop(guard);
        let mut reused = previous.is_some();
        let marked = if let Some(marker) = previous {
            marker
        } else {
            // Contest publication is a copy-only phase. No member retires before the completion marker.
            member.planned.snapshot.decision = "export";
            if resuming {
                member.planned.snapshot.on_existing = "new".into();
            }
            let (outcome, _) = publish::apply(&mut member.planned.snapshot)?;
            let outcome_json = json(&outcome)?;
            durable &= outcome_json["problems"][0]["reason"] != "snapshot_durability_uncertain";
            reused = outcome_json["problems"][0]["reused"]
                .as_bool()
                .expect("snapshot outcome");
            let snapshot = &outcome_json["problems"][0]["snapshot"];
            let relative = field(snapshot, "path")?;
            let manifest_path = publish::child(&plan.snapshot.root, relative).join("manifest.json");
            let raw = bytes(&plan.snapshot.root, &manifest_path, manifest::BYTE_LIMIT)?;
            let manifest = manifest::decode(raw.as_slice(), field(snapshot, "id")?)
                .map_err(|e| Error::Workspace(e.into()))?;
            let marker = document(
                "archive_member",
                transport::platform(),
                vec![
                    ("identity", value(&manifest["identity"])),
                    ("snapshot", value(&manifest["snapshot"])),
                    ("path", s(relative)),
                    ("manifest_sha256", s(hash(&raw))),
                    ("source_object", value(&manifest["source_object"])),
                ],
            )
            .map_err(|e| Error::Internal(e.to_string()))?;
            let guard = lock
                .acquire("contest member marker")
                .map_err(publish::storage_error)?;
            durable &= publish_record(
                &guard,
                &path
                    .join("members")
                    .join(format!("{}.json", field(&manifest, "dir")?)),
                &encode(&marker),
            )?;
            drop(guard);
            json(&marker)?
        };
        let original = &intent["members"][index];
        references.push(json(&obj([
            ("label", value(&original["label"])),
            ("identity", value(&original["identity"])),
            ("dir", value(&original["dir"])),
            ("snapshot", value(&marked["snapshot"])),
            ("path", value(&marked["path"])),
            ("manifest_sha256", value(&marked["manifest_sha256"])),
        ]))?);
        outcomes.push(obj([
            ("problem", value(&original["identity"])),
            (
                "snapshot",
                obj([
                    ("id", value(&marked["snapshot"])),
                    ("kind", s("problem")),
                    ("root", native_path(&plan.snapshot.root)),
                    ("path", value(&marked["path"])),
                    ("complete", b(true)),
                ]),
            ),
            ("reused", b(reused)),
            (
                "retirement",
                s(if plan.snapshot.cleanup == "keep" {
                    "exported"
                } else {
                    "snapshot_only"
                }),
            ),
            ("reason", Null),
            ("txn", Null),
            ("selection_cleared", b(false)),
            ("cleanup", Null),
        ]));
        // A marker can bypass publication, which normally closes these source
        // handles before retirement (required for the Windows rename).
        member.planned.snapshot.readers.clear();
        retirement_plans.insert(field(original, "dir")?.to_owned(), member.planned.snapshot);
        storage::crash::indexed_point("archive.member_marked", index + 1);
        storage::crash::barrier(&format!("archive.member_marked#{}", index + 1));
    }
    complete["members"] = Json::Array(references);
    let encoded = manifest::encode(&complete).map_err(|e| Error::Workspace(e.into()))?;
    if encoded.len() != plan.snapshot.documents.manifest_len {
        // A resumed intent owns its original manifest, so current source sizes need not agree.
        let original_len = manifest::encode(&intent["manifest"])
            .map_err(|e| Error::Workspace(e.into()))?
            .len();
        if encoded.len() != original_len {
            return Err(Error::Workspace("source_changed: contest manifest".into()));
        }
    }
    let guard = lock
        .acquire("contest completion marker")
        .map_err(publish::storage_error)?;
    // A second publisher may have completed this intent while member snapshots were copied.
    if missing(&path.join("manifest.json"))? {
        storage::crash::barrier("archive.before_contest_manifest");
        storage::crash::point("archive.before_contest_manifest");
        durable &= publish_record(&guard, &path.join("manifest.json"), &encoded)?;
        storage::crash::point("archive.contest_manifest");
    } else if bytes(
        &plan.snapshot.root,
        &path.join("manifest.json"),
        manifest::BYTE_LIMIT,
    )? != encoded
    {
        return Err(Error::Workspace("contest_manifest_mismatch".into()));
    }
    if durable && plan.snapshot.cleanup != "keep" {
        durable = guard.sync_reused(&path).is_ok();
        for member in complete["members"].as_array().expect("members") {
            durable &= guard
                .sync_reused(&publish::child(&plan.snapshot.root, field(member, "path")?))
                .is_ok();
        }
    }
    drop(guard);
    if plan.snapshot.cleanup != "keep" && durable {
        let root = plan.snapshot.root.clone();
        retirement_plans.insert(
            format!("contest:{}", field(&complete, "dir")?),
            plan.snapshot,
        );
        return match retirement::start(&path, &complete, retirement_plans, outcomes.clone()) {
            Ok((mut result, exit)) => {
                publish::set(&mut result, "plan", s(&active_plan));
                Ok((result, exit))
            }
            Err(error) => {
                eprintln!("cpf: contest retirement_incomplete: {error}");
                for outcome in &mut outcomes {
                    publish::set(outcome, "retirement", s("snapshot_only"));
                    publish::set(outcome, "reason", s("retirement_incomplete"));
                }
                Ok((
                    snapshot_outcome(&complete, &root, outcomes, false, &active_plan)?,
                    ExitCode::Partial,
                ))
            }
        };
    }
    if !durable {
        for outcome in &mut outcomes {
            publish::set(outcome, "retirement", s("snapshot_only"));
            publish::set(outcome, "reason", s("snapshot_durability_uncertain"));
        }
        eprintln!("cpf: snapshot_durability_uncertain: snapshots complete; retirement pending");
    }
    Ok((
        snapshot_outcome(
            &complete,
            &plan.snapshot.root,
            outcomes,
            false,
            &active_plan,
        )?,
        if durable {
            ExitCode::Success
        } else {
            ExitCode::Partial
        },
    ))
}

fn snapshot_outcome(
    complete: &Json,
    root: &Path,
    outcomes: Vec<Value>,
    retired: bool,
    plan: &str,
) -> Result<Value, Error> {
    let sid = field(&complete, "snapshot")?;
    document(
        "archive",
        transport::platform(),
        vec![
            ("plan", s(plan)),
            ("problems", Value::Array(outcomes)),
            (
                "contest",
                obj([
                    ("contest", value(&complete["dir"])),
                    (
                        "snapshot",
                        obj([
                            ("id", s(sid)),
                            ("kind", s("contest")),
                            ("root", native_path(root)),
                            (
                                "path",
                                s(format!("{}/{sid}", field(&complete["layout"], "path")?)),
                            ),
                            ("complete", b(true)),
                        ]),
                    ),
                    ("complete", b(true)),
                    ("retired", b(retired)),
                ]),
            ),
            ("resumed", Value::Array(Vec::new())),
        ],
    )
    .map_err(|e| Error::Internal(e.to_string()))
}

pub(super) fn run(
    args: &crate::cli::ArchiveArgs,
    config: Option<PathBuf>,
    delivery: &mut transport::Delivery<std::io::Stdout>,
    resumed: Vec<Value>,
    recovery_exit: ExitCode,
) -> Result<ExitCode, Error> {
    let open = if args.apply {
        retirement::resume_target(
            args.target
                .as_deref()
                .and_then(|t| t.strip_prefix("contest:"))
                .expect("contest target"),
        )?
    } else {
        None
    };
    let (mut document, exit) = if let Some(result) = open {
        result
    } else {
        let plan = plan_contest(args, config)?;
        if args.apply && args.plan.as_ref().is_some_and(|p| p != &plan.snapshot.plan) {
            return Err(Error::Workspace("plan_changed".into()));
        }
        if args.apply {
            for warning in publish::warnings(&plan.document) {
                eprintln!("cpf: {warning}");
            }
            apply(plan)?
        } else {
            (plan.document, ExitCode::Success)
        }
    };
    if args.apply {
        publish::set(&mut document, "resumed", Value::Array(resumed));
    }
    if args.json {
        delivery.document(&encode(&document))?;
    } else {
        use std::io::Write;
        std::io::stdout()
            .lock()
            .write_all(&super::human(&document))
            .map_err(|e| Error::Workspace(format!("cannot write archive report: {e}")))?;
    }
    Ok(if recovery_exit == ExitCode::Success {
        exit
    } else {
        recovery_exit
    })
}

/// Contest listings never descend payloads or acquire either writer lock.
pub(crate) fn inspect_listing(
    args: &crate::cli::ListArgs,
    config: Option<PathBuf>,
) -> Result<(Vec<u8>, String), Error> {
    use std::fmt::Write;
    let cwd = std::env::current_dir().map_err(|e| Error::Workspace(e.to_string()))?;
    let workspace = crate::workspace::find_root(&cwd)?;
    let roots = restore::source::roots(&workspace, &cwd, &args.root, config)?;
    let mut output = String::new();
    let mut contests = Vec::new();
    let mut invalid = Vec::new();
    let mut remaining = 100_000_usize;
    let mut remaining_bytes = 67_108_864_usize;
    for root in &roots {
        let mut pending = vec![(root.clone(), 0)];
        let mut snapshots = Vec::new();
        while let Some((parent, depth)) = pending.pop() {
            for path in list(&parent)? {
                if remaining == 0 {
                    return Err(Error::Workspace("entry_limit".into()));
                }
                remaining -= 1;
                let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
                if name.starts_with('.') {
                    continue;
                }
                let metadata = fs::symlink_metadata(&path).map_err(|e| io(&path, e))?;
                if storage::is_link(&metadata) {
                    invalid.push(obj([
                        ("path", native_path(&path)),
                        ("kind", s("link")),
                        ("field", Null),
                        ("message", s("link inside archive root")),
                    ]));
                } else if metadata.is_dir() {
                    if manifest::snapshot_id(name) {
                        if name.starts_with("c-") {
                            snapshots.push(path);
                        }
                    } else if depth < payload::LAYOUT_COMPONENTS {
                        pending.push((path, depth + 1));
                    }
                }
            }
        }
        snapshots.sort();
        for path in snapshots {
            let summary_path = path.join("summary.json");
            let cap = remaining_bytes.min(payload::SUMMARY_BYTES);
            let raw = bytes(root, &summary_path, cap);
            match &raw {
                Ok(raw) => remaining_bytes -= raw.len(),
                Err(error)
                    if cap < payload::SUMMARY_BYTES
                        && error.to_string().starts_with("record_too_large:") =>
                {
                    return Err(Error::Workspace("byte_limit".into()));
                }
                Err(_) => remaining_bytes = remaining_bytes.saturating_sub(cap + 1),
            }
            let summary = raw.and_then(|bytes| {
                wire::read::read_json(&bytes).map_err(|e| Error::Workspace(e.to_string()))
            });
            let summary = match summary {
                Ok(summary)
                    if summary["schema"].as_u64() == Some(1)
                        && summary["document"] == "archive_summary"
                        && summary["kind"] == "contest"
                        && summary["snapshot"].as_str()
                            == path.file_name().and_then(|s| s.to_str())
                        && summary["dir"]
                            .as_str()
                            .is_some_and(|s| Identifier::new(s).is_ok())
                        && summary["identity"].is_string()
                        && summary["tags"].is_array()
                        && summary["members"].as_u64().is_some_and(|n| n <= 256) =>
                {
                    summary
                }
                other => {
                    let message = format!("summary_invalid: {}: {other:?}", path.display());
                    let _ = writeln!(output, "{message}");
                    invalid.push(obj([
                        ("path", native_path(&summary_path)),
                        ("kind", s("summary_malformed")),
                        ("field", Null),
                        ("message", s(message)),
                    ]));
                    continue;
                }
            };
            if !args.filters.site.is_empty()
                && !args.filters.site.iter().any(|site| {
                    summary["identity"]
                        .as_str()
                        .is_some_and(|id| id.split_once(':').is_some_and(|(s, _)| s == site))
                })
            {
                continue;
            }
            if !args.filters.tag.iter().all(|tag| {
                summary["tags"]
                    .as_array()
                    .expect("tags")
                    .iter()
                    .any(|v| v.as_str().is_some_and(|s| s.eq_ignore_ascii_case(tag)))
            }) {
                continue;
            }
            let complete = !missing(&path.join("manifest.json"))?;
            let relative = path
                .strip_prefix(root)
                .expect("snapshot below root")
                .components()
                .map(|c| {
                    c.as_os_str()
                        .to_str()
                        .ok_or_else(|| Error::Workspace("unportable layout".into()))
                })
                .collect::<Result<Vec<_>, _>>()?
                .join("/");
            let _ = writeln!(
                output,
                "{}\t{}\t{}\t{}",
                field(&summary, "dir")?,
                field(&summary, "snapshot")?,
                summary["members"],
                if complete { "complete" } else { "incomplete" }
            );
            if !complete {
                invalid.push(obj([
                    ("path", native_path(&path.join("manifest.json"))),
                    ("kind", s("manifest_missing")),
                    ("field", Null),
                    ("message", s("incomplete contest snapshot")),
                ]));
            }
            contests.push(obj([
                ("contest", value(&summary["dir"])),
                ("identity", value(&summary["identity"])),
                ("tags", value(&summary["tags"])),
                ("members", value(&summary["members"])),
                ("counts", Value::Array(Vec::new())),
                ("unresolved", n(0)),
                ("invalid", n(0)),
                ("findings", Value::Array(Vec::new())),
                (
                    "snapshot",
                    obj([
                        ("id", value(&summary["snapshot"])),
                        ("kind", s("contest")),
                        ("root", native_path(root)),
                        ("path", s(relative)),
                        ("complete", b(complete)),
                    ]),
                ),
            ]));
        }
    }
    if roots.is_empty() {
        output.push_str("no archive roots configured\n");
    }
    let document = document(
        "ls",
        transport::platform(),
        vec![
            ("kind", s("archived_contests")),
            ("problems", Value::Array(Vec::new())),
            ("contests", Value::Array(contests)),
            ("invalid", Value::Array(invalid)),
        ],
    )
    .map_err(|e| Error::Internal(e.to_string()))?;
    Ok((encode(&document), output))
}
