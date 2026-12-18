//! Untrusted saved-failure metadata. Listing never opens payload files.
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use toml_edit::{DocumentMut, Item, Table, TableLike};

use super::{MalformedRecord, RECORD_SIZE_LIMIT, Record, classify_tool_record};
use crate::jobs::engine::stress::FailureId;
use crate::names::PortableComponent;
use crate::report::wire;

const BUILD_ROLES: [&str; 7] = [
    "candidate",
    "checker",
    "validator",
    "interactor",
    "bridge",
    "generator",
    "brute",
];
const BATCH_ROLES: [&str; 5] = ["generator", "validator", "brute", "candidate", "checker"];
const INTERACTIVE_ROLES: [&str; 8] = [
    "generator",
    "validator",
    "brute",
    "brute_interactor",
    "brute_checker",
    "candidate",
    "candidate_interactor",
    "candidate_checker",
];

const TWO_PASS_ROLES: [&str; 10] = [
    "generator",
    "validator",
    "brute_run1",
    "brute_bridge",
    "brute_run2",
    "brute_checker",
    "candidate_run1",
    "candidate_bridge",
    "candidate_run2",
    "candidate_checker",
];

#[derive(Debug)]
pub(crate) struct Failure {
    pub id: String,
    pub class: String,
    pub role: String,
    pub reason: String,
    pub iteration: u64,
    pub seed: u64,
    pub interactor_seed: Option<u64>,
    pub interactor_result: Option<crate::report::JudgeResult>,
    pub interactor_class: Option<String>,
    pub solution_seed: Option<u64>,
    pub shape: String,
    pub created_at: String,
    pub binaries: &'static str,
    pub os: String,
    pub arch: String,
    pub answer: Option<String>,
    pub files: Vec<FailureFile>,
    pub shrunk_from: Option<ShrunkFrom>,
}

#[derive(Debug)]
pub(crate) struct ShrunkFrom {
    pub id: String,
    pub input_sha256: String,
}

#[derive(Debug)]
pub(crate) struct FailureFile {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

/// Resolve through the shared classifier, including blocked structural parents.
fn load_direct(
    problem_dir: &Path,
    problem: &str,
    id: &str,
) -> Result<(PathBuf, Box<Failure>), String> {
    let paths = entries(problem_dir).map_err(|(p, e)| format!("{}: {e}", p.display()))?;
    let path = paths
        .into_iter()
        .find(|p| p.file_name().is_some_and(|n| n == id))
        .ok_or_else(|| format!("{id}: missing saved failure"))?;
    let entry = classify(&path, problem);
    let failure = entry.failure.ok_or_else(|| {
        format!(
            "{id}: {}: {}",
            entry.state,
            entry.detail.unwrap_or_default()
        )
    })?;
    Ok((path, failure))
}

/// Prefer only a committed, valid child. A present invalid child is an error.
pub(crate) fn load(
    problem_dir: &Path,
    problem: &str,
    id: &str,
) -> Result<(PathBuf, Box<Failure>), String> {
    let parsed = FailureId::parse(id).map_err(str::to_owned)?;
    let (directory, original) = load_direct(problem_dir, problem, id)?;
    if parsed.shrunk {
        return Ok((directory, original));
    }
    let child_id = format!("{id}-s");
    let child_path = directory.with_file_name(&child_id);
    match fs::symlink_metadata(&child_path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((directory, original)),
        Err(error) => return Err(format!("{child_id}: {error}")),
        Ok(_) => {}
    }
    let (path, child) = load_direct(problem_dir, problem, &child_id)?;
    let provenance = child
        .shrunk_from
        .as_ref()
        .ok_or_else(|| format!("{child_id}: missing shrunk_from"))?;
    let input = original
        .files
        .iter()
        .find(|file| file.path == "input")
        .ok_or_else(|| format!("{id}: missing listed input"))?;
    if provenance.id != original.id || provenance.input_sha256 != input.sha256 {
        return Err(format!(
            "{child_id}: shrunk_from differs from original id or input hash"
        ));
    }
    Ok((path, child))
}

impl Failure {
    /// Open each component without following links. The final handle decides
    /// file type; only listed payloads can reach the copy callback.
    pub(crate) fn copy_verified<T>(
        &self,
        directory: &Path,
        name: &str,
        copy: impl FnOnce(&mut dyn Read) -> io::Result<T>,
    ) -> io::Result<T> {
        let listed = self
            .files
            .iter()
            .find(|f| f.path == name)
            .ok_or_else(|| io::Error::other(format!("{name}: not listed in failure.toml")))?;
        let relative: PathBuf = name.split('/').collect();
        let path = super::checked_path(directory, &relative, false)
            .map_err(|e| io::Error::other(e.to_string()))?;
        let file = open_regular(&path)?;
        struct Hashing<R> {
            inner: R,
            hash: Sha256,
            bytes: u64,
        }
        impl<R: Read> Read for Hashing<R> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let n = self.inner.read(buf)?;
                self.hash.update(&buf[..n]);
                self.bytes += n as u64;
                Ok(n)
            }
        }
        let mut reader = Hashing {
            inner: file.take(listed.bytes.saturating_add(1)),
            hash: Sha256::new(),
            bytes: 0,
        };
        let result = copy(&mut reader)?;
        if reader.bytes != listed.bytes || format!("{:x}", reader.hash.finalize()) != listed.sha256
        {
            return Err(io::Error::other(format!(
                "{name}: length or SHA-256 mismatch"
            )));
        }
        Ok(result)
    }
}

pub(crate) fn open_regular(path: &Path) -> io::Result<fs::File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        };
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if super::is_link(&metadata) || !metadata.is_file() {
        return Err(io::Error::other("expected a regular file, no links"));
    }
    Ok(file)
}

#[derive(Debug)]
pub(crate) struct Entry {
    pub name: OsString,
    pub state: &'static str,
    pub detail: Option<String>,
    pub failure: Option<Box<Failure>>,
}

/// Check both parent components separately; absent parents are an empty listing.
/// A blocked path is returned with its own path for fsck's single finding.
pub(crate) fn entries(problem: &Path) -> Result<Vec<PathBuf>, (PathBuf, io::Error)> {
    let mut dir = problem.to_owned();
    for component in ["stress", "failures"] {
        dir.push(component);
        match fs::symlink_metadata(&dir) {
            Ok(m) if m.is_dir() && !super::is_link(&m) => {}
            Ok(_) => return Err((dir, io::Error::other("expected directory, no links"))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err((dir, e)),
        }
    }
    let listing = fs::read_dir(&dir).map_err(|e| (dir.clone(), e))?;
    let mut paths = Vec::new();
    for entry in listing {
        paths.push(entry.map_err(|e| (dir.clone(), e))?.path());
    }
    paths.sort_by_cached_key(|p| wire::native_bytes(p.file_name().expect("entry name")));
    Ok(paths)
}

pub(crate) fn classify(path: &Path, problem: &str) -> Entry {
    let name = path.file_name().unwrap_or_default().to_owned();
    let mut entry = Entry {
        name,
        state: "unexpected",
        detail: None,
        failure: None,
    };
    let id = match entry.name.to_str().and_then(|s| FailureId::parse(s).ok()) {
        Some(id) => id,
        None => {
            entry.detail = Some("entry name is not a saved-failure id".into());
            return entry;
        }
    };
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() && !super::is_link(&m) => {}
        Ok(_) => {
            entry.detail = Some("entry is not a directory (no links)".into());
            return entry;
        }
        Err(e) => {
            entry.detail = Some(format!("cannot inspect entry: {e}"));
            return entry;
        }
    }
    let record = read_manifest(&path.join("failure.toml"), &id, problem);
    let (state, detail) = match record {
        Record::Valid(failure) => {
            entry.state = "valid";
            entry.failure = Some(Box::new(failure));
            return entry;
        }
        Record::Missing => ("missing", "failure.toml is missing".into()),
        Record::Unreadable(e) => ("unreadable", e.to_string()),
        Record::Malformed(e) => ("malformed", e.to_string()),
        Record::TooNew { schema, supported } => {
            ("too_new", format!("schema {schema}, supported {supported}"))
        }
    };
    entry.state = state;
    entry.detail = Some(detail);
    entry
}

fn read_manifest(path: &Path, id: &FailureId, problem: &str) -> Record<Failure, String> {
    let result = open_regular(path).and_then(|file| {
        let mut bytes = Vec::new();
        file.take(RECORD_SIZE_LIMIT as u64 + 1)
            .read_to_end(&mut bytes)?;
        Ok(bytes)
    });
    match result {
        Ok(bytes) if bytes.len() > RECORD_SIZE_LIMIT => {
            Record::Malformed(MalformedRecord::TooLarge {
                limit: RECORD_SIZE_LIMIT,
            })
        }
        Ok(bytes) => classify_tool_record(&bytes, 1, |doc| validate(doc, id, problem)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // A dangling reparse point must remain unreadable on Windows too.
            if fs::symlink_metadata(path).is_ok() {
                Record::Unreadable(e)
            } else {
                Record::Missing
            }
        }
        Err(e) => Record::Unreadable(e),
    }
}

fn keys(table: &dyn TableLike, allowed: &[&str]) -> Result<(), String> {
    for (key, _) in table.iter() {
        if !allowed.contains(&key) {
            return Err(format!("unknown key {key}"));
        }
    }
    Ok(())
}
fn string<'a>(table: &'a dyn TableLike, key: &str) -> Result<&'a str, String> {
    table
        .get(key)
        .and_then(Item::as_str)
        .ok_or_else(|| format!("{key} must be a string"))
}
fn number(table: &dyn TableLike, key: &str) -> Result<u64, String> {
    super::job_seq::parse_decimal_u64(string(table, key)?)
        .ok_or_else(|| format!("{key} must be a canonical u64 decimal string"))
}
fn token<'a>(table: &'a dyn TableLike, key: &str, allowed: &[&str]) -> Result<&'a str, String> {
    let value = string(table, key)?;
    if allowed.contains(&value) {
        Ok(value)
    } else {
        Err(format!("invalid {key}: {value}"))
    }
}
fn hash(table: &dyn TableLike, key: &str) -> Result<(), String> {
    let value = string(table, key)?;
    if value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        Ok(())
    } else {
        Err(format!("{key} must be 64 lowercase hex digits"))
    }
}
fn build_provenance(build: &dyn TableLike, origin: &str) -> Result<(), String> {
    match (
        build.contains_key("spec_sha256"),
        build.contains_key("cache_key"),
    ) {
        (true, false) if origin == "built" => hash(build, "spec_sha256"),
        (false, true) if origin == "built" => hash(build, "cache_key"),
        (false, false) if origin != "built" => Ok(()),
        _ => Err(
            "built roles need exactly one build spec or cache key; other roles need neither".into(),
        ),
    }
}

fn tables<'a>(doc: &'a DocumentMut, key: &str, cap: usize) -> Result<Vec<&'a Table>, String> {
    let item = doc.get(key).ok_or_else(|| format!("missing {key}"))?;
    // An empty array is the TOML spelling of an empty array of tables.
    if item.as_array().is_some_and(|a| a.is_empty()) {
        return Ok(Vec::new());
    }
    let array = item
        .as_array_of_tables()
        .ok_or_else(|| format!("{key} must be an array of tables"))?;
    if array.len() > cap {
        return Err(format!("too many {key} entries"));
    }
    Ok(array.iter().collect())
}
fn native(value: &toml_edit::Value) -> Result<(), String> {
    let table = value
        .as_inline_table()
        .ok_or("argv must contain native inline tables")?;
    if table.len() != 1 {
        return Err("native value needs one representation".into());
    }
    let eligible = |bytes: &[u8]| {
        std::str::from_utf8(bytes).is_ok_and(|s| !s.chars().any(|c| c <= '\u{1f}' || c == '\u{7f}'))
    };
    if let Some(text) = table.get("utf8").and_then(toml_edit::Value::as_str) {
        if eligible(text.as_bytes()) {
            return Ok(());
        }
    } else if let Some(text) = table.get("bytes_b64").and_then(toml_edit::Value::as_str) {
        let bytes = wire::decode_base64(text).map_err(|e| e.to_string())?;
        if !eligible(&bytes) {
            return Ok(());
        }
    }
    Err("invalid or noncanonical native value".into())
}
fn file_path(path: &str) -> Result<(), String> {
    let parts = path.split('/').collect::<Vec<_>>();
    if parts.len() > 16 {
        return Err("file path exceeds depth 16".into());
    }
    for part in &parts {
        PortableComponent::new(*part).map_err(|e| format!("invalid file path: {e}"))?;
    }
    let valid = match parts.as_slice() {
        ["input"] => true,
        ["out" | "err", role] => {
            BATCH_ROLES.contains(role)
                || INTERACTIVE_ROLES.contains(role)
                || TWO_PASS_ROLES.contains(role)
        }
        ["judge", role, "report" | "tout"] => {
            BATCH_ROLES.contains(role)
                || INTERACTIVE_ROLES.contains(role)
                || TWO_PASS_ROLES.contains(role)
        }
        ["transcript", "brute" | "candidate", _, ..] => true,
        ["bin", role, _, ..] => BUILD_ROLES.contains(role),
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err(format!("invalid file path layout: {path}"))
    }
}

pub(crate) fn validate(
    doc: &DocumentMut,
    id: &FailureId,
    problem: &str,
) -> Result<Failure, String> {
    let root = doc.as_table();
    keys(
        root,
        &[
            "schema",
            "id",
            "problem",
            "job",
            "created_at",
            "cpf_version",
            "os",
            "arch",
            "shape",
            "class",
            "role",
            "reason",
            "iteration",
            "start_seed",
            "size",
            "candidate_verdict",
            "interactor_result",
            "shrunk_from",
            "shrink",
            "check_kind",
            "source",
            "judge",
            "answer",
            "seeds",
            "run",
            "build",
            "file",
        ],
    )?;
    if root.contains_key("size") && !(1..=i64::MAX as u64).contains(&number(root, "size")?) {
        return Err("size is outside 1..=2^63-1".into());
    }
    if root.contains_key("candidate_verdict") {
        token(
            root,
            "candidate_verdict",
            &[
                "wrong_answer",
                "presentation_error",
                "scored",
                "nonzero_exit",
                "signal",
                "runtime_error",
                "wall_deadline",
                "output_budget",
                "memory_limit",
                "cpu_time_limit",
                "session_limit",
                "idle",
            ],
        )?;
    }
    let shrunk_from = if id.shrunk {
        let from = root
            .get("shrunk_from")
            .and_then(Item::as_table_like)
            .ok_or("shrunk child needs shrunk_from")?;
        keys(from, &["id", "seed", "size", "input_bytes", "input_sha256"])?;
        let mut original_id = id.clone();
        original_id.shrunk = false;
        if string(from, "id")? != original_id.to_string() {
            return Err("shrunk_from id differs from original id".into());
        }
        number(from, "seed")?;
        if !(1..=i64::MAX as u64).contains(&number(from, "size")?) {
            return Err("shrunk_from size is outside 1..=2^63-1".into());
        }
        number(from, "input_bytes")?;
        hash(from, "input_sha256")?;
        let shrink = root
            .get("shrink")
            .and_then(Item::as_table_like)
            .ok_or("shrunk child needs shrink")?;
        keys(shrink, &["attempt", "attempts", "stop", "elapsed_us"])?;
        let attempts = number(shrink, "attempts")?;
        if !(1..=1000).contains(&attempts) || number(shrink, "attempt")? >= attempts {
            return Err("invalid shrink attempt counts".into());
        }
        token(
            shrink,
            "stop",
            &[
                "schedule_exhausted",
                "budget",
                "attempts",
                "cancelled",
                "infrastructure",
                "admission_closed",
                "cleanup_failed",
            ],
        )?;
        number(shrink, "elapsed_us")?;
        if number(root, "size")? >= number(from, "size")? {
            return Err("shrunk size must be smaller than original size".into());
        }
        string(root, "candidate_verdict")?;
        Some(ShrunkFrom {
            id: original_id.to_string(),
            input_sha256: string(from, "input_sha256")?.into(),
        })
    } else {
        if root.contains_key("shrunk_from") || root.contains_key("shrink") {
            return Err("shrink provenance on an original failure".into());
        }
        None
    };
    let name = id.to_string();
    if string(root, "id")? != name {
        return Err("id differs from entry name".into());
    }
    if string(root, "problem")? != problem {
        return Err("problem differs from selected identity".into());
    }
    crate::storage::job::JobId::parse(string(root, "job")?).map_err(|e| e.to_string())?;
    let created_at = string(root, "created_at")?;
    let stamp = created_at.as_bytes();
    if stamp.len() != 24
        || !stamp.iter().enumerate().all(|(i, b)| match i {
            4 | 7 => *b == b'-',
            10 => *b == b'T',
            13 | 16 => *b == b':',
            19 => *b == b'.',
            23 => *b == b'Z',
            _ => b.is_ascii_digit(),
        })
        || created_at.parse::<jiff::Timestamp>().is_err()
        || &created_at[17..19] > "59"
    {
        return Err("created_at must be a UTC millisecond timestamp".into());
    }
    for key in ["cpf_version", "os", "arch"] {
        string(root, key)?;
    }
    let shape = token(root, "shape", &["batch", "interactive", "run_twice"])?;
    let roles: &[&str] = if shape == "run_twice" {
        &TWO_PASS_ROLES
    } else if shape == "batch" {
        &BATCH_ROLES
    } else {
        &INTERACTIVE_ROLES
    };
    let class = token(
        root,
        "class",
        &[
            "generator_failure",
            "validator_failure",
            "oracle_failure",
            "judge_failure",
            "candidate_failure",
        ],
    )?;
    if (id.shrunk || root.contains_key("candidate_verdict")) && class != "candidate_failure" {
        return Err("shrink metadata requires candidate_failure".into());
    }
    let role = token(root, "role", roles)?;
    let reason = token(
        root,
        "reason",
        &[
            "wall_deadline",
            "output_budget",
            "memory_limit",
            "cpu_time_limit",
            "signal",
            "nonzero_exit",
            "validation_failed",
            "invalid_input",
            "exit_code",
            "invalid_answer",
            "wrong_answer",
            "presentation_error",
            "score_below_threshold",
            "runtime_error",
            "session_limit",
            "idle",
            "score_below_scale",
            "checking_unverified",
            "declared_fail",
            "exit_unsupported",
            "outcome_unsupported",
            "points_not_enabled",
            "outside_authority",
            "report_missing",
            "report_not_regular",
            "report_unreadable",
            "report_too_large",
            "report_undecodable",
            "report_malformed",
            "report_schema",
            "points_invalid",
            "disagreement",
            "tout_missing",
            "tout_not_regular",
            "tout_unreadable",
            "tout_too_large",
            "dialogue_output",
            "peer_allowance_expired",
            "token_mismatch",
            "line_mismatch",
            "byte_mismatch",
            "count_mismatch",
            "class_mismatch",
            "integer_mismatch",
            "tolerance",
            "ulp_excess",
            "out_of_range",
            "incomplete_output",
        ],
    )?;
    decision(class, role, reason, shape)?;
    if root.contains_key("candidate_verdict") {
        let expected = match reason {
            "score_below_threshold" => "scored",
            "wrong_answer" | "presentation_error" | "nonzero_exit" | "signal" | "runtime_error"
            | "wall_deadline" | "output_budget" | "memory_limit" | "cpu_time_limit"
            | "session_limit" | "idle" => reason,
            _ => "wrong_answer",
        };
        if string(root, "candidate_verdict")? != expected {
            return Err("candidate_verdict differs from candidate failure reason".into());
        }
    }
    let iteration = number(root, "iteration")?;
    if iteration != id.iteration {
        return Err("iteration differs from id".into());
    }
    let start = number(root, "start_seed")?;
    token(root, "check_kind", &["compare", "checker", "interactive"])?;
    hash(root, "source")?;
    if root.contains_key("judge") {
        hash(root, "judge")?;
    }
    let seeds = root
        .get("seeds")
        .and_then(Item::as_table_like)
        .ok_or("seeds must be a table")?;
    keys(seeds, &["generator", "interactor", "solution"])?;
    let seed = number(seeds, "generator")?;
    let original_seed = if id.shrunk {
        number(
            root.get("shrunk_from")
                .and_then(Item::as_table_like)
                .expect("validated provenance"),
            "seed",
        )?
    } else {
        seed
    };
    if start.checked_add(iteration) != Some(original_seed) {
        return Err("generator seed differs from start_seed + iteration".into());
    }
    for key in ["interactor", "solution"] {
        if seeds.contains_key(key) {
            number(seeds, key)?;
        }
    }
    if shape != "interactive"
        && (seeds.contains_key("interactor") || seeds.contains_key("solution"))
    {
        return Err("batch failure has interactive seeds".into());
    }
    let runs = tables(doc, "run", if shape == "run_twice" { 10 } else { 8 })?;
    let mut previous = None;
    let mut admitted = HashSet::new();
    let mut brute_passed = false;
    for run in &runs {
        keys(
            *run,
            &[
                "role",
                "stage",
                "argv",
                "spec_sha256",
                "class",
                "result",
                "pass",
            ],
        )?;
        let role = token(*run, "role", roles)?;
        let index = roles
            .iter()
            .position(|r| *r == role)
            .expect("validated role");
        if previous.is_some_and(|p| p >= index) {
            return Err("run roles out of admission order or duplicated".into());
        }
        previous = Some(index);
        admitted.insert(role);
        let stage = match role {
            "candidate" | "candidate_run1" | "candidate_run2" => "run",
            "brute_run1" | "brute_run2" => "brute",
            "brute_bridge" | "candidate_bridge" => "bridge",
            "brute_interactor" | "candidate_interactor" => "interactor",
            "brute_checker" | "candidate_checker" => "checker",
            role => role,
        };
        if string(*run, "stage")? != stage {
            return Err("run stage differs from role".into());
        }
        let pass = match role {
            "brute_run1" | "candidate_run1" => Some(1),
            "brute_run2" | "candidate_run2" => Some(2),
            _ => None,
        };
        if let Some(pass) = pass {
            if run.get("pass").and_then(Item::as_integer) != Some(pass) {
                return Err("pass differs from run role".into());
            }
        } else if run.contains_key("pass") {
            return Err("pass on a non-pass run".into());
        }
        hash(*run, "spec_sha256")?;
        let run_class = token(
            *run,
            "class",
            &[
                "exited_zero",
                "nonzero_exit",
                "signal",
                "wall_deadline",
                "output_budget",
                "memory_limit",
                "cpu_time_limit",
                "infrastructure",
                "cancelled",
                "not_started",
                "started",
                "admitted",
                "transferred",
                "skipped",
            ],
        )?;
        brute_passed |= role == "brute" && run_class == "exited_zero";
        let argv = run
            .get("argv")
            .and_then(Item::as_array)
            .ok_or("argv must be an array")?;
        if argv.is_empty() {
            return Err("argv must include the resolved program".into());
        }
        for arg in argv {
            native(arg)?;
        }
        if run.contains_key("result") {
            if !matches!(stage, "checker" | "validator" | "interactor" | "bridge") {
                return Err("result on a non-judge run".into());
            }
            token(
                *run,
                "result",
                &[
                    "passed",
                    "rejected",
                    "scored",
                    "judge_failed",
                    "unverified",
                    "not_read",
                ],
            )?;
        }
    }
    if !admitted.contains("generator") || !admitted.contains(role) {
        return Err("missing generator or deciding run".into());
    }
    let build_roles = if shape == "run_twice" {
        [
            "candidate",
            "checker",
            "validator",
            "bridge",
            "generator",
            "brute",
        ]
    } else {
        [
            "candidate",
            "checker",
            "validator",
            "interactor",
            "generator",
            "brute",
        ]
    };
    let builds = tables(doc, "build", 6)?;
    let mut previous = None;
    let mut preserved = 0;
    let mut programs = HashSet::new();
    let mut declared = HashSet::new();
    for build in &builds {
        keys(
            *build,
            &[
                "role",
                "origin",
                "spec_sha256",
                "cache_key",
                "content_sha256",
                "program",
                "omitted",
            ],
        )?;
        let role = token(*build, "role", &build_roles)?;
        let index = build_roles
            .iter()
            .position(|r| *r == role)
            .expect("validated role");
        if previous.is_some_and(|p| p >= index) {
            return Err("build roles out of order or duplicated".into());
        }
        previous = Some(index);
        declared.insert(role);
        let origin = token(*build, "origin", &["built", "build_free", "prebuilt"])?;
        hash(*build, "content_sha256")?;
        build_provenance(*build, origin)?;
        match (build.get("program"), build.get("omitted")) {
            (Some(_), None) => {
                if string(*build, "program")? != format!("bin/{role}") {
                    return Err("program differs from bin/role".into());
                }
                programs.insert(role);
                preserved += 1;
            }
            (None, Some(_)) => {
                token(
                    *build,
                    "omitted",
                    &["too_large", "job_cap", "retention_budget", "io"],
                )?;
            }
            _ => return Err("build needs exactly one of program or omitted".into()),
        }
    }
    if builds.is_empty() {
        return Err("missing builds".into());
    }
    if !declared.contains("candidate")
        || admitted.iter().any(|role| {
            let build_role = match *role {
                "brute_interactor" | "candidate_interactor" => "interactor",
                "brute_run1" | "brute_run2" => "brute",
                "candidate_run1" | "candidate_run2" => "candidate",
                "brute_bridge" | "candidate_bridge" => "bridge",
                "brute_checker" | "candidate_checker" => "checker",
                role => role,
            };
            !declared.contains(build_role)
        })
    {
        return Err("missing build for candidate or admitted role".into());
    }
    let has_judge = ["checker", "validator", "interactor", "bridge"]
        .iter()
        .any(|role| declared.contains(role));
    if root.contains_key("judge") != has_judge {
        return Err("judge fingerprint must be present exactly when judge roles exist".into());
    }
    let files = tables(doc, "file", 4096)?;
    let mut paths = HashSet::new();
    let mut previous: Option<&str> = None;
    let mut listed_programs = HashSet::new();
    let answer_path = if shape == "run_twice" {
        "out/brute_run2"
    } else {
        "out/brute"
    };
    let mut answer_listed = false;
    let mut payloads = Vec::new();
    for file in files {
        keys(file, &["path", "bytes", "sha256"])?;
        let path = string(file, "path")?;
        file_path(path)?;
        if previous.is_some_and(|p| p >= path) {
            return Err("file paths are not in byte order".into());
        }
        previous = Some(path);
        if !paths.insert(crate::names::collision_key(path)) {
            return Err("file paths have equal collision keys".into());
        }
        number(file, "bytes")?;
        hash(file, "sha256")?;
        payloads.push(FailureFile {
            path: path.into(),
            bytes: number(file, "bytes")?,
            sha256: string(file, "sha256")?.into(),
        });
        if let Some(rest) = path.strip_prefix("bin/") {
            let role = rest.split('/').next().expect("validated path");
            if !programs.contains(role) {
                return Err("file belongs to an omitted or unknown program".into());
            }
            listed_programs.insert(role);
        }
        answer_listed |= path == answer_path;
    }
    if id.shrunk && !paths.contains("input") {
        return Err("shrunk child needs a listed input".into());
    }
    if programs != listed_programs {
        return Err("preserved program has no listed files".into());
    }
    let has_answer = if shape == "run_twice" {
        admitted.contains("brute_run2") && admitted.contains("candidate_run1")
    } else {
        shape == "batch"
            && brute_passed
            && !(class == "oracle_failure" && reason == "invalid_answer")
    };
    if root.contains_key("answer") != has_answer {
        return Err("answer presence differs from the brute answer rule".into());
    }
    if root.contains_key("answer")
        && (shape == "interactive" || string(root, "answer")? != answer_path || !answer_listed)
    {
        return Err("answer must name the listed batch brute output".into());
    }
    let interactor_class = runs
        .iter()
        .find_map(|run| {
            (string(*run, "role").ok() == Some("candidate_interactor"))
                .then(|| string(*run, "class").map(str::to_owned))
        })
        .transpose()?;
    let interactor_result = root
        .get("interactor_result")
        .map(|_| {
            if shape != "interactive" {
                return Err("interactor result on noninteractive failure".to_owned());
            }
            let value = wire::read::read_json(string(root, "interactor_result")?.as_bytes())
                .map_err(|e| e.to_string())?;
            wire::read::read_judge_result(&value).map_err(|e| e.to_string())
        })
        .transpose()?;
    let interactor_seed = seeds
        .contains_key("interactor")
        .then(|| number(seeds, "interactor"))
        .transpose()?;
    let solution_seed = seeds
        .contains_key("solution")
        .then(|| number(seeds, "solution"))
        .transpose()?;
    Ok(Failure {
        os: string(root, "os")?.into(),
        arch: string(root, "arch")?.into(),
        answer: root
            .get("answer")
            .map(|_| string(root, "answer").map(str::to_owned))
            .transpose()?,
        files: payloads,
        shrunk_from,
        id: name,
        class: class.into(),
        role: role.into(),
        reason: reason.into(),
        iteration,
        seed,
        interactor_seed,
        interactor_result,
        interactor_class,
        solution_seed,
        shape: shape.into(),
        created_at: created_at.into(),
        binaries: if preserved == 0 {
            "none"
        } else if preserved == builds.len() {
            "all"
        } else {
            "partial"
        },
    })
}

fn decision(class: &str, role: &str, reason: &str, shape: &str) -> Result<(), String> {
    let runtime = [
        "wall_deadline",
        "output_budget",
        "memory_limit",
        "cpu_time_limit",
        "signal",
        "nonzero_exit",
    ]
    .contains(&reason);
    let session = [
        "wrong_answer",
        "presentation_error",
        "wall_deadline",
        "output_budget",
        "memory_limit",
        "cpu_time_limit",
        "runtime_error",
        "session_limit",
        "idle",
    ]
    .contains(&reason);
    if shape == "run_twice" {
        let comparison = [
            "token_mismatch",
            "line_mismatch",
            "byte_mismatch",
            "count_mismatch",
            "class_mismatch",
            "integer_mismatch",
            "tolerance",
            "ulp_excess",
            "out_of_range",
            "incomplete_output",
        ]
        .contains(&reason);
        let valid = match class {
            "generator_failure" => role == "generator" && runtime,
            "validator_failure" => {
                role == "validator"
                    && (runtime
                        || ["validation_failed", "invalid_input", "exit_code"].contains(&reason))
            }
            "oracle_failure" => match role {
                "brute_run1" => runtime,
                "brute_run2" => runtime || reason == "invalid_answer",
                "brute_bridge" | "brute_checker" => {
                    ["wrong_answer", "presentation_error", "score_below_scale"].contains(&reason)
                }
                _ => false,
            },
            "judge_failure" => match role {
                "brute_run1" | "brute_run2" | "candidate_run1" | "candidate_run2" => {
                    reason == "checking_unverified"
                }
                "brute_bridge" | "brute_checker" | "candidate_bridge" | "candidate_checker" => true,
                _ => false,
            },
            "candidate_failure" => match role {
                "candidate_run1" => runtime,
                "candidate_run2" => runtime || comparison,
                "candidate_bridge" | "candidate_checker" => [
                    "wrong_answer",
                    "presentation_error",
                    "score_below_threshold",
                ]
                .contains(&reason),
                _ => false,
            },
            _ => false,
        };
        return if valid {
            Ok(())
        } else {
            Err("class, deciding role and reason disagree".into())
        };
    }
    let valid = match class {
        "generator_failure" => role == "generator" && runtime,
        "validator_failure" => {
            role == "validator"
                && (runtime
                    || ["validation_failed", "invalid_input", "exit_code"].contains(&reason))
        }
        "oracle_failure" => {
            role == "brute"
                && if shape == "batch" {
                    runtime || reason == "invalid_answer"
                } else {
                    session || reason == "score_below_scale"
                }
        }
        "judge_failure" => {
            if shape == "batch" {
                role == "checker"
            } else {
                [
                    "brute_interactor",
                    "brute_checker",
                    "candidate_interactor",
                    "candidate_checker",
                ]
                .contains(&role)
            }
        }
        "candidate_failure" => {
            if shape == "batch" {
                (role == "candidate"
                    && (runtime
                        || [
                            "token_mismatch",
                            "line_mismatch",
                            "byte_mismatch",
                            "count_mismatch",
                            "class_mismatch",
                            "integer_mismatch",
                            "tolerance",
                            "ulp_excess",
                            "out_of_range",
                            "incomplete_output",
                        ]
                        .contains(&reason)))
                    || (role == "checker"
                        && [
                            "wrong_answer",
                            "presentation_error",
                            "score_below_threshold",
                        ]
                        .contains(&reason))
            } else {
                role == "candidate" && (session || reason == "score_below_threshold")
            }
        }
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err("class, deciding role and reason disagree".into())
    }
}

#[cfg(test)]
mod memory_tests {
    #[test]
    fn build_provenance_accepts_cache_keys_and_rejects_ambiguous_or_nonbuilt_keys() {
        use toml_edit::{DocumentMut, value};
        let digest = "0".repeat(64);
        let name = "f-0123456789abcdef0123456789abcdef-0-0";
        let id = super::FailureId::parse(name).unwrap();
        let manifest = format!(
            r#"schema = 1
id = '{name}'
problem = 'local:A'
job = '20261124101500123-0123456789abcdef'
created_at = '2026-11-24T10:15:03.456Z'
cpf_version = '0.3.0'
os = 'linux'
arch = 'x86_64'
shape = 'batch'
class = 'generator_failure'
role = 'generator'
reason = 'nonzero_exit'
iteration = '0'
start_seed = '42'
check_kind = 'compare'
source = '{digest}'
[seeds]
generator = '42'
[[run]]
role = 'generator'
stage = 'generator'
argv = [{{utf8 = '/usr/bin/python3'}}]
spec_sha256 = '{digest}'
class = 'nonzero_exit'
[[build]]
role = 'candidate'
origin = 'built'
content_sha256 = '{digest}'
omitted = 'io'
[[build]]
role = 'generator'
origin = 'build_free'
content_sha256 = '{digest}'
omitted = 'io'
[[file]]
path = 'input'
bytes = '0'
sha256 = 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855'
"#
        );
        let check = |origin: &str, spec: Option<&str>, cache: Option<&str>| {
            let mut doc: DocumentMut = manifest.parse().unwrap();
            let build = doc["build"]
                .as_array_of_tables_mut()
                .unwrap()
                .get_mut(0)
                .unwrap();
            build["origin"] = value(origin);
            if let Some(spec) = spec {
                build["spec_sha256"] = value(spec);
            }
            if let Some(cache) = cache {
                build["cache_key"] = value(cache);
            }
            super::validate(&doc, &id, "local:A")
        };
        check("built", None, Some(&digest)).unwrap();
        check("built", Some(&digest), None).unwrap();
        assert!(check("built", Some(&digest), Some(&digest)).is_err());
        assert!(check("built", None, None).is_err());
        for origin in ["build_free", "prebuilt"] {
            assert!(check(origin, None, Some(&digest)).is_err());
            assert!(check(origin, Some(&digest), None).is_err());
            check(origin, None, None).unwrap();
        }
        for invalid in ["a".repeat(63), "A".repeat(64), "z".repeat(64)] {
            assert!(check("built", None, Some(&invalid)).is_err());
        }
    }

    #[test]
    fn two_pass_unverified_passes_are_judge_failures_only() {
        for role in [
            "brute_run1",
            "brute_run2",
            "candidate_run1",
            "candidate_run2",
        ] {
            super::decision("judge_failure", role, "checking_unverified", "run_twice").unwrap();
            for reason in ["nonzero_exit", "report_malformed"] {
                assert!(super::decision("judge_failure", role, reason, "run_twice").is_err());
            }
            assert!(
                super::decision("judge_failure", role, "checking_unverified", "batch").is_err()
            );
        }
    }

    #[test]
    fn saved_resource_failure_reasons_keep_their_deciding_roles() {
        for (class, role, shape) in [
            ("generator_failure", "generator", "batch"),
            ("validator_failure", "validator", "batch"),
            ("oracle_failure", "brute", "batch"),
            ("candidate_failure", "candidate", "batch"),
            ("judge_failure", "checker", "batch"),
            ("oracle_failure", "brute", "interactive"),
            ("candidate_failure", "candidate", "interactive"),
            ("judge_failure", "brute_interactor", "interactive"),
            ("judge_failure", "candidate_checker", "interactive"),
        ] {
            for reason in ["memory_limit", "cpu_time_limit"] {
                super::decision(class, role, reason, shape).unwrap();
            }
        }
        for reason in ["memory_limit", "cpu_time_limit"] {
            assert!(super::decision("candidate_failure", "checker", reason, "batch").is_err());
        }
    }
}
