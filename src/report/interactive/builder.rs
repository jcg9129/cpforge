//! Test-only emission-contract builder. Pending wakeup deliveries are unordered;
//! the builder records prerequisites first, coalesces triggers/conditions, and
//! close() completes every started role; record() also exposes snapshots for
//! tests that check rejection of incomplete records.
use super::*;
use crate::supervisor::{
    UnverifiedReason,
    session::{InfrastructureDetail, InfrastructureKind},
};

#[derive(Clone, Debug)]
pub(super) struct RecordBuilder {
    pub events: Vec<Event>,
    pub authority: InteractiveAuthority,
    pub scoring: Scoring,
    pub checker_result: ValidationResult,
}

pub(super) fn passed() -> ValidationResult {
    ValidationResult::Ok(AuthorityResult::Passed)
}
pub(super) fn rejected() -> ValidationResult {
    ValidationResult::Ok(AuthorityResult::Failed {
        kind: super::super::JudgeFail::WrongAnswer,
    })
}
pub(super) fn scored() -> ValidationResult {
    ValidationResult::Ok(AuthorityResult::Scored {
        raw: Score::parse("12.5").unwrap(),
        scale: Score::parse("100").unwrap(),
    })
}
pub(super) fn unverified() -> Cleanup {
    Cleanup::Unverified {
        reason: UnverifiedReason::ProcUnavailable,
    }
}
pub(super) fn signal(signal: i32) -> Termination {
    Termination::Signalled {
        signal,
        core_dumped: false,
    }
}
pub(super) fn infrastructure(kind: InfrastructureKind) -> Fact {
    Fact::Infrastructure {
        detail: InfrastructureDetail::new(kind, "condition"),
        suppressed: 0,
    }
}
pub(super) fn stopped(role: Role, cause: StopCause) -> Fact {
    Fact::StopRequested { role, cause }
}

impl RecordBuilder {
    pub fn empty(checking: InteractiveChecking) -> Self {
        Self {
            events: Vec::new(),
            authority: InteractiveAuthority {
                checking,
                checker_profile: JudgeProfile::Testlib,
                early_reader_close: false,
            },
            scoring: Scoring::PassFail,
            checker_result: passed(),
        }
    }
    pub fn new(checking: InteractiveChecking) -> Self {
        let mut b = Self::empty(checking);
        b.wakeup(vec![
            Fact::Started { role: Role::I },
            Fact::Started { role: Role::S },
        ]);
        b
    }
    /// Initial pair with either role refused at admission; the other may start
    /// or also be refused. Non-cancel refusals emit their Infrastructure fact.
    pub fn start_decisions(
        checking: InteractiveChecking,
        failures: [Option<StartFailureKind>; 2],
        cancelled: bool,
    ) -> Self {
        let mut b = Self::empty(checking);
        let mut pending: Vec<_> = [Role::S, Role::I]
            .into_iter()
            .zip(failures)
            .map(|(role, failure)| match failure {
                Some(kind) => Fact::NotStarted {
                    role,
                    reason: crate::supervisor::session::StartFailure {
                        kind,
                        code: 0,
                        text: crate::supervisor::session::BoundedText::new("start failure"),
                    },
                },
                None => Fact::Started { role },
            })
            .collect();
        if cancelled {
            pending.push(Fact::CancelRequested);
        }
        b.wakeup(pending);
        b
    }
    pub fn points(&mut self) {
        self.scoring = Scoring::Points {
            scale: Score::parse("100").unwrap(),
            aggregation: super::super::Aggregation::Sum,
        };
    }
    pub fn record(&self) -> &[Event] {
        &self.events
    }
    pub fn reduction(&self) -> SessionReduction {
        reduce(self.record(), self.authority, self.scoring)
    }
    pub fn has(&self, predicate: impl Fn(&Fact) -> bool) -> bool {
        self.events.iter().any(|e| predicate(&e.fact))
    }
    fn stop(&self, role: Role) -> Option<u64> {
        self.events.iter().find_map(|e| {
            matches!(e.fact, Fact::StopRequested { role: r, .. } if r == role).then_some(e.obs_seq)
        })
    }
    pub fn wakeup(&mut self, mut pending: Vec<Fact>) {
        // Supply the consequences of this delivery before pure ordering.
        let conditions: Vec<_> = pending.iter().filter_map(visible_condition).collect();
        pending.extend(conditions.into_iter().map(infrastructure));
        if !pending
            .iter()
            .any(|f| matches!(f, Fact::AuthorityComplete { .. }))
        {
            let completion = pending.iter().find_map(|fact| {
                let mut prefix = self.events.clone();
                prefix.push(Event {
                    obs_seq: 0,
                    decision_pos: 0,
                    fact: fact.clone(),
                });
                authority_completion(&prefix, self.authority).cloned()
            });
            if let Some(result) = completion {
                pending.push(Fact::AuthorityComplete { result });
            }
        }
        for mut fact in crate::supervisor::session::order_wakeup(
            &self.events,
            pending,
            self.authority.checker_profile,
        )
        .expect("delivery must satisfy the emission contract")
        {
            match &mut fact {
                Fact::CancelRequested if self.has(|f| matches!(f, Fact::CancelRequested)) => {
                    continue;
                }
                Fact::Infrastructure { suppressed, .. } => {
                    if let Some(Event {
                        fact:
                            Fact::Infrastructure {
                                suppressed: prior, ..
                            },
                        ..
                    }) = self
                        .events
                        .iter_mut()
                        .find(|e| matches!(e.fact, Fact::Infrastructure { .. }))
                    {
                        *prior = prior.saturating_add(1).saturating_add(*suppressed);
                        continue;
                    }
                }
                Fact::RootExited {
                    role,
                    provenance: Provenance::Stopped(seq),
                    ..
                } => *seq = self.stop(*role).unwrap(),
                _ => {}
            }
            let seq = self.events.len() as u64;
            let decision_pos = match &fact {
                Fact::ValidationDone { role, .. } => self
                    .events
                    .iter()
                    .find_map(|e| {
                        matches!(e.fact, Fact::RootExited { role: r, .. } if r == *role)
                            .then_some(e.obs_seq)
                    })
                    .unwrap(),
                Fact::AuthorityComplete { .. } => self.events.last().unwrap().decision_pos,
                _ => seq,
            };
            self.events.push(Event {
                obs_seq: seq,
                decision_pos,
                fact,
            });
        }
        assert!(self.events.len() <= 17);
    }
    pub fn exit(&mut self, role: Role, status: Termination) {
        let provenance = self
            .stop(role)
            .map_or(Provenance::Natural, Provenance::Stopped);
        self.wakeup(vec![Fact::RootExited {
            role,
            status,
            provenance,
            memory_limit: false,
            cpu_limit: None,
        }]);
    }
    pub fn cleanup(&mut self, role: Role, cleanup: Cleanup) {
        self.wakeup(vec![Fact::CleanupResult { role, cleanup }]);
    }
    pub fn validate(&mut self, role: Role, requested: ValidationResult) {
        let (status, provenance, memory_limit, cpu_limit) = self
            .events
            .iter()
            .find_map(|e| match e.fact {
                Fact::RootExited {
                    role: r,
                    status,
                    provenance,
                    memory_limit,
                    cpu_limit,
                } if r == role => Some((status, provenance, memory_limit, cpu_limit)),
                _ => None,
            })
            .unwrap();
        let cleanup = self
            .events
            .iter()
            .find_map(|e| match e.fact {
                Fact::CleanupResult { role: r, cleanup } if r == role => Some(cleanup),
                _ => None,
            })
            .unwrap();
        let outcome = if memory_limit
            || cpu_limit.is_some()
            || matches!(provenance, Provenance::Stopped(_))
            || crash(status, profile(role, self.authority))
            || matches!(cleanup, Cleanup::Incomplete { .. })
        {
            ValidationResult::NotRead
        } else if matches!(cleanup, Cleanup::Unverified { .. }) {
            ValidationResult::Unverified
        } else if matches!(
            requested,
            ValidationResult::Ok(AuthorityResult::Scored { .. })
        ) && self.scoring == Scoring::PassFail
        {
            ValidationResult::Failed {
                class: JudgeFailClass::ProtocolUnsupported,
                reason: JudgeReason::OutcomeUnsupported,
            }
        } else if role == Role::I
            && self.authority.checking != InteractiveChecking::Interactor
            && matches!(
                requested,
                ValidationResult::Ok(AuthorityResult::Scored { .. })
            )
        {
            ValidationResult::Failed {
                class: JudgeFailClass::ProtocolUnsupported,
                reason: JudgeReason::OutsideAuthority,
            }
        } else {
            requested
        };
        let extraction = matches!(outcome, ValidationResult::NotRead)
            && !memory_limit
            && cpu_limit.is_none()
            && matches!(provenance, Provenance::Natural)
            && !crash(status, profile(role, self.authority))
            && cleanup == Cleanup::Confirmed;
        let mut pending = vec![Fact::ValidationDone { role, outcome }];
        if extraction {
            pending.push(infrastructure(InfrastructureKind::JudgeExtraction));
        }
        self.wakeup(pending);
    }
    pub fn finish_role(&mut self, role: Role, outcome: ValidationResult) {
        if !self.has(|f| matches!(f, Fact::Started { role: r } if *r == role)) {
            return;
        }
        if !self.has(|f| matches!(f, Fact::RootExited { role: r, .. } if *r == role)) {
            let code = match &outcome {
                ValidationResult::Ok(AuthorityResult::Failed {
                    kind: super::super::JudgeFail::WrongAnswer,
                }) => 1,
                ValidationResult::Ok(AuthorityResult::Failed {
                    kind: super::super::JudgeFail::PresentationError,
                }) => 2,
                ValidationResult::Ok(AuthorityResult::Scored { .. }) => 7,
                ValidationResult::Failed {
                    class: JudgeFailClass::DeclaredFail,
                    ..
                } => 3,
                _ => 0,
            };
            self.exit(role, Termination::Exited { code });
        }
        if !self.has(|f| matches!(f, Fact::CleanupResult { role: r, .. } if *r == role)) {
            self.cleanup(role, Cleanup::Confirmed);
        }
        if role != Role::S && validation(&self.events, role).is_none() {
            self.validate(role, outcome);
        }
    }
    pub fn decide_checker(&mut self) {
        if self.authority.checking == InteractiveChecking::Interactor
            || self.has(|f| {
                matches!(
                    f,
                    Fact::Started {
                        role: Role::Checker
                    } | Fact::NotStarted {
                        role: Role::Checker,
                        ..
                    } | Fact::CheckerSkipped { .. }
                )
            })
        {
            return;
        }
        let fact = if self.has(|f| matches!(f, Fact::CancelRequested)) {
            Fact::CheckerSkipped {
                reason: CheckerSkipReason::Cancelled,
            }
        } else if self.has(|f| matches!(f, Fact::Infrastructure { .. }))
            || self
                .events
                .iter()
                .any(|e| decisive(e, &self.events, self.authority).is_some())
            || validation(&self.events, Role::I) != Some(&passed())
        {
            Fact::CheckerSkipped {
                reason: CheckerSkipReason::NotEligible,
            }
        } else {
            Fact::Started {
                role: Role::Checker,
            }
        };
        self.wakeup(vec![fact]);
    }
    pub fn close(&mut self) {
        self.finish_role(Role::S, passed());
        self.finish_role(Role::I, passed());
        self.decide_checker();
        self.finish_role(Role::Checker, self.checker_result.clone());
    }
    pub fn expect(&mut self, expected: SessionVerdict) {
        self.close();
        let reduced = self.reduction();
        assert_eq!(reduced.verdict, expected, "{reduced:?}\n{:#?}", self.events);
    }
    pub fn reindex(&mut self) {
        let mut exits = [0; 3];
        let mut stops = [0; 3];
        for (index, event) in self.events.iter_mut().enumerate() {
            event.obs_seq = index as u64;
            event.decision_pos = index as u64;
            match &mut event.fact {
                Fact::StopRequested { role, .. } => stops[*role as usize] = index as u64,
                Fact::RootExited {
                    role, provenance, ..
                } => {
                    exits[*role as usize] = index as u64;
                    if let Provenance::Stopped(seq) = provenance {
                        *seq = stops[*role as usize];
                    }
                }
                Fact::ValidationDone { role, .. } => event.decision_pos = exits[*role as usize],
                _ => {}
            }
        }
        for index in 1..self.events.len() {
            if matches!(self.events[index].fact, Fact::AuthorityComplete { .. }) {
                self.events[index].decision_pos = self.events[index - 1].decision_pos;
            }
        }
    }
}
