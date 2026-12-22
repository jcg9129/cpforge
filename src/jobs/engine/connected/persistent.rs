//! APPES extraction between persistent case admissions. All waits that can
//! outlive an I root remain inside the shared-root driver's supervision.
use super::*;
use crate::supervisor::session::persistent::{self as p, CaseDisposition, State};

#[derive(Debug)]
pub struct JudgedPersistentCase {
    pub position: usize,
    pub result: r::PersistentCaseResult,
    pub interactor_evidence: Option<Box<super::super::JudgeEvidence>>,
    pub tout: Option<PathBuf>,
    pub notes: Vec<(Role, r::RunNote)>,
    pub cwd_overflow: Vec<(Role, u64)>,
    pub scratch_kept: Vec<Role>,
}

#[derive(Debug)]
pub struct JudgedPersistentSession {
    /// One S record, followed by ordered per-case I records. Never publish S
    /// again inside a test's execution range.
    pub execution: p::Outcome,
    pub cases: Vec<JudgedPersistentCase>,
}

impl JudgedPersistentSession {
    /// Only unstarted members have a not-run verdict. The finished lifecycle
    /// distinguishes an ordinary failed case from globally closed admission.
    pub fn not_run(&self, position: usize) -> Option<r::TestVerdict> {
        self.execution
            .lifecycle
            .not_run(position)
            .map(|reason| r::TestVerdict::NotRun {
                reason: match reason {
                    p::EndReason::SessionEnded => r::SkipReason::SessionEnded,
                    p::EndReason::AdmissionClosed => r::SkipReason::AdmissionClosed,
                },
            })
    }

    pub fn participation(
        &self,
        session: u32,
        position: usize,
    ) -> Option<r::PersistentParticipation> {
        let case = self.execution.cases.get(position)?;
        Some(r::PersistentParticipation {
            session,
            position: u32::try_from(position).ok()?,
            unconsumed: case.unconsumed.unwrap_or(0),
            s_cpu_us: case.solution_cpu_us,
            s_wall_us: case
                .solution_wall
                .and_then(|wall| u64::try_from(wall.as_micros()).ok()),
        })
    }
}

/// Engine preparation runs under S supervision, immediately before staging
/// the next I. The standalone adapter supplies already prepared programs.
pub(in crate::jobs::engine) trait PersistentObserver {
    fn prepare_case<'a>(
        &'a mut self,
        position: usize,
        case: &'a mut p::SessionCase,
        judging: &'a mut SessionJudging,
        cancel: s::CancelToken,
    ) -> super::super::JobFuture<'a, Result<(), p::PreparationError>>;

    /// Called only after the next start commits, with the preceding final
    /// result recomputed from the reconciled lifecycle and evidence. Returns
    /// whether the new transcript has a reservation and may start recording.
    fn committed<'a>(
        &'a mut self,
        position: usize,
        previous: Option<&'a mut JudgedPersistentCase>,
    ) -> super::super::JobFuture<'a, bool>;

    /// Physical I publication and transcript settlement, while its verdict
    /// is still provisional throughout the next case's preparation.
    fn finalized<'a>(
        &'a mut self,
        position: usize,
        record: &'a RunRecord,
    ) -> super::super::JobFuture<'a, ()>;
}

/// Fresh judge scratch and arguments for each I, ordinary exit/APPES policy,
/// and no checker. Programs/run directories and their reservations are owned
/// by the supplied spec, as for the ordinary judged-session adapter.
pub async fn run_judged_persistent_session(
    spec: p::Spec,
    judging: Vec<Box<SessionJudging>>,
) -> io::Result<Box<JudgedPersistentSession>> {
    run_observed_persistent_session(spec, judging, None).await
}

// Judging entries are large and moved one by one into case tasks.
#[allow(clippy::vec_box)]
pub(in crate::jobs::engine) async fn run_observed_persistent_session(
    mut spec: p::Spec,
    judging: Vec<Box<SessionJudging>>,
    mut observer: Option<&mut dyn PersistentObserver>,
) -> io::Result<Box<JudgedPersistentSession>> {
    if spec.cases.len() != judging.len()
        || judging
            .iter()
            .any(|j| j.checking != Checking::Interactor || j.checker.is_some())
        || spec.cases.iter().any(|c| {
            !c.interactor.cwd.is_absolute()
                || c.interactor.cwd.file_name() != Some(std::ffi::OsStr::new("cwd"))
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "persistent sessions require one interactor-only judging configuration per case",
        ));
    }
    if let Some(first) = judging.first() {
        spec.owner = Some(first.owner.clone());
    }
    let creator = spec.creator.clone();
    let cancel = spec.cancel.clone();
    let mut driver = p::Driver::start(spec).await;
    let mut cases: Vec<JudgedPersistentCase> = Vec::new();
    let mut scoring = Vec::new();
    for (position, mut config) in judging.into_iter().enumerate() {
        if driver.lifecycle().next_position().is_none() {
            break;
        }
        let config_ref = &mut *config;
        let observer_ref = &mut observer;
        let creator_ref = &*creator;
        let cancel_ref = &cancel;
        let scratch = driver
            .prepare_next_judged_settled(|mut case, preparation_cancel| async move {
                if let Some(observer) = observer_ref {
                    observer
                        .prepare_case(position, &mut case, config_ref, preparation_cancel)
                        .await?;
                }
                let directory = case
                    .interactor
                    .cwd
                    .parent()
                    .expect("validated cwd")
                    .to_owned();
                let scratch = prepare(
                    creator_ref,
                    cancel_ref,
                    &mut case.interactor,
                    config_ref,
                    None,
                    r::JudgeProfile::Testlib,
                )
                .await?;
                Ok((case, (scratch, directory)))
            })
            .await;
        let Some((scratch, directory)) = scratch else {
            break;
        };
        let observer_at_commit = &mut observer;
        let cases_at_commit = &mut cases;
        let scoring_at_commit = &scoring;
        let admitted = driver
            .run_next_committed(move |previous| {
                let previous = previous.map(|(case, state)| {
                    debug_assert!(state.final_verdict);
                    let judged = cases_at_commit.last_mut().expect("previous judged case");
                    judged.result = r::persistent_case_result(
                        case.record.events(),
                        state,
                        case.solution_error.as_ref().map(BoundedText::as_str),
                        *scoring_at_commit.last().expect("previous scoring"),
                    );
                    judged
                });
                async move {
                    match observer_at_commit {
                        Some(observer) => observer.committed(position, previous).await,
                        None => true,
                    }
                }
            })
            .await;
        if !admitted {
            break;
        }
        let position = driver.cases().len() - 1;
        if let Some(observer) = &mut observer {
            let physical = &driver.cases()[position].interactor;
            let physical = match physical {
                RunRecord::Started(root) => RunRecord::Started(root.clone()),
                RunRecord::NotStarted(reason) => RunRecord::NotStarted(reason.clone()),
                RunRecord::Transferred => RunRecord::Transferred,
            };
            driver
                .supervise(observer.finalized(position, &physical))
                .await;
        }
        let mut judged = JudgedPersistentCase {
            position,
            result: r::PersistentCaseResult {
                verdict: r::SessionVerdict::Infrastructure,
                score: None,
                message: None,
            },
            interactor_evidence: None,
            tout: None,
            notes: Vec::new(),
            cwd_overflow: Vec::new(),
            scratch_kept: Vec::new(),
        };
        // Clone the root evidence, never its physical ownership. The driver
        // stays mutable while extraction and cwd accounting run.
        let root = match &driver.cases()[position].interactor {
            RunRecord::Started(root) => Some(root.clone()),
            _ => None,
        };
        if let Some(root) = root {
            let initial = before_read(
                &driver.cases()[position].record,
                Role::I,
                r::JudgeProfile::Testlib,
                &root,
            );
            let extracted = driver
                .supervise(async {
                    let finished = read_judge(
                        &creator,
                        &config,
                        directory,
                        Some(scratch),
                        initial.is_none(),
                        r::JudgeProfile::Testlib,
                        Role::I,
                    )
                    .await;
                    let validation = initial.unwrap_or_else(|| {
                        validation(&root, r::JudgeProfile::Testlib, &finished, config.scoring)
                    });
                    let failed = finished.extraction_failed;
                    judged.tout = finished.tout.clone();
                    judged.interactor_evidence = finished.evidence.clone();
                    finish_cwd(
                        &config,
                        &config.walker,
                        Role::I,
                        finished,
                        &mut judged.notes,
                        &mut judged.cwd_overflow,
                        &mut judged.scratch_kept,
                    )
                    .await;
                    (validation, failed)
                })
                .await;
            if let Some((validation, failed)) = extracted {
                emit_validation(
                    &mut driver.current_mut().expect("admitted case").record,
                    Role::I,
                    validation,
                    Checking::Interactor,
                    failed,
                );
            }
        }
        let case = &driver.cases()[position];
        judged.result = r::persistent_case_result(
            case.record.events(),
            &driver.lifecycle().cases()[position],
            case.solution_error.as_ref().map(BoundedText::as_str),
            config.scoring,
        );
        if matches!(driver.lifecycle().state(), State::Boundary { .. }) {
            let disposition = match judged.result.verdict {
                r::SessionVerdict::Infrastructure | r::SessionVerdict::InternalPolicyError => {
                    CaseDisposition::Infrastructure
                }
                r::SessionVerdict::Cancelled => CaseDisposition::Cancelled,
                _ if interactor_accepted(driver.cases()[position].record.events()) => {
                    CaseDisposition::Accepted
                }
                _ => CaseDisposition::Rejected,
            };
            driver
                .judged(disposition)
                .expect("one judgment per admitted case");
        }
        scoring.push(config.scoring);
        cases.push(judged);
    }
    let execution = driver.finish().await;
    // Reconcile late S evidence and global interruptions only after the driver
    // finalizes the lifecycle. Earlier final records are never revisited by S.
    for (judged, scoring) in cases.iter_mut().zip(scoring) {
        let case = &execution.cases[judged.position];
        judged.result = r::persistent_case_result(
            case.record.events(),
            &execution.lifecycle.cases()[judged.position],
            case.solution_error.as_ref().map(BoundedText::as_str),
            scoring,
        );
    }
    Ok(Box::new(JudgedPersistentSession { execution, cases }))
}

fn interactor_accepted(record: &[Event]) -> bool {
    record.iter().any(|e| {
        matches!(
            e.fact,
            Fact::ValidationDone {
                role: Role::I,
                outcome: ValidationResult::Ok(AuthorityResult::Passed),
            }
        )
    }) || record.iter().any(|e| {
        matches!(e.fact,
        Fact::ValidationDone {
            role: Role::I,
            outcome: ValidationResult::Ok(AuthorityResult::Scored { raw, scale }),
        } if raw == scale)
    })
}
