//! Stress lends the ordinary session runner one pair at a time.
use super::*;
use crate::jobs::engine::{self as e, *};
use crate::report as r;
use sha2::{Digest, Sha256};

pub(super) fn seeds(config: &crate::config::CheckConfig, generator: u64) -> r::SessionSeeds {
    let settings = config.interactive.as_ref().expect("interactive");
    let derive = |role: &str, mode| {
        let value = super::classification::derived_seed(role, generator);
        match mode {
            r::SeedMode::None => r::SessionSeed::None,
            r::SeedMode::Env => r::SessionSeed::Env { value },
            r::SeedMode::Argv => r::SessionSeed::Argv { value },
        }
    };
    r::SessionSeeds {
        solution: derive("solution", settings.solution_seed.value),
        interactor: derive(
            "interactor",
            settings
                .interactor
                .seed
                .as_ref()
                .map_or(r::SeedMode::None, |v| v.value),
        ),
    }
}

#[derive(Debug)]
pub(super) struct CompletedSession {
    pub executions: Vec<ExecutionReport>,
    pub record: Box<r::Session>,
    pub state: Box<e::interactive_job::StressSession>,
    pub warnings: Vec<WireWarning>,
}

#[allow(clippy::too_many_arguments)] // Frozen session inputs and shared job services.
pub(super) async fn run(
    context: &e::Context<'_>,
    run: AdmittedRun<Recipe>,
    live: &LiveIteration<'_, Recipe>,
    config: &crate::config::CheckConfig,
    seeds: &r::SessionSeeds,
    input: &(PathBuf, u64),
    assets: &[Vec<crate::jobs::roles::StagedFile>; ROLE_SLOTS],
    executor: &mut dyn Executor,
    persistence: &mut dyn Persistence,
    report_refused: bool,
) -> Result<Box<CompletedSession>, AdmissionError> {
    let roles = if run.id.role == BatchRole::Brute {
        [
            BatchRole::Brute,
            BatchRole::BruteInteractor,
            BatchRole::BruteChecker,
        ]
    } else {
        [
            BatchRole::Candidate,
            BatchRole::CandidateInteractor,
            BatchRole::CandidateChecker,
        ]
    };
    let test = crate::tests_store::FrozenTest {
        id: "stress".parse().expect("test id"),
        origin: crate::tests_store::Origin::Stress,
        input: crate::storage::inputs::FrozenFile {
            path: input.0.clone(),
            len: input.1,
            sha256: input_hash(&input.0).map_err(|_| AdmissionError::State)?,
        },
        answer: crate::tests_store::FrozenAnswer::Absent,
        settings: Default::default(),
    };
    let plan = |role: BatchRole, recipe, stage, execution_role| PlannedExecution {
        index: role.index() as u32,
        stage,
        role: execution_role,
        depends_on_build: false,
        recipe,
        stdin: None,
        test: Some(test.clone()),
    };
    let solution = plan(
        roles[0],
        run.template,
        if roles[0] == BatchRole::Brute {
            Stage::Brute
        } else {
            Stage::Run
        },
        Role::Test {
            test: "stress".into(),
        },
    );
    let interactor = plan(
        roles[1],
        live.session_template(roles[1])
            .ok_or(AdmissionError::State)?,
        Stage::Interactor,
        Role::Interactor {
            test: "stress".into(),
        },
    );
    let checker = live.session_template(roles[2]).map(|recipe| {
        plan(
            roles[2],
            recipe,
            Stage::Checker,
            Role::Checker {
                test: "stress".into(),
            },
        )
    });
    let target = e::TargetState {
        pending: None,
        free: None,
        validated: None,
    };
    let mut session = Box::new(e::interactive_job::StressSession {
        iteration: run.id.iteration,
        shrink: run.id.shrink,
        roles,
        assets: [
            assets[roles[1].index()].clone(),
            assets[roles[2].index()].clone(),
        ],
        runs: Vec::with_capacity(3),
    });
    let mut refused = false;
    let (executions, record, warnings) = Box::pin(context.connected_test(
        solution,
        interactor,
        checker,
        &target,
        config,
        executor,
        persistence,
        &mut refused,
        report_refused,
        Some(seeds),
        Some(&mut session),
    ))
    .await;
    Ok(Box::new(CompletedSession {
        executions,
        record: record.ok_or(AdmissionError::State)?,
        state: session,
        warnings,
    }))
}

fn input_hash(path: &Path) -> std::io::Result<[u8; 32]> {
    use std::io::Read;
    let mut file = crate::storage::stress_failures::open_regular(path)?;
    let mut hash = Sha256::new();
    let mut buffer = Box::new([0u8; 64 * 1024]);
    loop {
        let read = file.read(buffer.as_mut())?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    Ok(hash.finalize().into())
}
