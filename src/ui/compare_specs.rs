//! Best-effort retained invocation evidence; missing/pruned specs stay unknown.
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::report::wire;

// Per-terminal state is not invocation evidence. A trailing * denotes a prefix;
// all other names are exact. Keep PWD: it describes the child's normalized cwd.
const PER_TERMINAL_ENV: &[&str] = &[
    "OLDPWD",
    "SHLVL",
    "_",
    "TERM_SESSION_ID",
    "SSH_AUTH_SOCK",
    "SSH_AGENT_PID",
    "SSH_CLIENT",
    "SSH_CONNECTION",
    "SSH_TTY",
    "TMUX",
    "TMUX_PANE",
    "STY",
    "WINDOW",
    "WINDOWID",
    "GPG_TTY",
    "XDG_SESSION_ID",
    "XDG_VTNR",
    "WT_SESSION",
    "KITTY_*",
    "ITERM_*",
    "WEZTERM_*",
    "VSCODE_*",
    "TERM_PROGRAM*",
];

fn per_terminal(name: &std::ffi::OsStr) -> bool {
    let bytes = name.as_encoded_bytes();
    PER_TERMINAL_ENV.iter().any(|pattern| {
        if let Some(prefix) = pattern.strip_suffix('*') {
            bytes.starts_with(prefix.as_bytes())
        } else {
            bytes == pattern.as_bytes()
        }
    })
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Invocation {
    program: Vec<u8>,
    argv: Vec<Vec<u8>>,
    env: BTreeMap<Vec<u8>, Vec<u8>>,
    cwd: Vec<u8>,
}

fn native(value: &Value) -> Option<OsString> {
    wire::decode_native(&serde_json::to_vec(value).ok()?).ok()
}

// Work in lossless native bytes, including controls and non-Unicode arguments.
fn replace(bytes: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut offset = 0;
    while offset < bytes.len() {
        if !from.is_empty() && bytes[offset..].starts_with(from) {
            out.extend_from_slice(to);
            offset += from.len();
        } else {
            out.push(bytes[offset]);
            offset += 1;
        }
    }
    out
}

fn relative(path: &Path, base: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let common = path
        .components()
        .zip(base.components())
        .take_while(|(a, b)| a == b)
        .count();
    if common == 0 {
        return Some(path.to_owned()); // Different Windows volume.
    }
    let mut out = PathBuf::new();
    for _ in base.components().skip(common) {
        out.push("..");
    }
    for component in path.components().skip(common) {
        out.push(component);
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    Some(out)
}

fn invocation(runs: &Path, report: &Value, execution: &Value) -> Option<Invocation> {
    let job = report["job"]["id"].as_str()?;
    crate::storage::job::JobId::parse(job).ok()?;
    let job_dir = std::path::absolute(runs).ok()?.join(job);
    let reference = execution["spec"]["path"].as_str()?;
    let parts: Vec<_> = reference.split('/').collect();
    match parts.as_slice() {
        [_, "spec.json"] | ["iterations", _, "spec.json"] => {}
        _ => return None,
    }
    if parts
        .iter()
        .any(|part| part.is_empty() || *part == "." || *part == ".." || part.contains(['\\', ':']))
    {
        return None;
    }
    let path = parts
        .iter()
        .fold(job_dir.clone(), |path, part| path.join(part));
    let file = crate::tests_store::open_regular(&path).ok()?;
    // Execution/configuration contract caps persisted specs at 256 KiB.
    const CAP: u64 = 256 * 1024;
    let mut bytes = Vec::new();
    file.take(CAP + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > CAP {
        return None;
    }
    let spec = wire::read::read_json(&bytes).ok()?;
    wire::read::spec_digest(&spec).ok()?;
    let job_prefix = wire::native_bytes(job_dir.as_os_str());
    let normalize = |value: &std::ffi::OsStr| {
        let mut bytes = replace(&wire::native_bytes(value), &job_prefix, b"<job-dir>");
        bytes = replace(&bytes, job.as_bytes(), b"<job-id>");
        // Run ids are short (`r00000`), so only generated spellings are
        // normalised: a run directory under the job, or a whole value. A run
        // id embedded in user text stays, so real argument changes show.
        for run in report["executions"].as_array().into_iter().flatten() {
            let Some(run) = run["run"].as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            if bytes == run.as_bytes() {
                return b"<run-id>".to_vec();
            }
            for separator in *b"/\\" {
                let mut from = b"<job-dir>".to_vec();
                from.push(separator);
                let mut to = from.clone();
                from.extend_from_slice(run.as_bytes());
                to.extend_from_slice(b"<run-id>");
                bytes = replace(&bytes, &from, &to);
            }
        }
        bytes
    };
    let program = normalize(&native(spec.get("program")?)?);
    let argv = spec
        .get("args")?
        .as_array()?
        .iter()
        .map(|arg| Some(normalize(&native(arg)?)))
        .collect::<Option<Vec<_>>>()?;
    let mut env = BTreeMap::new();
    for pair in spec.get("env")?.as_array()? {
        let name = native(pair.get("name")?)?;
        let value = native(pair.get("value")?)?;
        if !per_terminal(&name) {
            env.insert(normalize(&name), normalize(&value));
        }
    }
    let cwd = PathBuf::from(native(spec.get("cwd")?)?);
    let cwd = normalize(relative(&cwd, path.parent()?)?.as_os_str());
    Some(Invocation {
        program,
        argv,
        env,
        cwd,
    })
}

pub(super) fn invocations(runs: &Path, report: &Value, test: &Value) -> Option<Vec<Invocation>> {
    let executions = report.get("executions")?.as_array()?;
    let range = test.get("executions")?;
    let first = usize::try_from(range.get("first")?.as_u64()?).ok()?;
    let count = usize::try_from(range.get("count")?.as_u64()?).ok()?;
    if count == 0 && report["target"]["kind"] != "files" {
        return None;
    }
    let mut specs = executions
        .get(first..first.checked_add(count)?)?
        .iter()
        .map(|execution| invocation(runs, report, execution))
        .collect::<Option<Vec<_>>>()?;
    let build = report.get("build")?;
    if !build.is_null() {
        // Cached builds have no retained execution in this job.
        let index = usize::try_from(build.get("execution")?.as_u64()?).ok()?;
        specs.push(invocation(runs, report, executions.get(index)?)?);
    }
    Some(specs)
}
