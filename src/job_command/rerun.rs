//! Seeded selection is completed before workspace admission.
use super::*;
use crate::jobs::engine::SeededTest;
use crate::report::{SeedMode, SessionSeed, SessionVerdict, TestRerun};
use sha2::{Digest, Sha256};

pub(super) fn select(
    command: &TestRunCommand,
    selected: &Selected,
    config: &LoadedConfig,
    job: &str,
) -> Result<Vec<Identifier>, Error> {
    let check = config.judging().map_err(|e| Error::Config(e.to_string()))?;
    let settings = check
        .and_then(|c| c.interactive.as_ref())
        .ok_or_else(|| Error::Config("--rerun requires an interactive problem".into()))?;
    let path = selected
        .root
        .join(".cpforge")
        .join("runs")
        .join(job)
        .join("report.json");
    let report = wire::read::read_job_report(&path).map_err(Error::Workspace)?;
    let invalid = || Error::Workspace("not an eligible cpf test report of this problem".into());
    let tests = report["tests"].as_array().ok_or_else(invalid)?;
    // These are the existing producers' contract fields: ordinary cpf test
    // always carries a fact outcome (including not_published); seeded jobs
    // instead carry rerun metadata on every entry. interactor-test has neither.
    let test_provenance = report.get("fact").is_some_and(|v| !v.is_null())
        || (!tests.is_empty() && tests.iter().all(|t| !t["rerun"].is_null()));
    if report["outcome"] != "finished"
        || report["command"] != "test"
        || report["job"]["kind"] != "test"
        || report["job"]["id"] != job
        || report["problem"]["identity"].as_str() != Some(selected.identity.to_string().as_str())
        || report["problem"]["kind"] != "interactive"
        || !test_provenance
    {
        return Err(invalid());
    }
    let catalog = TestStore::new(selected.dir.clone())
        .catalog()
        .map_err(Error::Workspace)?;
    let mut matched = std::collections::BTreeSet::new();
    let mut ids = Vec::new();
    let mut seeded = Vec::new();
    for (index, test) in tests.iter().enumerate() {
        if test["session"].is_null() {
            continue;
        }
        let session = wire::read::read_session(&test["session"])
            .map_err(|e| Error::Workspace(format!("invalid original session: {e}")))?;
        if !eligible(&session.verdict) {
            continue;
        }
        let id = test["id"].as_str().ok_or_else(invalid)?;
        if !command.cases.is_empty() && !command.cases.iter().any(|case| case == id) {
            continue;
        }
        if !matched.insert(id.to_owned()) && check.is_some_and(|c| c.grouped()) {
            return Err(Error::Config(
                "group scoring for repeated interactive test ids is unspecified".into(),
            ));
        }
        let entry = catalog
            .entries
            .iter()
            .find(|e| e.id.as_str() == id)
            .ok_or_else(|| Error::Workspace(format!("rerun test {id:?} is missing")))?;
        if !entry.enabled && check.is_some_and(|c| c.grouped()) {
            return Err(Error::Config(
                "disabled tests cannot be selected with group scoring".into(),
            ));
        }
        verify_hash(&selected.dir, &entry.input, &test["input_sha256"])?;
        match &entry.answer {
            crate::tests_store::Answer::Absent if test["answer_sha256"].is_null() => {}
            crate::tests_store::Answer::Named(path) => {
                verify_hash(&selected.dir, path, &test["answer_sha256"])?
            }
            _ => {
                return Err(Error::Workspace(format!(
                    "rerun test {id:?} answer changed"
                )));
            }
        }
        let interactor_mode = settings
            .interactor
            .seed
            .as_ref()
            .map_or(SeedMode::None, |v| v.value);
        if mode(session.seeds.solution) != settings.solution_seed.value
            || mode(session.seeds.interactor) != interactor_mode
        {
            return Err(Error::Config(format!(
                "rerun test {id:?} seed declaration changed"
            )));
        }
        ids.push(entry.id.clone());
        seeded.push(SeededTest {
            rerun: TestRerun {
                of_job: job.into(),
                of_index: index.try_into().map_err(|_| invalid())?,
                of_test: id.into(),
                reproduced: None,
            },
            seeds: session.seeds,
            verdict: session.verdict,
        });
    }
    if ids.is_empty() || command.cases.iter().any(|id| !matched.contains(id)) {
        return Err(Error::Workspace(
            "no eligible entry for rerun selection".into(),
        ));
    }
    *command.seeded.borrow_mut() = seeded;
    Ok(ids)
}

fn eligible(verdict: &SessionVerdict) -> bool {
    match verdict {
        SessionVerdict::Passed
        | SessionVerdict::Cancelled
        | SessionVerdict::Infrastructure
        | SessionVerdict::InternalPolicyError => false,
        SessionVerdict::Scored { raw, scale, .. } => raw != scale,
        _ => true,
    }
}
fn mode(seed: SessionSeed) -> SeedMode {
    match seed {
        SessionSeed::None => SeedMode::None,
        SessionSeed::Env { .. } => SeedMode::Env,
        SessionSeed::Argv { .. } => SeedMode::Argv,
    }
}
fn verify_hash(problem: &Path, relative: &str, expected: &serde_json::Value) -> Result<(), Error> {
    let path = relative
        .split('/')
        .fold(problem.to_path_buf(), |path, part| path.join(part));
    let mut file = crate::tests_store::open_regular(&path)
        .map_err(|e| Error::Workspace(format!("{}: {e}", path.display())))?;
    let mut hash = Sha256::new();
    let mut buffer = [0; 32 * 1024];
    loop {
        let n = file
            .read(&mut buffer)
            .map_err(|e| Error::Workspace(format!("{}: {e}", path.display())))?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    if expected.as_str() != Some(format!("{:x}", hash.finalize()).as_str()) {
        return Err(Error::Workspace(format!(
            "{}: rerun hash changed",
            path.display()
        )));
    }
    Ok(())
}
