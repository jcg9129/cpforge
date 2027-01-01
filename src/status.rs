//! `cpf status`: lock-free, read-only inspection of the working files and the
//! last completed run (workspace design §3.2, §3.3). Nothing is created,
//! recovered or written; the comparison recomputes all fingerprints over the
//! current files with the publication encoders and never consults history.
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use toml_edit::Item;

use crate::config::{self, TargetPlan};
use crate::error::Error;
use crate::exit::ExitCode;
use crate::report::wire::{self, ProblemStatus};
use crate::storage::facts::{
    self,
    fingerprint::{source_fingerprint, tests_fingerprint},
};
use crate::storage::inputs::FrozenFile;
use crate::storage::{self, Record};
use crate::tests_store::{Answer, FrozenAnswer, FrozenTest, TestSettings, TestStore};
use crate::{selection, transport};

pub(crate) fn run(
    reference: Option<&str>,
    all: bool,
    json: bool,
    problem: Option<&str>,
    config_path: Option<PathBuf>,
    filters: &crate::cli::Filters,
) -> Result<ExitCode, Error> {
    if !json {
        return inspect(reference, all, false, problem, config_path, filters);
    }
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        inspect(reference, all, true, problem, config_path, filters)
    })) {
        Ok(result) => result,
        Err(payload) => {
            let _ = transport::Delivery::stdout().escaped_panic("status");
            std::panic::resume_unwind(payload)
        }
    }
}

fn inspect(
    reference: Option<&str>,
    all: bool,
    json: bool,
    problem: Option<&str>,
    config_path: Option<PathBuf>,
    filters: &crate::cli::Filters,
) -> Result<ExitCode, Error> {
    let mut delivery = transport::Delivery::stdout();
    if json {
        delivery.preflight()?;
    }
    if let Ok(root) = crate::workspace_commands::root() {
        for finding in crate::archive::maintenance::transactions(&root, false).lines() {
            crate::stderrln!("cpf: {finding}");
        }
    }
    let statuses = match statuses(reference, all, problem, config_path, filters) {
        Ok(statuses) => statuses,
        Err(error) if json => {
            let class = error.class();
            let exit = error.exit_code();
            let bytes = wire::encode_error(&wire::ErrorDocument {
                platform: transport::platform(),
                command: "status".into(),
                class,
                exit: i64::from(exit as u8),
                error: wire::DocumentError {
                    kind: class.token(),
                    message: error.to_string(),
                    path: None,
                },
                diagnostics: Vec::new(),
                diagnostics_dropped: 0,
            })
            .map_err(|e| Error::Internal(e.to_string()))?;
            crate::stderrln!("cpf: error: {error}");
            delivery.document(&bytes)?;
            return Ok(exit);
        }
        Err(error) => return Err(error),
    };
    if json {
        let bytes = wire::encode_status(transport::platform(), &statuses, filters.query.as_deref())
            .map_err(|e| Error::Internal(e.to_string()))?;
        delivery.document(&bytes)?;
    } else {
        let mut output = String::new();
        for status in &statuses {
            human(status, &mut output);
        }
        if statuses.is_empty() {
            output.push_str("no problems\n");
        }
        let mut stdout = io::stdout().lock();
        stdout
            .write_all(output.as_bytes())
            .and_then(|()| stdout.flush())
            .map_err(|e| Error::Workspace(format!("cannot write output: {e}")))?;
    }
    Ok(ExitCode::Success)
}

fn statuses(
    reference: Option<&str>,
    all: bool,
    problem: Option<&str>,
    config_path: Option<PathBuf>,
    filters: &crate::cli::Filters,
) -> Result<Vec<ProblemStatus>, Error> {
    let mut prepared = filters.clone();
    prepared.prepare()?;
    let filters = &prepared;
    let zone = crate::organisation_dates::zone(filters);
    let cwd = std::env::current_dir().map_err(|e| Error::Workspace(e.to_string()))?;
    let root = crate::workspace_commands::root()?;
    let all = all || (!filters.is_empty() && reference.is_none() && problem.is_none());
    if filters.is_empty() {
        return selection::select_many(&root, &cwd, reference, all, problem)?
            .iter()
            .map(|problem| problem_status(&root, &cwd, problem, config_path.clone(), None))
            .collect();
    }
    // Membership filters (the flag or query field) are the only reason to read contests;
    // a contest that cannot be used is then reported, never skipped silently.
    let contests = if filters.contest.is_empty()
        && !filters
            .parsed_query
            .as_ref()
            .is_some_and(|q| q.uses_field("contest"))
    {
        Vec::new()
    } else {
        let (contests, invalid) = crate::organisation_read::contests(&root)?;
        crate::organisation_read::validate_contests(filters, &contests, &invalid)?;
        for source in invalid {
            crate::stderrln!("cpf: {}: {}", source.path.display(), source.message);
        }
        contests
    };
    // The candidates are exactly the unfiltered selection, `--all` included,
    // so an invalid entry fails the command as it does without a filter.
    let candidates = selection::select_many(&root, &cwd, reference, all, problem)?
        .into_iter()
        .map(|selected| {
            let record = storage::read_user_record(selected.dir.join("problem.toml"), 1, |doc| {
                Ok::<_, String>(doc.clone())
            });
            let document = selection::record_result(record).map_err(Error::Workspace)?;
            Ok(crate::organisation_read::Problem { selected, document })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let mut matched = candidates
        .iter()
        .filter(|candidate| {
            let matched = crate::organisation_read::matches(filters, candidate, &contests, &zone);
            if !matched {
                for finding in crate::organisation::findings(candidate.fields()) {
                    crate::stderrln!(
                        "cpf: {}: invalid {}: {}",
                        candidate.selected.dir.join("problem.toml").display(),
                        finding.field,
                        finding.reason
                    );
                }
            }
            matched
        })
        .collect::<Vec<_>>();
    if filters.ranked() {
        matched.sort_by_cached_key(|candidate| {
            std::cmp::Reverse(
                crate::query::problem_score(filters, candidate, &contests, &zone).unwrap_or(0),
            )
        });
    }
    matched
        .into_iter()
        .map(|candidate| {
            let mut status = problem_status(
                &root,
                &cwd,
                &candidate.selected,
                config_path.clone(),
                Some(&candidate.document),
            )?;
            status.score = filters.ranked().then(|| {
                crate::query::problem_score(filters, candidate, &contests, &zone).unwrap_or(0)
            });
            Ok(status)
        })
        .collect()
}

/// Explicit user status (tags, `status`) first and apart from the derived
/// run-fact comparison.
fn human(status: &ProblemStatus, output: &mut String) {
    let _ = writeln!(output, "{}", status.problem);
    if !status.tags.is_empty() {
        let _ = writeln!(output, "  tags: {}", status.tags.join(", "));
    }
    // The stored value as written; an absent status is effectively `new`,
    // an invalid non-string one has no workflow line, only its finding.
    let invalid = status
        .findings
        .iter()
        .any(|finding| finding.field == "status");
    match &status.user_status {
        Some(user_status) => {
            let _ = writeln!(output, "  workflow: {user_status}");
        }
        None if !invalid => {
            let _ = writeln!(output, "  workflow: new");
        }
        None => {}
    }
    for finding in &status.findings {
        let _ = writeln!(output, "  invalid {}: {}", finding.field, finding.reason);
    }
    for path in &status.missing {
        let _ = writeln!(output, "  missing: {}", path.display());
    }
    for path in &status.untracked {
        let _ = writeln!(output, "  untracked: {}", path.display());
    }
    let comparison = match (status.comparison, status.judge) {
        ("unchanged", "changed") => "judge changed".into(),
        ("unchanged", "unknown") => "unknown".into(),
        (comparison, "changed") => format!("{}, judge changed", comparison.replace('_', " ")),
        (comparison, _) => comparison.replace('_', " "),
    };
    let _ = write!(output, "  solution: {comparison}");
    match &status.fact {
        Some(fact) => {
            if let crate::jobs::CaptureCheck::Unchecked { .. } = fact.capture_check {
                output.push_str(" (capture unchecked: shell stage)");
            }
            let _ = writeln!(
                output,
                "; last completed run: {} at {}",
                crate::human::human(fact.verdict.wire_token()),
                crate::human::date(&fact.finished_at)
            );
        }
        None => {
            let reason = if status.fact_state == "missing" {
                "never tested".to_owned()
            } else {
                format!("last run {}", status.fact_state.replace('_', " "))
            };
            let _ = writeln!(output, " ({reason})");
        }
    }
    let submit = &status.submit;
    let detail = if submit.state == "stale" {
        status
            .diagnostics
            .iter()
            .find_map(|m| m.strip_prefix("submission: "))
            .map_or_else(String::new, |reason| format!(" ({reason})"))
    } else {
        String::new()
    };
    if let (Some(id), Some(mode), Some(tested)) = (&submit.id, &submit.mode, submit.tested) {
        let _ = writeln!(
            output,
            "  submission: {id} ({}, {}), {}{detail}",
            crate::human::human(mode),
            if tested { "tested" } else { "untested" },
            if submit.state == "current" {
                "up to date"
            } else {
                submit.state
            }
        );
    } else {
        let _ = writeln!(output, "  submission: {}", submit.state);
    }
    if let Some(fetch) = &status.fetch {
        if fetch.state == storage::fetch::FetchStateToken::NotFetched {
            let _ = writeln!(output, "  fetch: not fetched yet (placeholder)");
        }
        if let Some(attempt) = &fetch.status {
            let _ = writeln!(
                output,
                "  fetch: {} at {}{}{}",
                crate::human::human(&attempt.outcome),
                crate::human::date(&attempt.attempted_at),
                attempt
                    .txn
                    .as_ref()
                    .map_or_else(String::new, |txn| format!("; txn {txn}")),
                if attempt.recovered { "; recovered" } else { "" }
            );
        } else {
            let _ = writeln!(output, "  fetch: {}", crate::human::human(fetch.record));
        }
    }
    for message in &status.diagnostics {
        let _ = writeln!(
            output,
            "  note: {}",
            crate::human::diagnostic_paths(message)
                .replace(
                    "target not fingerprintable:",
                    "could not check for changes:"
                )
                .replace(
                    "current judge not fingerprintable:",
                    "could not check the judge for changes:"
                )
                .replace(
                    "current inputs not fingerprintable:",
                    "could not check for changes:"
                )
                .replace("fetch_incomplete:", "download is unfinished:")
                .replace("history_blocked:", "could not read download history:")
                .replace(
                    "fetch_inconsistent",
                    "download records disagree; run cpf fsck"
                )
                .replace(
                    "invalid [files] created entry:",
                    "could not check a file listed in [files].created:"
                )
        );
    }
}

fn problem_status(
    root: &Path,
    cwd: &Path,
    problem: &selection::Problem,
    config_path: Option<PathBuf>,
    snapshot: Option<&toml_edit::DocumentMut>,
) -> Result<ProblemStatus, Error> {
    let document;
    let document = if let Some(snapshot) = snapshot {
        snapshot
    } else {
        let metadata = storage::read_user_record(problem.dir.join("problem.toml"), 1, |document| {
            Ok::<_, String>(document.clone())
        });
        document = selection::record_result(metadata).map_err(Error::Workspace)?;
        &document
    };
    let fields = document.get("problem");
    let tags = fields
        .and_then(|p| p.get("tags"))
        .and_then(Item::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    let user_status = fields
        .and_then(|p| p.get("status"))
        .and_then(Item::as_str)
        .map(str::to_owned);
    let mut result = ProblemStatus {
        score: None,
        problem: problem.identity.to_string(),
        tags,
        user_status,
        findings: crate::organisation::findings(fields),
        missing: Vec::new(),
        untracked: Vec::new(),
        diagnostics: Vec::new(),
        fact_state: "missing",
        comparison: "unknown",
        judge: "unknown",
        fact: None,
        submit: crate::submit::inspect::Status::none(),
        fetch: storage::fetch::inspect_status(root, &problem.identity),
    };
    if let Some(incomplete) = result
        .fetch
        .as_ref()
        .and_then(|fetch| fetch.incomplete.as_ref())
    {
        result.diagnostics.push(incomplete.message());
    }
    let request = crate::workspace_files::request(root, cwd, &problem.dir, config_path);
    let loaded = config::load_config(&request);
    let target = match loaded.target() {
        Ok(target) => Some(target),
        Err(error) => {
            result
                .diagnostics
                .push(format!("target not fingerprintable: {error}"));
            None
        }
    };
    result.submit = crate::submit::inspect::status(
        root,
        &problem.dir,
        &result.problem,
        target.as_ref(),
        &mut result.diagnostics,
    );
    let patterns = loaded.workspace_ignore().unwrap_or_else(|_| {
        result
            .diagnostics
            .push("ignore patterns unavailable: configuration has errors".into());
        Vec::new()
    });
    let mut registered = crate::workspace_files::declarations(document, target.as_ref())
        .map_err(Error::Workspace)?;
    let store = TestStore::new(problem.dir.clone());
    let catalog = store.catalog();
    if let Ok(catalog) = &catalog {
        for test in &catalog.entries {
            registered.insert(relative(&test.input)?);
            if let Answer::Named(path) = &test.answer {
                registered.insert(relative(path)?);
            }
        }
    } else if let Err(error) = &catalog {
        result.diagnostics.push(error.clone());
    }
    let mut owned = crate::workspace_files::provenance(
        &problem.dir,
        document,
        &registered,
        &mut result.diagnostics,
    );
    owned.extend(storage::fetch::downloads(
        root,
        &problem.identity,
        catalog.as_ref().ok(),
        &registered,
        &mut result.diagnostics,
    ));
    for path in &registered {
        // Metadata files are structural records, not missing user-file entries.
        if matches!(
            path.to_str(),
            Some("problem.toml" | "tests.toml" | "notes.md")
        ) {
            continue;
        }
        let full = problem.dir.join(path);
        match fs::metadata(&full) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => result.diagnostics.push(format!(
                "registered path is not a regular file: {}",
                path.display()
            )),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                result.missing.push(path.clone())
            }
            Err(error) => result
                .diagnostics
                .push(format!("{}: {error}", path.display())),
        }
    }
    inventory(
        &problem.dir,
        Path::new(""),
        &owned,
        &patterns
            .iter()
            .map(|p| p.value.as_str())
            .collect::<Vec<_>>(),
        &mut result,
    )?;
    result.untracked.sort();
    let fact_path = facts::fact_path(
        problem.identity.name(),
        &crate::names::Identifier::new(facts::SOLUTION_TARGET).expect("target id"),
    );
    let record = match storage::checked_path(root, &fact_path, false) {
        Ok(path) => facts::read_fact(path),
        Err(error) => Record::Unreadable(io::Error::other(error.to_string())),
    };
    result.fact_state = match record {
        Record::Missing => "missing",
        Record::Unreadable(error) => {
            result.diagnostics.push(format!("fact unreadable: {error}"));
            "unreadable"
        }
        Record::Malformed(error) => {
            result.diagnostics.push(format!("fact malformed: {error}"));
            "malformed"
        }
        Record::TooNew { schema, .. } => {
            result
                .diagnostics
                .push(format!("fact too new: schema {schema}"));
            "too_new"
        }
        Record::Valid(fact) => {
            result.fact = Some(fact);
            "valid"
        }
    };
    let current_judge = loaded
        .judging()
        .map_err(|e| e.to_string())
        .and_then(|check| {
            let Some(check) = check else { return Ok(None) };
            let compare = &target.as_ref().ok_or("target unavailable")?.compare.value;
            let selected = fingerprint_check(
                check,
                result.fact.as_ref(),
                root,
                &problem.identity.to_string(),
            )?;
            facts::fingerprint::current_judge_fingerprint(Some(&selected), &problem.dir, compare)
                .map_err(|e| e.to_string())
        });
    result.judge = judge_comparison(result.fact.as_ref(), current_judge.as_ref().ok().copied());
    if let Err(error) = current_judge {
        result
            .diagnostics
            .push(format!("current judge not fingerprintable: {error}"));
    }
    if let (Some(fact), Some(target)) = (&result.fact, target.as_ref()) {
        let current = current_fingerprints(&problem.dir, target, &store);
        match current {
            Ok((source, tests)) => {
                result.comparison = match (source != fact.source, tests != fact.tests) {
                    (false, false) => "unchanged",
                    (true, false) => "source_changed",
                    (false, true) => "tests_changed",
                    (true, true) => "source_and_tests_changed",
                }
            }
            Err(error) => result
                .diagnostics
                .push(format!("current inputs not fingerprintable: {error}")),
        }
    }
    Ok(result)
}

/// An outer None is unavailable evidence; an inner None is a role-free problem.
fn judge_comparison(
    fact: Option<&facts::FactRecord>,
    current: Option<Option<[u8; 32]>>,
) -> &'static str {
    match (fact, current) {
        (Some(fact), Some(current)) => match (fact.judge, current) {
            (None, None) => "none",
            (old, new) if old == new => "unchanged",
            _ => "changed",
        },
        _ => "unknown",
    }
}

pub(crate) fn relative(text: &str) -> Result<PathBuf, Error> {
    if text.is_empty()
        || text.contains(['\\', '\0'])
        || text.split('/').any(|p| {
            matches!(p, "" | "." | "..")
                || Path::new(p).components().count() != 1
                || !matches!(
                    Path::new(p).components().next(),
                    Some(std::path::Component::Normal(_))
                )
        })
    {
        return Err(Error::Workspace(format!(
            "invalid registered path {text:?}"
        )));
    }
    Ok(text.split('/').collect())
}

fn inventory(
    dir: &Path,
    relative: &Path,
    owned: &BTreeSet<PathBuf>,
    patterns: &[&str],
    result: &mut ProblemStatus,
) -> Result<(), Error> {
    let entries = fs::read_dir(dir.join(relative)).map_err(|e| Error::Workspace(e.to_string()))?;
    for entry in entries {
        let entry = entry.map_err(|e| Error::Workspace(e.to_string()))?;
        let path = relative.join(entry.file_name());
        if path == Path::new("stress/failures")
            || path == Path::new("notes.md")
            || (relative.as_os_str().is_empty() && crate::submit::link::managed(&entry.path()))
        {
            continue;
        }
        let metadata =
            fs::symlink_metadata(entry.path()).map_err(|e| Error::Workspace(e.to_string()))?;
        if storage::is_link(&metadata) || !metadata.is_dir() {
            if !owned.contains(&path)
                && !patterns
                    .iter()
                    .any(|pattern| ignore_matches(pattern, &path))
            {
                result.untracked.push(path);
            }
        } else {
            inventory(dir, &path, owned, patterns, result)?;
        }
    }
    Ok(())
}

/// The last fact's selection determines which role bytes status fingerprints.
pub(crate) fn fingerprint_check(
    check: &crate::config::CheckConfig,
    fact: Option<&facts::FactRecord>,
    root: &Path,
    identity: &str,
) -> Result<crate::config::CheckConfig, String> {
    fingerprint_check_with_reader(
        check,
        fact,
        root,
        identity,
        crate::report::wire::read::read_job_report,
    )
}

pub(crate) fn fingerprint_check_with_reader(
    check: &crate::config::CheckConfig,
    fact: Option<&facts::FactRecord>,
    root: &Path,
    identity: &str,
    read_report: impl FnOnce(&Path) -> Result<serde_json::Value, String>,
) -> Result<crate::config::CheckConfig, String> {
    let selection_dependent = check.judge_selection_dependent();
    let ids = if selection_dependent {
        let fact = fact.ok_or("no fact selection")?;
        let report = read_report(
            &root
                .join(".cpforge")
                .join("runs")
                .join(fact.job.as_str())
                .join("report.json"),
        )?;
        if report["job"]["id"] != fact.job.as_str()
            || report["problem"]["identity"] != identity
            || !matches!(report["command"].as_str(), Some("test" | "submit_prep"))
        {
            return Err("report does not identify the fact's test job".into());
        }
        report["tests"]
            .as_array()
            .ok_or("invalid report selection")?
            .iter()
            .map(|test| {
                let id = test["id"].as_str().ok_or("invalid report test id")?;
                if !check.catalog_order.iter().any(|current| current == id) {
                    return Err("report test no longer in catalog");
                }
                crate::names::Identifier::new(id).map_err(|_| "invalid report test id")
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(str::to_owned)?
    } else {
        Vec::new()
    };
    let selected = if selection_dependent {
        check.selected(&ids)
    } else if let Some(fact) = fact {
        if fact.tests == tests_fingerprint(&[]).map_err(|e| e.to_string())? {
            check.selected(&[])
        } else {
            check.clone()
        }
    } else {
        check.clone()
    };
    Ok(selected)
}

/// Shared enabled catalog selection for status fingerprints and watch inputs.
pub(crate) fn fingerprint_tests(
    catalog: &crate::tests_store::Catalog,
) -> impl Iterator<Item = &crate::tests_store::TestEntry> {
    catalog.entries.iter().filter(|entry| entry.enabled)
}

pub(crate) fn current_fingerprints(
    dir: &Path,
    target: &TargetPlan,
    store: &TestStore,
) -> Result<([u8; 32], [u8; 32]), String> {
    let files = storage::inputs::current_source_files(target, dir).map_err(|e| e.to_string())?;
    let source = if let Some(pattern) = &target.output_only {
        let catalog = store.catalog()?;
        let mapping = storage::outputs::mapping(target, &catalog).map_err(|e| e.to_string())?;
        storage::outputs::preflight(dir, &mapping, &catalog, target.run.stdout.bytes.value)
            .map_err(|e| e.to_string())?;
        let outputs =
            storage::outputs::capture(dir, &mapping, target.run.stdout.bytes.value, None, None);
        if outputs
            .iter()
            .any(|o| matches!(o.state, crate::report::SubmittedOutput::TooLarge { .. }))
        {
            return Err("submitted output exceeds capture limit".into());
        }
        storage::outputs::fingerprint(pattern, target.run.stdout.bytes.value, &outputs)
            .ok_or("output capture I/O failure")?
    } else {
        source_fingerprint(&files, target).map_err(|e| e.to_string())?
    };
    let mut tests = Vec::new();
    let catalog = store.catalog()?;
    for entry in fingerprint_tests(&catalog) {
        let input = dir.join(relative(&entry.input).map_err(|e| e.to_string())?);
        let open = |path: &Path| crate::tests_store::open_regular(path).map_err(|e| e.to_string());
        let len = open(&input)?.metadata().map_err(|e| e.to_string())?.len();
        let answer = match &entry.answer {
            Answer::Absent => FrozenAnswer::Absent,
            Answer::Named(path) => {
                let path = dir.join(relative(path).map_err(|e| e.to_string())?);
                let len = open(&path)?.metadata().map_err(|e| e.to_string())?.len();
                FrozenAnswer::Present {
                    path,
                    len,
                    sha256: [0; 32],
                }
            }
        };
        tests.push(FrozenTest {
            id: entry.id.clone(),
            origin: entry.origin,
            input: FrozenFile {
                path: input,
                len,
                sha256: [0; 32],
            },
            answer,
            settings: TestSettings::default(),
        });
    }
    let tests = tests_fingerprint(&tests).map_err(|e| e.to_string())?;
    Ok((source, tests))
}

fn units(value: &std::ffi::OsStr) -> Vec<u32> {
    let fold = |unit: u32| {
        if cfg!(any(windows, target_os = "macos"))
            && (u32::from(b'A')..=u32::from(b'Z')).contains(&unit)
        {
            unit + 32
        } else {
            unit
        }
    };
    if let Some(text) = value.to_str() {
        return text.chars().map(|c| fold(u32::from(c))).collect();
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        value
            .as_bytes()
            .iter()
            .map(|b| {
                if b.is_ascii() {
                    fold(u32::from(*b))
                } else {
                    0x11_0000 + u32::from(*b)
                }
            })
            .collect()
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        std::char::decode_utf16(value.encode_wide())
            .map(|c| fold(c.map_or_else(|e| u32::from(e.unpaired_surrogate()), u32::from)))
            .collect()
    }
}

fn component_matches(pattern: &str, name: &std::ffi::OsStr) -> bool {
    let name = units(name);
    let mut matched = vec![false; name.len() + 1];
    matched[0] = true;
    for ch in pattern.chars() {
        let mut next = vec![false; name.len() + 1];
        if ch == '*' {
            next[0] = matched[0];
            for i in 1..=name.len() {
                next[i] = matched[i] || next[i - 1];
            }
        } else {
            let literal = units(std::ffi::OsStr::new(&ch.to_string()))[0];
            for i in 1..=name.len() {
                next[i] = matched[i - 1] && (ch == '?' || literal == name[i - 1]);
            }
        }
        matched = next;
    }
    matched[name.len()]
}

fn ignore_matches(pattern: &str, path: &Path) -> bool {
    let parts: Vec<_> = path.iter().collect();
    if !pattern.contains('/') {
        return parts
            .last()
            .is_some_and(|name| component_matches(pattern, name));
    }
    let mut matched = vec![false; parts.len() + 1];
    matched[0] = true;
    for pattern in pattern.split('/') {
        let mut next = vec![false; parts.len() + 1];
        if pattern == "**" {
            next[0] = matched[0];
            for i in 1..=parts.len() {
                next[i] = matched[i] || next[i - 1];
            }
        } else {
            for i in 1..=parts.len() {
                next[i] = matched[i - 1] && component_matches(pattern, parts[i - 1]);
            }
        }
        matched = next;
    }
    matched[parts.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    fn status_fact(judge: Option<[u8; 32]>) -> facts::FactRecord {
        facts::FactRecord {
            epoch: storage::job::Epoch::parse("0123456789abcdef0123456789abcdef").unwrap(),
            n: 0,
            job: storage::job::JobId::parse("20260101000000000-0123456789abcdef").unwrap(),
            finished_at: "2026-01-01T00:00:00.000Z".into(),
            verdict: crate::report::JobVerdict::Scored,
            source: [0; 32],
            tests: [0; 32],
            judge,
            capture_check: crate::jobs::CaptureCheck::Checked,
        }
    }

    #[test]
    fn judge_comparison_table_including_unavailable_and_role_transitions() {
        for old in [None, Some([1; 32]), Some([2; 32])] {
            let fact = status_fact(old);
            for current in [None, Some([1; 32]), Some([2; 32])] {
                let expected = if old.is_none() && current.is_none() {
                    "none"
                } else if old == current {
                    "unchanged"
                } else {
                    "changed"
                };
                assert_eq!(judge_comparison(Some(&fact), Some(current)), expected);
                assert_eq!(judge_comparison(None, Some(current)), "unknown");
            }
            assert_eq!(judge_comparison(Some(&fact), None), "unknown");
        }
        // A malformed judge field cannot supply evidence, even if other fields parse.
        let encoded = status_fact(None).encode();
        let malformed = [b"judge = 42\n".as_slice(), encoded.as_slice()].concat();
        let record = facts::classify_fact(&malformed);
        assert!(matches!(record, Record::Malformed(_)));
        let fact = match &record {
            Record::Valid(fact) => Some(fact),
            _ => None,
        };
        assert_eq!(judge_comparison(fact, Some(None)), "unknown");
    }

    #[test]
    fn human_unchanged_requires_both_comparisons() {
        for comparison in [
            "unchanged",
            "source_changed",
            "tests_changed",
            "source_and_tests_changed",
            "unknown",
        ] {
            for judge in ["none", "unchanged", "changed", "unknown"] {
                let status = ProblemStatus {
                    score: None,
                    problem: "local:A".into(),
                    tags: vec![],
                    user_status: None,
                    findings: Vec::new(),
                    missing: vec![],
                    untracked: vec![],
                    diagnostics: vec![],
                    fact_state: "valid",
                    comparison,
                    judge,
                    fact: Some(status_fact(None)),
                    submit: crate::submit::inspect::Status::none(),
                    fetch: None,
                };
                let mut text = String::new();
                human(&status, &mut text);
                assert_eq!(
                    text.contains("solution: unchanged"),
                    comparison == "unchanged" && matches!(judge, "none" | "unchanged"),
                    "{text}"
                );
                assert_eq!(text.contains("judge changed"), judge == "changed", "{text}");
            }
        }
    }

    #[test]
    fn ignore_patterns_match_components_and_unicode_units() {
        for (pattern, parts, expected) in [
            ("*.o", vec!["a.o"], true),
            ("*.o", vec!["x", "y", "a.o"], true),
            ("x/*.o", vec!["x", "a.o"], true),
            ("x/*.o", vec!["x", "y", "a.o"], false),
            ("x/*.o", vec!["y", "x", "a.o"], false),
            ("**", vec!["a.o"], true),
            ("**", vec!["x", "a.txt"], true),
            ("**", vec!["x", "y", "extensionless"], true),
            ("x/**/a.o", vec!["x", "a.o"], true),
            ("x/**/a.o", vec!["x", "p", "q", "a.o"], true),
            ("*.swp", vec!["nested", "a.swp"], true),
            ("scratch/**", vec!["scratch", "a", "b"], true),
            ("a/**/b", vec!["a", "b"], true),
            ("a/**/b", vec!["a", "x", "b"], true),
            ("a/*/b", vec!["a", "b"], false),
            ("?.txt", vec!["é.txt"], true),
            ("??.txt", vec!["é.txt"], false),
            ("?.txt", vec!["e\u{301}.txt"], false),
            ("??.txt", vec!["e\u{301}.txt"], true),
            ("é.txt", vec!["e\u{301}.txt"], false),
            ("e\u{301}.txt", vec!["é.txt"], false),
            ("a/b", vec!["x", "a", "b"], false),
            ("A", vec!["a"], cfg!(any(windows, target_os = "macos"))),
        ] {
            let path: PathBuf = parts.into_iter().collect();
            assert_eq!(
                ignore_matches(pattern, &path),
                expected,
                "{pattern}: {path:?}"
            );
        }
    }

    #[test]
    fn ignore_case_rules_follow_the_host() {
        let insensitive = cfg!(any(windows, target_os = "macos"));
        for (pattern, name, expected) in [
            ("*.SWP", "a.swp", insensitive),
            ("a.swp", "A.SWP", insensitive),
            ("a.swp", "a.swp", true),
            // Only ASCII letters fold; no Unicode case folding or normalisation.
            ("é", "É", false),
            ("e\u{301}", "\u{e9}", false),
        ] {
            assert_eq!(
                ignore_matches(pattern, Path::new(name)),
                expected,
                "{pattern}: {name}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn ignore_matches_non_utf8_unix_components_per_byte() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let name = OsStr::from_bytes(b"a\xff.swp");
        let path = Path::new("dir").join(name);
        for (pattern, expected) in [
            ("*.swp", true),
            ("a?.swp", true),
            ("a??.swp", false),
            ("a\u{ff}.swp", false),
            ("a", false),
            ("dir/*", true),
        ] {
            assert_eq!(ignore_matches(pattern, &path), expected, "{pattern}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn ignore_matches_windows_lone_surrogates_as_one_code_point() {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;
        let mut units: Vec<u16> = "a".encode_utf16().collect();
        units.push(0xD800);
        units.extend(".swp".encode_utf16());
        let path = Path::new("dir").join(OsString::from_wide(&units));
        for (pattern, expected) in [
            ("*.swp", true),
            ("a?.swp", true),
            ("a??.swp", false),
            ("A?.SWP", true),
            ("a", false),
            ("dir/*", true),
        ] {
            assert_eq!(ignore_matches(pattern, &path), expected, "{pattern}");
        }
    }
}
