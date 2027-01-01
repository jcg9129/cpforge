//! Read-only resolution and bounded, no-follow snapshot reads.
use super::*;
use crate::config::{EffectiveNode, TypedValue};
use std::io::Read;

pub(super) struct Source {
    pub root: PathBuf,
    pub path: PathBuf,
    pub relative: String,
    pub sid: String,
    pub manifest: Json,
    pub manifest_hash: String,
    pub findings: Vec<String>,
    pub complete: bool,
}

pub(super) fn child(base: &Path, relative: &str) -> PathBuf {
    relative.split('/').fold(base.to_owned(), |p, c| p.join(c))
}

pub(super) fn directory(root: &Path, path: &Path) -> Result<(), Error> {
    path.strip_prefix(root)
        .map_err(|_| Error::Workspace("snapshot path outside root".into()))?;
    storage::StorageDirectory::open(path)
        .map(|_| ())
        .map_err(|e| io(path, e))
}

pub(super) fn open(root: &Path, path: &Path) -> Result<fs::File, Error> {
    path.strip_prefix(root)
        .map_err(|_| Error::Workspace("snapshot path outside root".into()))?;
    let parent = storage::StorageDirectory::open(path.parent().expect("file parent"))
        .map_err(|e| io(path, e))?;
    parent
        .open_file(path.file_name().expect("file name"))
        .map_err(|e| io(path, e))
}

pub(super) fn bytes(root: &Path, path: &Path, limit: usize) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    open(root, path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| io(path, e))?;
    if bytes.len() > limit {
        return Err(Error::Workspace(format!(
            "file_too_large: {}",
            path.display()
        )));
    }
    Ok(bytes)
}

pub(in crate::archive) fn roots(
    workspace: &Path,
    cwd: &Path,
    explicit: &[PathBuf],
    config: Option<PathBuf>,
) -> Result<Vec<PathBuf>, Error> {
    let mut request = crate::workspace_files::request(workspace, cwd, workspace, config);
    request.problem_file = None;
    let loaded = config::load_config(&request);
    if loaded.has_errors() {
        return Err(Error::Config(
            loaded
                .diagnostics()
                .iter()
                .map(crate::human::diagnostic_message)
                .collect::<Vec<_>>()
                .join("\n"),
        ));
    }
    let configured = loaded
        .merged()
        .at(&["archive", "roots"])
        .and_then(EffectiveNode::array)
        .unwrap_or_default();
    // Explicit roots narrow lookup, including ambiguity across configured roots.
    let candidates = if explicit.is_empty() {
        configured
            .iter()
            .filter_map(|node| match &node.typed {
                Some(TypedValue::Path(path)) => Some(path.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    } else {
        let home =
            std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
        explicit
            .iter()
            .map(|path| settings::root_path(path, home.as_deref()))
            .collect::<Result<Vec<_>, _>>()?
    };
    let mut roots = Vec::new();
    for candidate in candidates {
        let root = storage::resolve_archive_root(workspace, &candidate)?;
        directory(&root, &root)?;
        if !storage::validate_archive_marker(&root, false)? {
            return Err(Error::Workspace(format!(
                "not_an_archive_root: {}",
                root.display()
            )));
        }
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    Ok(roots)
}

fn charge(remaining: &mut usize) -> Result<(), Error> {
    if *remaining == 0 {
        return Err(Error::Workspace("entry_limit".into()));
    }
    *remaining -= 1;
    Ok(())
}

// Discovery never descends a snapshot, a marker directory, or a link. The
// shared invocation allowance counts entries, metadata probes and open attempts.
fn discover(
    root: &Path,
    sid: &str,
    remaining: &mut usize,
    remaining_bytes: &mut usize,
    findings: &mut Vec<String>,
) -> Result<Vec<PathBuf>, Error> {
    struct Discovery<'a> {
        root: &'a Path,
        sid: &'a str,
        remaining: &'a mut usize,
        remaining_bytes: &'a mut usize,
        findings: &'a mut Vec<String>,
        found: Vec<PathBuf>,
    }
    impl crate::archive::reader::Visitor for Discovery<'_> {
        type Error = Error;
        fn check(&mut self) -> Result<(), Error> {
            Ok(())
        }
        fn action(&mut self, _call: &str, _path: &Path) -> Result<(), Error> {
            charge(self.remaining)
        }
        fn finding(&mut self, path: &Path, kind: &'static str, message: String) {
            self.findings
                .push(format!("{kind}: {}: {message}", path.display()));
        }
        fn snapshot(&mut self, path: &Path) -> Result<(), Error> {
            charge(self.remaining)?;
            let summary = path.join("summary.json");
            let mut summary_bytes = Vec::new();
            let read = open(self.root, &summary).and_then(|file| {
                let length = file.metadata().map_err(|e| io(&summary, e))?.len();
                let cap = payload::SUMMARY_BYTES + 1;
                if length.min(cap as u64) > *self.remaining_bytes as u64 {
                    return Err(Error::Workspace("byte_limit".into()));
                }
                file.take(cap.min(*self.remaining_bytes) as u64)
                    .read_to_end(&mut summary_bytes)
                    .map_err(|e| io(&summary, e))
            });
            *self.remaining_bytes -= summary_bytes.len();
            if let Err(error) = read {
                if error.to_string().contains("byte_limit") {
                    return Err(error);
                }
                self.finding(&summary, "summary_unreadable", error.to_string());
            } else if summary_bytes.len() > payload::SUMMARY_BYTES {
                self.finding(
                    &summary,
                    "summary_too_large",
                    "summary exceeds 64 KiB".into(),
                );
            }
            charge(self.remaining)?;
            let manifest = path.join("manifest.json");
            if let Err(error) = fs::symlink_metadata(&manifest) {
                self.finding(&manifest, "manifest_missing", error.to_string());
            }
            if path.file_name().is_some_and(|name| name == self.sid) {
                self.found.push(path.to_owned());
            }
            Ok(())
        }
    }
    let mut discovery = Discovery {
        root,
        sid,
        remaining,
        remaining_bytes,
        findings,
        found: Vec::new(),
    };
    crate::archive::reader::walk(root, &mut discovery)?;
    Ok(discovery.found)
}

impl Source {
    pub fn resolve(
        snapshot: &str,
        explicit: &[PathBuf],
        config: Option<PathBuf>,
        cwd: &Path,
        workspace: &Path,
        into: bool,
        partial: bool,
    ) -> Result<Self, Error> {
        let mut findings = Vec::new();
        let (root, path, relative) = if manifest::snapshot_id(snapshot) {
            let mut found = Vec::new();
            let mut remaining = 100_000;
            let mut remaining_bytes = 67_108_864;
            for root in roots(workspace, cwd, explicit, config)? {
                for path in discover(
                    &root,
                    snapshot,
                    &mut remaining,
                    &mut remaining_bytes,
                    &mut findings,
                )? {
                    let relative = path
                        .strip_prefix(&root)
                        .expect("discovered below root")
                        .components()
                        .map(|c| {
                            c.as_os_str()
                                .to_str()
                                .ok_or_else(|| Error::Workspace("unportable snapshot path".into()))
                        })
                        .collect::<Result<Vec<_>, _>>()?
                        .join("/");
                    found.push((root.clone(), path, relative));
                }
            }
            if found.len() != 1 {
                return Err(Error::Workspace(format!(
                    "{}: {snapshot}: {}",
                    if found.is_empty() {
                        "snapshot_not_found"
                    } else {
                        "snapshot_ambiguous"
                    },
                    found
                        .iter()
                        .map(|(_, p, _)| p.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            }
            found.pop().expect("one snapshot")
        } else {
            let path = cwd.join(snapshot);
            let sid = path
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| manifest::snapshot_id(s))
                .ok_or_else(|| {
                    Error::Workspace(format!(
                        "{} is not a snapshot folder; pass the p-... folder inside the archive",
                        crate::human::path(&path)
                    ))
                })?
                .to_owned();
            // Establish the direct-path boundary once, without accepting a linked leaf.
            let metadata = fs::symlink_metadata(&path).map_err(|e| io(&path, e))?;
            if storage::is_link(&metadata) || !metadata.is_dir() {
                return Err(Error::Workspace("snapshot is not a real directory".into()));
            }
            let root = storage::paths::plain(
                &fs::canonicalize(path.parent().expect("snapshot parent"))
                    .map_err(|e| io(&path, e))?,
            );
            (root.clone(), root.join(&sid), sid)
        };
        directory(&root, &path)?;
        let sid = path
            .file_name()
            .and_then(|s| s.to_str())
            .expect("validated sid")
            .to_owned();
        if sid.starts_with("c-") {
            if into {
                return Err(crate::cli::usage_error(
                    clap::error::ErrorKind::ArgumentConflict,
                    "--into cannot restore a contest snapshot",
                )
                .into());
            }
            return super::contest::resolve(root, path, relative, sid, findings, partial);
        }
        let manifest_path = path.join("manifest.json");
        let mut manifest_bytes = Vec::new();
        open(&root, &manifest_path)
            .map_err(|e| Error::Workspace(format!("manifest_invalid: {e}")))?
            .take(manifest::BYTE_LIMIT as u64 + 1)
            .read_to_end(&mut manifest_bytes)
            .map_err(|e| io(&manifest_path, e))?;
        if manifest_bytes.len() > manifest::BYTE_LIMIT {
            return Err(Error::Workspace(
                "manifest_invalid: manifest.json: manifest_too_large".into(),
            ));
        }
        let manifest = manifest::decode_restore_manifest(manifest_bytes.as_slice(), &sid)
            .map_err(|e| Error::Workspace(format!("manifest_invalid: {e}")))?;
        if !partial
            && manifest["contests"]
                .as_array()
                .is_some_and(|c| !c.is_empty())
        {
            return Err(Error::Workspace("contest member requires --partial".into()));
        }
        let mut source = Self {
            root,
            path,
            relative,
            sid,
            manifest,
            manifest_hash: hash(&manifest_bytes),
            findings,
            complete: true,
        };
        source.inspect()?;
        Ok(source)
    }

    pub fn tree(&self) -> &'static str {
        if self.sid.starts_with("c-") {
            "contest"
        } else {
            "problem"
        }
    }

    pub fn entries(&self, tree: &'static str) -> impl Iterator<Item = &Json> {
        self.manifest["entries"]
            .as_array()
            .expect("validated entries")
            .iter()
            .filter(move |e| e["tree"] == tree)
    }

    pub(super) fn inspect(&mut self) -> Result<(), Error> {
        let mut expected: BTreeMap<String, bool> = BTreeMap::new();
        for name in ["manifest.json", "summary.json", "config.json"] {
            expected.insert(name.into(), false);
        }
        expected.insert(self.tree().into(), true);
        if self.tree() == "contest" {
            expected.insert("intent.json".into(), false);
            expected.insert("members".into(), true);
        }
        for entry in self.manifest["entries"]
            .as_array()
            .expect("validated entries")
        {
            let tree = entry["tree"].as_str().expect("tree");
            expected.insert(tree.into(), true);
            expected.insert(
                format!("{tree}/{}", entry["path"].as_str().expect("path")),
                entry["kind"] == "dir",
            );
        }
        let mut remaining = 100_000;
        for entry in fs::read_dir(&self.path).map_err(|e| io(&self.path, e))? {
            charge(&mut remaining)?;
            let entry = entry.map_err(|e| io(&self.path, e))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let metadata = fs::symlink_metadata(entry.path()).map_err(|e| io(&entry.path(), e))?;
            let kind = if storage::is_link(&metadata) {
                "link_in_payload"
            } else if !metadata.is_file() && !metadata.is_dir() {
                "special_file"
            } else if !expected.contains_key(&name) {
                "extra_file"
            } else {
                ""
            };
            if !kind.is_empty() {
                self.findings.push(format!("{kind}: {name}"));
                if expected.contains_key(&name)
                    && !["summary.json", "config.json"].contains(&name.as_str())
                {
                    return Err(Error::Workspace(format!(
                        "snapshot_corrupt: {name}: {kind}"
                    )));
                }
                continue;
            }
            if expected[&name] != metadata.is_dir() {
                return Err(Error::Workspace(format!("snapshot_corrupt: {name}: type")));
            }
            if !metadata.is_dir() || (self.tree() == "contest" && name == "members") {
                continue;
            }
            // The metadata-only walker supports full-length relative paths on
            // APFS and never opens regular, linked, special or extra files.
            let inventory = storage::inventory_shape(&self.root, &entry.path(), &mut remaining)
                .map_err(|e| io(&entry.path(), e))?;
            let expected_paths: BTreeSet<_> = expected
                .keys()
                .map(|p| child(&self.path, p).display().to_string())
                .collect();
            for refusal in inventory.refusals {
                if refusal == "inventory_too_large"
                    || refusal
                        .split_once(": ")
                        .is_some_and(|(_, path)| expected_paths.contains(path))
                {
                    return Err(Error::Workspace(format!("snapshot_corrupt: {refusal}")));
                }
                self.findings.push(refusal);
            }
            for item in inventory.entries {
                let relative = format!("{name}/{}", item.path);
                match expected.get(&relative) {
                    Some(directory) if *directory != item.directory => {
                        return Err(Error::Workspace(format!(
                            "snapshot_corrupt: {relative}: type"
                        )));
                    }
                    None => self.findings.push(format!("extra_file: {relative}")),
                    _ => {}
                }
            }
        }
        Ok(())
    }
}
