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
    let persistent = check.is_some_and(|c| c.persistent());
    if report["target"]["check"]["interactive"]["persistent"]
        .as_bool()
        .unwrap_or(false)
        != persistent
    {
        return Err(Error::Config("rerun persistent declaration changed".into()));
    }
    if persistent {
        let original = wire::read::read_check_config(&report["target"]["check"])
            .map_err(|e| Error::Workspace(e.to_string()))?;
        let original = original.interactive.as_ref().ok_or_else(invalid)?;
        let interactor_mode = settings
            .interactor
            .seed
            .as_ref()
            .map_or(SeedMode::None, |v| v.value);
        if original.solution_seed != settings.solution_seed.value
            || original.interactor_seed != interactor_mode
        {
            return Err(Error::Config(
                "rerun session seed declaration changed".into(),
            ));
        }
    }
    // An unstarted I has no recorded seed. It still belongs to the original
    // membership and shares the seed of the single recorded S.
    let shared_seed = if persistent {
        let recorded = tests.iter().find_map(|test| {
            (!test["session"].is_null())
                .then(|| wire::read::read_session(&test["session"]).ok())
                .flatten()
                .map(|session| session.seeds.solution)
        });
        Some(match recorded {
            Some(seed) => seed,
            None => solution_seed_from_spec(
                path.parent().expect("report directory"),
                &report,
                settings.solution_seed.value,
            )?,
        })
    } else {
        None
    };
    let catalog = TestStore::new(selected.dir.clone())
        .catalog()
        .map_err(Error::Workspace)?;
    let mut matched = std::collections::BTreeSet::new();
    let mut ids = Vec::new();
    let mut seeded = Vec::new();
    for (index, test) in tests.iter().enumerate() {
        let session = if test["session"].is_null() {
            None
        } else {
            Some(
                wire::read::read_session(&test["session"])
                    .map_err(|e| Error::Workspace(format!("invalid original session: {e}")))?,
            )
        };
        if !persistent && session.as_ref().is_none_or(|s| !eligible(&s.verdict)) {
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
        let seeds = session.as_ref().map_or_else(
            || crate::report::SessionSeeds {
                solution: shared_seed.expect("unstarted persistent member"),
                interactor: SessionSeed::None,
            },
            |s| s.seeds.clone(),
        );
        if mode(seeds.solution) != settings.solution_seed.value
            || (session.is_some() && mode(seeds.interactor) != interactor_mode)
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
            seeds,
            verdict: session.map(|s| s.verdict),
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

/// Before I1 starts, only the shared execution spec contains S's seed.
/// Recover that declaration from the bounded, digest-verified fixed run path.
fn solution_seed_from_spec(
    directory: &Path,
    report: &serde_json::Value,
    mode: SeedMode,
) -> Result<SessionSeed, Error> {
    if mode == SeedMode::None {
        return Ok(SessionSeed::None);
    }
    let unavailable = || Error::Workspace("persistent rerun has no retained session seed".into());
    let index = report["sessions"][0]["solution"]
        .as_u64()
        .ok_or_else(unavailable)? as usize;
    let execution = &report["executions"][index];
    let run = execution["run"].as_str().ok_or_else(unavailable)?;
    let relative = Path::new(run).join("spec.json");
    if execution["spec"]["path"].as_str() != Some(format!("{run}/spec.json").as_str()) {
        return Err(unavailable());
    }
    let path = crate::storage::checked_path(directory, &relative, false)
        .map_err(|e| Error::Workspace(e.to_string()))?;
    let mut bytes = Vec::new();
    crate::storage::stress_failures::open_regular(&path)
        .map_err(|e| Error::Workspace(e.to_string()))?
        .take(256 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Error::Workspace(e.to_string()))?;
    if bytes.len() > 256 * 1024 {
        return Err(Error::Workspace(
            "source solution spec exceeds 256 KiB".into(),
        ));
    }
    let spec = wire::read::read_json(&bytes).map_err(|e| Error::Workspace(e.to_string()))?;
    let digest = wire::read::spec_digest(&spec).map_err(|e| Error::Workspace(e.to_string()))?;
    let digest: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    if execution["spec"]["digest"] != digest {
        return Err(Error::Workspace(
            "source solution spec digest mismatch".into(),
        ));
    }
    let value = match mode {
        SeedMode::Env => spec["env"].as_array().and_then(|env| {
            env.iter()
                .find(|pair| pair["name"]["utf8"] == "CPF_SEED_SOLUTION")
                .map(|pair| &pair["value"]["utf8"])
        }),
        SeedMode::Argv => spec["args"]
            .as_array()
            .and_then(|args| args.last())
            .map(|arg| &arg["utf8"]),
        SeedMode::None => unreachable!("seeded mode"),
    }
    .ok_or_else(unavailable)?;
    let value = wire::read::read_u64(value).map_err(|e| Error::Workspace(e.to_string()))?;
    Ok(match mode {
        SeedMode::Env => SessionSeed::Env { value },
        SeedMode::Argv => SessionSeed::Argv { value },
        SeedMode::None => unreachable!("seeded mode"),
    })
}
