//! Declared-solution checks reuse test jobs, without user facts or hooks.
use super::*;
use std::cell::Cell;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Expectation {
    Met,
    Contradicted,
    Undecided,
}
impl Expectation {
    fn text(self) -> &'static str {
        match self {
            Self::Met => "expectation met",
            Self::Contradicted => "expectation contradicted",
            Self::Undecided => "expectation not decided",
        }
    }
}

struct Solution<'a> {
    test: &'a TestRunCommand,
    judge_notices: &'a Cell<bool>,
    list: &'static str,
    index: usize,
    expectation: Cell<Option<Expectation>>,
}
impl JobCommand for Solution<'_> {
    fn take_judge_notices(&self) -> bool {
        self.judge_notices.replace(false)
    }
    fn kind(&self) -> JobKind {
        JobKind::Test
    }
    fn operation(&self) -> Operation {
        // The workspace target is not required. interactor_target resolves the
        // declaration with Operation::Test after full-universe validation.
        Operation::Inspect
    }
    fn declared_solution(&self) -> Option<(&str, usize)> {
        Some((self.list, self.index))
    }
    fn deadline_ms(&self) -> Result<Option<u64>, Error> {
        self.test.deadline_ms()
    }
    fn select_tests(
        &self,
        selected: &Selected,
        config: &LoadedConfig,
        target: &TargetPlan,
    ) -> Result<Vec<Identifier>, Error> {
        self.test.select_tests(selected, config, target)
    }
    fn request(&self, target: &TargetPlan) -> JobRequest {
        self.test.request(target)
    }
    fn summary(&self, report: &FinalizedReport) -> Vec<String> {
        let expectation = evaluate(self.list == "good", report);
        self.expectation.set(Some(expectation));
        let data = report.data();
        let verdict = crate::report::render_label(&label(
            LabelSubject::Job(data.result.verdict),
            &DisplayContext {
                job_score: data.details.score.clone(),
                ..DisplayContext::default()
            },
        ));
        vec![format!(
            "{} {}: job {}: {}; {}",
            self.list,
            self.index + 1,
            data.job.id,
            verdict,
            expectation.text()
        )]
    }
}

fn evaluate(good: bool, report: &FinalizedReport) -> Expectation {
    use crate::report::{Scoring, TestVerdict as T};
    let data = report.data();
    let passed = matches!(data.result.verdict, JobVerdict::Passed | JobVerdict::Scored)
        && !data.tests.is_empty()
        && data.tests.iter().all(|test| {
            matches!(test.verdict, Some(T::Passed))
                || (matches!(test.verdict, Some(T::Scored))
                    && data
                        .details
                        .target
                        .as_ref()
                        .and_then(|target| target.check.as_ref())
                        .is_some_and(|check| {
                            matches!(check.scoring, Scoring::Points { scale, .. } if test.score == Some(scale))
                        }))
        });
    let solution_failure = data.tests.iter().any(|test| {
        matches!(
            test.verdict,
            Some(
                T::WrongAnswer
                    | T::PresentationError
                    | T::WallDeadline
                    | T::SessionLimit
                    | T::Idle
                    | T::MemoryLimit
                    | T::CpuTimeLimit
                    | T::OutputBudget
                    | T::Signal
                    | T::NonzeroExit
            )
        ) || test.score.is_some_and(|score| {
            data.details
                .target
                .as_ref()
                .and_then(|target| target.check.as_ref())
                .is_some_and(
                    |check| matches!(check.scoring, Scoring::Points { scale, .. } if score < scale),
                )
        })
    });
    if (good && passed) || (!good && solution_failure) {
        Expectation::Met
    } else if (!good && passed) || (good && data.details.pre_delivery_exit.code == 1) {
        Expectation::Contradicted
    } else {
        Expectation::Undecided
    }
}

pub(crate) fn run(
    cases: Vec<String>,
    deadline: Option<String>,
    problem: Option<&str>,
    profile: Option<String>,
    config_path: Option<PathBuf>,
    cache: crate::cli::CacheArgs,
) -> Result<ExitCode, Error> {
    let test = TestRunCommand::new(cases, deadline)?;
    let judge_notices = Cell::new(true);
    let cancel = CancelState::new();
    let signals = cfg!(any(target_os = "linux", target_os = "macos"))
        .then(|| CancelSignals::install(cancel.clone()))
        .transpose()
        .map_err(|e| Error::Infrastructure(format!("signal listener: {e}")))?;
    let outcome = (|| {
        let cwd = std::env::current_dir()
            .map_err(|e| Error::Workspace(format!("cannot read current directory: {e}")))?;
        if !cfg!(any(target_os = "linux", target_os = "macos"))
            && crate::workspace::find_optional_root(&cwd)?.is_none()
        {
            return Err(Error::Infrastructure(
                "interactor-test requires Linux or macOS".into(),
            ));
        }
        let root = crate::workspace::find_root(&cwd)?;
        let probe = Solution {
            test: &test,
            judge_notices: &judge_notices,
            list: "",
            index: 0,
            expectation: Cell::new(None),
        };
        let mut refusal = transport::early_refusal(
            JobKind::Test,
            &Error::Internal("planning interactor-test".into()),
        );
        let planned = plan_invocation(
            &probe,
            &root,
            &cwd,
            problem,
            profile.clone(),
            config_path.clone(),
            &mut refusal,
            cache.judge,
        );
        check_cancel(&cancel)?;
        let mut first = planned?;
        let declaration = first
            .config
            .judging()
            .map_err(|e| Error::Config(e.to_string()))?
            .and_then(|check| check.interactor_test.as_ref())
            .expect("validated declaration");
        let solutions: Vec<_> = [
            ("good", declaration.good.len()),
            ("bad", declaration.bad.len()),
        ]
        .into_iter()
        .flat_map(|(list, count)| (0..count).map(move |index| (list, index)))
        .collect();
        first
            .presentation
            .as_mut()
            .expect("problem presentation")
            .target_name = Some(format!("{}-1", solutions[0].0));
        let mut prepared = Some(first);
        let mut status = ExitCode::Success;
        let mut stopped = false;
        let mut counts = [0_usize; 4];
        for (list, index) in solutions {
            if stopped {
                crate::stderrln!("{list} {}: not run; expectation not decided", index + 1);
                counts[3] += 1;
                continue;
            }
            let solution = Solution {
                test: &test,
                judge_notices: &judge_notices,
                list,
                index,
                expectation: Cell::new(None),
            };
            let result = run_job(
                &solution,
                problem,
                profile.clone(),
                MachineArgs::default(),
                config_path.clone(),
                Some(SharedInvocation {
                    cancel: cancel.job_state(),
                    plan: prepared.take(),
                }),
                cache,
            );
            let own = match result {
                Ok(status) => status,
                Err(error) => {
                    crate::stderrln!("cpf: error: {error}");
                    error.exit_code()
                }
            };
            let expectation = solution.expectation.get().unwrap_or_else(|| {
                crate::stderrln!(
                    "{list} {}: job unavailable: status {}; expectation not decided",
                    index + 1,
                    own as u8
                );
                Expectation::Undecided
            });
            counts[match expectation {
                Expectation::Met => 0,
                Expectation::Contradicted => 1,
                Expectation::Undecided => 2,
            }] += 1;
            if !matches!(
                own,
                ExitCode::Success | ExitCode::Failed | ExitCode::NotVerified
            ) {
                status = own;
                stopped = true;
            } else if expectation == Expectation::Contradicted {
                status = ExitCode::Failed;
            } else if expectation == Expectation::Undecided && status == ExitCode::Success {
                status = ExitCode::NotVerified;
            }
        }
        crate::stderrln!(
            "interactor-test: {} met, {} contradicted, {} not decided, {} not run",
            counts[0],
            counts[1],
            counts[2],
            counts[3]
        );
        Ok(status)
    })();
    let status = match outcome {
        Ok(status) => status,
        Err(error) => {
            crate::stderrln!("cpf: error: {error}");
            exit_status(&ExitInputs {
                failure: Some(error.class()),
                cancellation: cancel.cancellation().is_some(),
                ..ExitInputs::default()
            })
        }
    };
    Ok(signals.map_or(status, |signals| signals.finish(status)))
}

struct PlaybackCommand {
    test: TestRunCommand,
    playback: crate::cli::TranscriptPlayback,
}
impl JobCommand for PlaybackCommand {
    fn kind(&self) -> JobKind {
        JobKind::Test
    }
    fn operation(&self) -> Operation {
        Operation::Inspect
    }
    fn playback_interactor(&self) -> bool {
        true
    }
    fn transcript_playback(&self) -> Option<&crate::cli::TranscriptPlayback> {
        Some(&self.playback)
    }
    fn publishes_run_fact(&self) -> bool {
        false
    }
    fn deadline_ms(&self) -> Result<Option<u64>, Error> {
        self.test.deadline_ms()
    }
    fn select_tests(
        &self,
        _selected: &Selected,
        _config: &LoadedConfig,
        _target: &TargetPlan,
    ) -> Result<Vec<Identifier>, Error> {
        Ok(Vec::new())
    }
    fn request(&self, target: &TargetPlan) -> JobRequest {
        self.test.request(target)
    }
    fn summary(&self, report: &FinalizedReport) -> Vec<String> {
        self.test.summary(report)
    }
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn playback(
    selector: String,
    eager: bool,
    deadline: Option<String>,
    problem: Option<&str>,
    profile: Option<String>,
    config: Option<PathBuf>,
    cache: crate::cli::CacheArgs,
    machine: MachineArgs,
) -> Result<ExitCode, Error> {
    let command = PlaybackCommand {
        test: TestRunCommand::new(Vec::new(), deadline)?,
        playback: crate::cli::TranscriptPlayback {
            selector,
            preserved: false,
            eager,
        },
    };
    run_with_cache_config(&command, problem, profile, machine, config, cache)
}
