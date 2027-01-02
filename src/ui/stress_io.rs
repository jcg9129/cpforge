//! Worker-only reads of public stress documents and retained contract paths.
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;
use toml_edit::DocumentMut;

use super::{Failure, Final, Input, Listing, Loaded, Work, doc, number, small};
use crate::ui::details::{CAP, Capture};
use crate::ui::runner::{Captured, ProcessRunner, Request, capture_until, document_until};

pub(super) fn promoted(captured: Captured) -> doc::Result<String> {
    if let Some(error) = captured.error {
        return Err(error);
    }
    let first = |bytes: &[u8]| {
        bytes
            .split(|byte| *byte == b'\n')
            .map(<[u8]>::trim_ascii)
            .find(|line| !line.is_empty())
            .map(|line| crate::ui::details::escape(line, false))
    };
    if captured.code != Some(0) {
        let reason = first(&captured.stderr).unwrap_or_else(|| "no message".into());
        return Err(match captured.code {
            Some(code) => format!("exit {code}: {reason}"),
            None => format!("terminated: {reason}"),
        });
    }
    let stdout = std::str::from_utf8(&captured.stdout)
        .map_err(|_| "cpf test add printed a non-UTF-8 test id")?;
    let mut lines = stdout.lines().filter(|line| !line.trim().is_empty());
    match (lines.next().map(str::trim), lines.next()) {
        (Some(id), None) if crate::names::Identifier::new(id).is_ok() => Ok(id.to_owned()),
        _ => Err("cpf test add did not print a single test id".into()),
    }
}
fn refusal(v: &Value) -> doc::Result<()> {
    if v["document"] == "error" {
        doc::envelope(v, "error")?;
        return Err(format!("Refused: {}", doc::text(&v["error"]["message"])?));
    }
    Ok(())
}
pub(super) fn listing(bytes: &[u8]) -> doc::Result<Listing> {
    let v = crate::report::wire::read::read_json(bytes).map_err(|e| e.to_string())?;
    refusal(&v)?;
    doc::envelope(&v, "stress_failures")?;
    let mut listing = Listing {
        problem: doc::text(doc::member(&v, "problem")?)?.into(),
        dropped: small(doc::member(&v, "entries_dropped")?)?,
        ..Listing::default()
    };
    let entries = doc::array(doc::member(&v, "entries")?)?;
    if entries.len() > 10_000 {
        return Err("too many saved failure entries".into());
    }
    for entry in entries {
        let state = doc::text(doc::member(entry, "state")?)?;
        if !matches!(
            state,
            "valid" | "unexpected" | "missing" | "unreadable" | "malformed" | "too_new"
        ) {
            return Err("unknown saved failure state".into());
        }
        let valid = state == "valid";
        for key in [
            "id",
            "class",
            "role",
            "reason",
            "iteration",
            "seed",
            "shape",
            "created_at",
            "binaries",
        ] {
            if doc::member(entry, key)?.is_null() == valid {
                return Err(format!("invalid {state} entry: {key}"));
            }
        }
        let mut failure = Failure {
            name: doc::summary_head(doc::member(entry, "name")?),
            state: state.into(),
            detail: doc::nullable_text(doc::member(entry, "detail")?)?
                .unwrap_or("")
                .into(),
            ..Failure::default()
        };
        if valid {
            let id = doc::text(&entry["id"])?;
            validate_id(id)?;
            failure.id = Some(id.into());
            failure.class = doc::text(&entry["class"])?.into();
            if !super::CLASSES[1..6].contains(&failure.class.as_str()) {
                return Err("unknown failing class".into());
            }
            doc::text(&entry["role"])?;
            failure.verdict = doc::text(&entry["reason"])?.into();
            number(&entry["iteration"])?;
            failure.seed = Some(number(&entry["seed"])?);
            if !matches!(
                doc::text(&entry["shape"])?,
                "batch" | "interactive" | "run_twice"
            ) {
                return Err("unknown stress shape".into());
            }
            failure.created = doc::text(&entry["created_at"])?.into();
            failure.binaries = doc::text(&entry["binaries"])?.into();
            if !matches!(failure.binaries.as_str(), "all" | "partial" | "none") {
                return Err("unknown binaries state".into());
            }
        }
        listing.failures.push(failure);
    }
    Ok(listing)
}
fn validate_id(id: &str) -> doc::Result<()> {
    let base = id.strip_suffix("-s").unwrap_or(id);
    let parts: Vec<_> = base.split('-').collect();
    if parts.len() != 4
        || parts[0] != "f"
        || parts[1].len() != 32
        || !parts[1]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("invalid saved failure id".into());
    }
    for part in &parts[2..] {
        number(&Value::String((*part).into()))?;
    }
    Ok(())
}
fn bounded(path: &Path, cap: u64) -> doc::Result<Vec<u8>> {
    let mut file = crate::tests_store::open_regular(path).map_err(|e| e.to_string())?;
    if file.metadata().map_err(|e| e.to_string())?.len() > cap {
        return Err(format!("{} exceeds read cap", path.display()));
    }
    let mut bytes = Vec::new();
    file.by_ref()
        .take(cap)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if file.metadata().map_err(|e| e.to_string())?.len() > cap {
        return Err(format!("{} exceeds read cap", path.display()));
    }
    Ok(bytes)
}

fn directory(runner: &ProcessRunner, problem: &str, id: &str) -> doc::Result<(PathBuf, String)> {
    validate_id(id)?;
    let root = crate::workspace::find_root(&runner.cwd).map_err(|e| e.to_string())?;
    let selected =
        crate::selection::resolve(&root, &runner.cwd, Some(problem)).map_err(|e| e.to_string())?;
    Ok((
        selected.dir.join("stress").join("failures").join(id),
        selected.identity.to_string(),
    ))
}
fn manifest(directory: &Path, problem: &str, id: &str) -> doc::Result<DocumentMut> {
    let bytes = bounded(&directory.join("failure.toml"), CAP)?;
    let text = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
    let manifest = text
        .parse::<DocumentMut>()
        .map_err(|error| error.to_string().chars().take(512).collect::<String>())?;
    if manifest["schema"].as_integer() != Some(1)
        || manifest["id"].as_str() != Some(id)
        || manifest["problem"].as_str() != Some(problem)
    {
        return Err("saved manifest identity or schema changed; refresh failures".into());
    }
    Ok(manifest)
}
fn input(runner: &ProcessRunner, problem: &str, id: &str) -> doc::Result<Box<Input>> {
    let (directory, identity) = directory(runner, problem, id)?;
    saved_input(&directory, &identity, id)
}
fn saved_input(directory: &Path, problem: &str, id: &str) -> doc::Result<Box<Input>> {
    let manifest = manifest(directory, problem, id)?;
    let answer = manifest.get("answer").and_then(toml_edit::Item::as_str);
    if answer.is_some_and(|path| path != "out/brute") {
        return Err("invalid saved answer path".into());
    }
    Ok(Box::new(Input {
        input: Capture::read(directory, Some(Path::new("input"))),
        answer: Capture::read(directory, answer.map(Path::new)),
    }))
}
fn enrich(runner: &ProcessRunner, listing: &mut Listing, stop: &AtomicBool) {
    for failure in &mut listing.failures {
        if stop.load(Ordering::Acquire) {
            break;
        }
        let Some(id) = &failure.id else {
            continue;
        };
        let metadata = directory(runner, &listing.problem, id)
            .and_then(|(directory, identity)| manifest(&directory, &identity, id));
        match metadata {
            Ok(manifest) => {
                failure.size = manifest
                    .get("size")
                    .and_then(toml_edit::Item::as_str)
                    .and_then(|s| number(&Value::String(s.into())).ok());
                failure.bytes = manifest
                    .get("file")
                    .and_then(toml_edit::Item::as_array_of_tables)
                    .and_then(|files| {
                        files
                            .iter()
                            .find(|file| file["path"].as_str() == Some("input"))
                    })
                    .and_then(|file| file["bytes"].as_str())
                    .and_then(|s| number(&Value::String(s.into())).ok());
            }
            Err(error) => failure.detail = format!("Metadata unavailable: {error}"),
        }
    }
}
fn final_report(
    runner: &ProcessRunner,
    problem: &str,
    job: &str,
    stop: &AtomicBool,
) -> doc::Result<Box<Final>> {
    let (directory, report) = job_report(runner, problem, job)?;
    let mut summaries = Vec::new();
    let mut warning = String::new();
    if !report["stress"]["shrink"].is_null() {
        let shrink = &report["stress"]["shrink"];
        // Schema fixes this to shrink/. Never infer a location from run ids.
        if doc::text(&shrink["summaries"])? != "shrink/" {
            return Err("invalid shrink summaries path".into());
        }
        let attempts = small(&shrink["attempts"])?;
        if attempts > 1000 {
            return Err("shrink attempts exceed contract cap".into());
        }
        for attempt in 0..attempts {
            if stop.load(Ordering::Acquire) {
                return Err("loading cancelled".into());
            }
            let path = directory.join("shrink").join(format!("{attempt}.json"));
            match bounded(&path, 16 * 1024).and_then(|bytes| {
                crate::report::wire::read::read_json(&bytes).map_err(|e| e.to_string())
            }) {
                Ok(summary) => summaries.push(summary),
                Err(error) => {
                    warning = format!("Shrink steps incomplete: {error}");
                    break;
                }
            }
        }
    }
    Ok(Box::new(Final {
        report,
        summaries,
        warning,
    }))
}
fn job_report(runner: &ProcessRunner, problem: &str, job: &str) -> doc::Result<(PathBuf, Value)> {
    crate::storage::job::JobId::parse(job).map_err(|e| e.to_string())?;
    let root = crate::workspace::find_root(&runner.cwd).map_err(|e| e.to_string())?;
    let selected =
        crate::selection::resolve(&root, &runner.cwd, Some(problem)).map_err(|e| e.to_string())?;
    let identity = selected.identity.to_string();
    let directory = root.join(".cpforge").join("runs").join(job);
    let report = crate::report::wire::read::read_job_report(&directory.join("report.json"))?;
    if report["problem"]["identity"] != identity
        || report["command"] != "stress"
        || report["job"]["id"] != job
    {
        return Err("recovered report belongs to another job or problem".into());
    }
    Ok((directory, report))
}
fn join_relative(root: &Path, relative: &str) -> doc::Result<PathBuf> {
    let mut path = root.to_owned();
    if relative.is_empty() {
        return Err("empty retained path".into());
    }
    for component in Path::new(relative).components() {
        if !matches!(component, Component::Normal(_)) {
            return Err("invalid retained path".into());
        }
        path.push(component);
    }
    Ok(path)
}
fn shrink_input(
    runner: &ProcessRunner,
    problem: &str,
    job: &str,
    id: &str,
) -> doc::Result<Box<Input>> {
    let (directory, report) = job_report(runner, problem, job)?;
    let shrink = &report["stress"]["shrink"];
    if shrink["original"] != id {
        return Err("shrink belongs to another failure".into());
    }
    let Some(attempt) = shrink["best_attempt"].as_u64() else {
        return input(runner, problem, id);
    };
    if attempt >= 1000 {
        return Err("invalid best shrink attempt".into());
    }
    if shrink["publication"]["kind"] == "not_promoted" {
        let staged = join_relative(&directory, doc::text(&shrink["publication"]["path"])?)?;
        return saved_input(
            &staged,
            doc::text(&report["problem"]["identity"])?,
            &format!("{id}-s"),
        );
    }
    // A failed child copy leaves the best attempt in the contract's run layout.
    // The summary establishes which brute role, if any, produced an answer.
    if shrink["summaries"] != "shrink/" {
        return Err("invalid shrink summaries path".into());
    }
    let summary = bounded(
        &directory.join("shrink").join(format!("{attempt}.json")),
        16 * 1024,
    )?;
    let summary = crate::report::wire::read::read_json(&summary).map_err(|e| e.to_string())?;
    if small(&summary["schema"])? != 1
        || u64::from(small(&summary["attempt"])?) != attempt
        || summary["predicate"] != true
        || summary["class"] != "candidate_failure"
    {
        return Err("invalid best shrink summary".into());
    }
    let input_path = PathBuf::from("shrink")
        .join(format!("{attempt}.generator"))
        .join("out")
        .join("stdout");
    let brute = if report["stress"]["shape"] == "interactive" {
        None
    } else {
        doc::array(&summary["runs"])?.iter().find_map(|run| {
            let role = run["role"].as_str()?;
            (matches!(role, "brute" | "brute_run2") && run["class"] == "exited_zero")
                .then_some(role)
        })
    };
    let answer_path = brute.map(|role| {
        PathBuf::from("shrink")
            .join(format!("{attempt}.{role}"))
            .join("out")
            .join("stdout")
    });
    Ok(Box::new(Input {
        input: Capture::read(&directory, Some(&input_path)),
        answer: Capture::read(&directory, answer_path.as_deref()),
    }))
}

pub fn execute(runner: &ProcessRunner, work: Work, stop: &AtomicBool) -> Loaded {
    match work {
        Work::List {
            problem,
            generation,
        } => {
            let request = Request {
                problem: Some(problem.clone()),
                args: ["stress", "ls", "--json"]
                    .map(std::ffi::OsString::from)
                    .into(),
            };
            let result = document_until(runner, request, stop)
                .and_then(|bytes| listing(&bytes))
                .map(|mut listing| {
                    enrich(runner, &mut listing, stop);
                    listing
                });
            Loaded::List {
                problem,
                generation,
                result,
            }
        }
        Work::Debug { problem, id } => {
            let result = crate::debugger::failure_input(&runner.cwd, &problem, &id)
                .map(|path| Request {
                    problem: Some(problem.clone()),
                    args: vec!["debug".into(), "--input".into(), path.into_os_string()],
                })
                .map_err(|e| e.to_string());
            Loaded::Debug { problem, result }
        }
        Work::Input { problem, id } => {
            let result = input(runner, &problem, &id);
            Loaded::Input {
                problem,
                id,
                result,
            }
        }
        Work::ShrinkInput { problem, job, id } => {
            let result = shrink_input(runner, &problem, &job, &id);
            Loaded::Input {
                problem,
                id,
                result,
            }
        }
        Work::Final { problem, job } => {
            let result = final_report(runner, &problem, &job, stop);
            Loaded::Final {
                problem,
                job,
                result,
            }
        }
        Work::Promote { problem, id } => {
            // `test add` has no machine document; on success it prints only the
            // new test id on stdout. Validate it as an identifier, never guess.
            let result = capture_until(runner, super::promote(problem.clone(), id.clone()), stop)
                .and_then(promoted);
            Loaded::Promoted {
                problem,
                id,
                result,
            }
        }
    }
}
