//! Lossless, bounded execution facts. No verdict policy lives here.
use super::super::{Cleanup, NotStarted, Termination};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    #[serde(rename = "solution")]
    S,
    #[serde(rename = "interactor")]
    I,
    Checker,
}
impl Role {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnLimit {
    Wall,
    DialogueOutput,
    Memory,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Teardown {
    PeerDecided,
    Cancel,
    Infrastructure,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum StopCause {
    OwnLimit(OwnLimit),
    PeerAllowanceExpired,
    SessionLimit,
    Idle,
    Teardown(Teardown),
}
/// Lossy telemetry for a later stop condition; never a session fact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransportDiagnostic {
    pub role: Role,
    pub cause: StopCause,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Provenance {
    Natural,
    Stopped(u64),
}

/// The escaped JSON content is bounded, including multi-byte UTF-8 characters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BoundedText {
    text: String,
    pub truncated: bool,
}
impl BoundedText {
    pub fn as_str(&self) -> &str {
        &self.text
    }
    pub fn from_parts(text: String, truncated: bool) -> Option<Self> {
        (serde_json::to_string(&text).ok()?.len() - 2 <= 256).then_some(Self { text, truncated })
    }

    pub fn new(text: &str) -> Self {
        let mut retained = String::new();
        let mut escaped_bytes = 0;
        let mut truncated = false;
        for ch in text.chars() {
            // The quotes are not content bytes; serde owns all escape decisions.
            let length = serde_json::to_string(&ch).expect("character JSON").len() - 2;
            if escaped_bytes + length > 256 {
                truncated = true;
                break;
            }
            retained.push(ch);
            escaped_bytes += length;
        }
        Self {
            text: retained,
            truncated,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartFailureKind {
    Unsupported,
    CancelledBeforeStart,
    Worker,
    CleanupCapacity,
    UnsupportedLimit,
    InvalidLimit,
    Limit,
    CreateFailed,
    Setup,
    RetentionBudget,
    SpecTooLarge,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StartFailure {
    pub kind: StartFailureKind,
    pub code: i32,
    pub text: BoundedText,
}
impl StartFailure {
    pub(crate) fn from_reason(reason: &NotStarted) -> Self {
        let (kind, code) = match reason {
            NotStarted::Unsupported => (StartFailureKind::Unsupported, 0),
            NotStarted::CancelledBeforeStart => (StartFailureKind::CancelledBeforeStart, 0),
            NotStarted::Worker => (StartFailureKind::Worker, 0),
            NotStarted::CleanupCapacity => (StartFailureKind::CleanupCapacity, 0),
            NotStarted::UnsupportedLimit => (StartFailureKind::UnsupportedLimit, 0),
            NotStarted::InvalidLimit(_) => (StartFailureKind::InvalidLimit, 0),
            NotStarted::Limit(code) => (StartFailureKind::Limit, *code),
            NotStarted::CreateFailed { raw_error, .. } => {
                (StartFailureKind::CreateFailed, *raw_error)
            }
            NotStarted::Setup(error) => {
                (StartFailureKind::Setup, error.raw_os_error().unwrap_or(0))
            }
        };
        Self {
            kind,
            code,
            text: BoundedText::new(&format!("{reason:?}")),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InfrastructureKind {
    NotStarted,
    UnknownTermination,
    CleanupIncomplete,
    Transport,
    Supervisor,
    JudgeExtraction,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InfrastructureDetail {
    pub kind: InfrastructureKind,
    pub text: BoundedText,
}
impl InfrastructureDetail {
    pub fn new(kind: InfrastructureKind, text: &str) -> Self {
        Self {
            kind,
            text: BoundedText::new(text),
        }
    }
}

/// Only successful profile validation results can complete authority.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum AuthorityResult {
    Passed,
    Failed {
        kind: crate::report::JudgeFail,
    },
    Scored {
        raw: crate::report::Score,
        scale: crate::report::Score,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckerSkipReason {
    NotEligible,
    Cancelled,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum ValidationResult {
    Ok(AuthorityResult),
    Failed {
        class: crate::report::JudgeFailClass,
        reason: crate::report::JudgeReason,
    },
    Unverified,
    NotRead,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Fact {
    Started {
        role: Role,
    },
    NotStarted {
        role: Role,
        reason: StartFailure,
    },
    StopRequested {
        role: Role,
        cause: StopCause,
    },
    CheckerSkipped {
        reason: CheckerSkipReason,
    },
    ValidationDone {
        role: Role,
        outcome: ValidationResult,
    },
    AuthorityComplete {
        result: AuthorityResult,
    },
    CancelRequested,
    RootExited {
        role: Role,
        status: Termination,
        provenance: Provenance,
        memory_limit: bool,
        cpu_limit: Option<crate::supervisor::CpuLimitEvidence>,
    },
    CleanupResult {
        role: Role,
        cleanup: Cleanup,
    },
    Infrastructure {
        detail: InfrastructureDetail,
        suppressed: u32,
    },
}
impl Fact {
    pub(crate) fn order_key(&self) -> (u8, Option<StopCause>, Option<Role>) {
        match self {
            Self::NotStarted { role, .. } => (0, None, Some(*role)),
            Self::RootExited { role, .. } => (1, None, Some(*role)),
            Self::CleanupResult { role, .. } => (2, None, Some(*role)),
            Self::ValidationDone { role, .. } => (3, None, Some(*role)),
            Self::AuthorityComplete { .. } => (4, None, None),
            Self::CheckerSkipped { .. } => (5, None, None),
            Self::Started { role } => (6, None, Some(*role)),
            Self::StopRequested { role, cause } => (8, Some(*cause), Some(*role)),
            Self::CancelRequested => (7, None, None),
            Self::Infrastructure { .. } => (9, None, None),
        }
    }
    fn infrastructure(&self) -> bool {
        matches!(self, Self::NotStarted { reason, .. } if reason.kind != StartFailureKind::CancelledBeforeStart)
            || matches!(
                self,
                Self::RootExited {
                    status: Termination::Unknown,
                    ..
                } | Self::CleanupResult {
                    cleanup: Cleanup::Incomplete { .. },
                    ..
                }
            )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Event {
    pub obs_seq: u64,
    pub decision_pos: u64,
    pub fact: Fact,
}
impl Event {
    /// Stable JSON form; only bounded summaries of run-level data are embedded.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("bounded fact JSON")
    }
}

#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct SessionRecord {
    events: Vec<Event>,
    #[serde(skip)]
    observed: Vec<std::time::Instant>,
    #[serde(skip)]
    checker_profile: crate::report::JudgeProfile,
}
impl Default for SessionRecord {
    fn default() -> Self {
        Self {
            events: Vec::with_capacity(32),
            observed: Vec::with_capacity(32),
            checker_profile: crate::report::JudgeProfile::Testlib,
        }
    }
}
impl SessionRecord {
    pub fn events(&self) -> &[Event] {
        &self.events
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) fn transcript_events(
        &self,
        origin: std::time::Instant,
        cursor: &mut usize,
    ) -> Vec<u8> {
        let mut bytes = Vec::new();
        for (event, observed) in self.events.iter().zip(&self.observed).skip(*cursor) {
            if matches!(
                event.fact,
                Fact::Started { .. } | Fact::StopRequested { .. } | Fact::RootExited { .. }
            ) {
                let entry = serde_json::json!({"time_ns": observed.saturating_duration_since(origin).as_nanos().min(u64::MAX as u128) as u64, "event": event});
                serde_json::to_writer(&mut bytes, &entry).expect("bounded event JSON");
                bytes.push(b'\n');
            }
        }
        *cursor = self.events.len();
        bytes
    }
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("bounded record JSON")
    }
    pub(super) fn stop(&self, role: Role) -> Option<u64> {
        self.events.iter().find_map(|e| {
            matches!(e.fact, Fact::StopRequested { role: r, .. } if r == role).then_some(e.obs_seq)
        })
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) fn exited(&self, role: Role) -> bool {
        self.events
            .iter()
            .any(|e| matches!(e.fact, Fact::RootExited { role: r, .. } if r == role))
    }
    pub(super) fn cancelled(&self) -> bool {
        self.events
            .iter()
            .any(|e| matches!(e.fact, Fact::CancelRequested))
    }
    pub(super) fn infrastructure(&self) -> bool {
        self.events
            .iter()
            .any(|e| matches!(e.fact, Fact::Infrastructure { .. }))
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn checker_profile(&mut self, profile: crate::report::JudgeProfile) {
        self.checker_profile = profile;
    }
    /// Re-evaluate eligibility after *each* append, rather than sorting a batch.
    /// Pending facts are coordinator-owned; callers cannot mutate the record.
    pub(crate) fn wakeup(&mut self, pending: Vec<Fact>) {
        self.wakeup_with_diagnostics(pending, None);
    }
    pub(super) fn wakeup_with_diagnostics(
        &mut self,
        mut pending: Vec<Fact>,
        diagnostics: Option<&tokio::sync::mpsc::Sender<TransportDiagnostic>>,
    ) {
        // Visible infrastructure conditions are recorder duties. Supply them
        // before ordering so all prerequisites, including extraction NotRead,
        // are checked against this delivery, never a future wakeup.
        let infrastructure: Vec<_> = pending
            .iter()
            .filter(|f| f.infrastructure())
            .map(|fact| {
                let kind = match fact {
                    Fact::NotStarted { .. } => InfrastructureKind::NotStarted,
                    Fact::RootExited { .. } => InfrastructureKind::UnknownTermination,
                    Fact::CleanupResult { .. } => InfrastructureKind::CleanupIncomplete,
                    _ => unreachable!(),
                };
                Fact::Infrastructure {
                    detail: InfrastructureDetail::new(kind, &format!("{fact:?}")),
                    suppressed: 0,
                }
            })
            .collect();
        pending.extend(infrastructure);
        let ordered = super::order::order_wakeup_with_diagnostics(
            &self.events,
            pending,
            self.checker_profile,
            &mut |diagnostic| {
                if let Some(sender) = diagnostics {
                    let _ = sender.try_send(diagnostic);
                }
            },
        )
        .expect("valid session delivery prerequisites");
        for mut fact in ordered {
            match &mut fact {
                Fact::CancelRequested if self.cancelled() => continue,
                Fact::Infrastructure { suppressed, .. } if self.infrastructure() => {
                    if let Some(Event {
                        fact:
                            Fact::Infrastructure {
                                suppressed: old, ..
                            },
                        ..
                    }) = self
                        .events
                        .iter_mut()
                        .find(|e| matches!(e.fact, Fact::Infrastructure { .. }))
                    {
                        *old = old.saturating_add(1).saturating_add(*suppressed);
                    }
                    continue;
                }
                Fact::RootExited {
                    role,
                    provenance: Provenance::Stopped(seq),
                    ..
                } => {
                    *seq = self.stop(*role).expect("eligible stop");
                }
                _ => {}
            }
            assert!(
                self.events.len() < 17,
                "internal_policy_error: session record bound"
            );
            let decision_pos = match &fact {
                Fact::ValidationDone { role, .. } => self
                    .events
                    .iter()
                    .find_map(|e| {
                        matches!(e.fact, Fact::RootExited { role: r, .. } if r == *role)
                            .then_some(e.obs_seq)
                    })
                    .expect("validation after exit"),
                Fact::AuthorityComplete { .. } => {
                    self.events
                        .last()
                        .expect("authority after validation")
                        .decision_pos
                }
                _ => self.events.len() as u64,
            };
            self.observed.push(std::time::Instant::now());
            self.events.push(Event {
                obs_seq: self.events.len() as u64,
                decision_pos,
                fact,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::supervisor::UnverifiedReason;
    fn infrastructure() -> Fact {
        Fact::Infrastructure {
            detail: InfrastructureDetail::new(InfrastructureKind::Supervisor, "failure"),
            suppressed: 0,
        }
    }
    #[test]
    fn extraction_requires_infrastructure_in_this_or_an_earlier_delivery() {
        let mut record = SessionRecord::default();
        record.wakeup(vec![Fact::Started { role: Role::I }]);
        record.wakeup(vec![
            Fact::RootExited {
                role: Role::I,
                status: Termination::Exited { code: 0 },
                provenance: Provenance::Natural,
                memory_limit: false,
                cpu_limit: None,
            },
            Fact::CleanupResult {
                role: Role::I,
                cleanup: Cleanup::Confirmed,
            },
        ]);
        let before = record.events.clone();
        let validation = Fact::ValidationDone {
            role: Role::I,
            outcome: ValidationResult::NotRead,
        };
        assert_eq!(
            super::super::order_wakeup(
                &before,
                vec![validation.clone()],
                crate::report::JudgeProfile::Testlib
            ),
            Err("infrastructure_required")
        );
        let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            record.wakeup(vec![validation.clone()])
        }));
        assert!(refused.is_err());
        assert_eq!(record.events, before, "refusal must be atomic");
        record.wakeup(vec![infrastructure()]);
        record.wakeup(vec![validation]);
        assert!(matches!(
            record.events.last().unwrap().fact,
            Fact::ValidationDone {
                outcome: ValidationResult::NotRead,
                ..
            }
        ));
    }

    #[test]
    fn extraction_delivery_permutations_use_the_pure_order() {
        fn permutations(facts: Vec<Fact>) -> Vec<Vec<Fact>> {
            if facts.is_empty() {
                return vec![Vec::new()];
            }
            let mut result = Vec::new();
            for index in 0..facts.len() {
                let mut rest = facts.clone();
                let first = rest.remove(index);
                for mut tail in permutations(rest) {
                    tail.insert(0, first.clone());
                    result.push(tail);
                }
            }
            result
        }
        let delivery = vec![
            Fact::RootExited {
                role: Role::I,
                status: Termination::Exited { code: 0 },
                provenance: Provenance::Natural,
                memory_limit: false,
                cpu_limit: None,
            },
            Fact::CleanupResult {
                role: Role::I,
                cleanup: Cleanup::Confirmed,
            },
            Fact::ValidationDone {
                role: Role::I,
                outcome: ValidationResult::NotRead,
            },
            Fact::Infrastructure {
                detail: InfrastructureDetail::new(
                    InfrastructureKind::JudgeExtraction,
                    "extraction",
                ),
                suppressed: 0,
            },
        ];
        for delivery in permutations(delivery) {
            let mut record = SessionRecord::default();
            record.wakeup(vec![Fact::Started { role: Role::I }]);
            let ordered = super::super::order_wakeup(
                record.events(),
                delivery.clone(),
                crate::report::JudgeProfile::Testlib,
            )
            .unwrap();
            record.wakeup(delivery);
            assert_eq!(
                record.events()[1..]
                    .iter()
                    .map(|e| e.fact.clone())
                    .collect::<Vec<_>>(),
                ordered
            );
            assert_eq!(record.events()[3].decision_pos, 1);
        }
    }

    #[test]
    fn simple_checker_crash_is_not_an_extraction_failure() {
        let mut record = SessionRecord {
            checker_profile: crate::report::JudgeProfile::Simple,
            ..SessionRecord::default()
        };
        record.wakeup(vec![
            Fact::Started { role: Role::S },
            Fact::Started { role: Role::I },
        ]);
        record.wakeup(vec![
            Fact::RootExited {
                role: Role::S,
                status: Termination::Exited { code: 0 },
                provenance: Provenance::Natural,
                memory_limit: false,
                cpu_limit: None,
            },
            Fact::RootExited {
                role: Role::I,
                status: Termination::Exited { code: 0 },
                provenance: Provenance::Natural,
                memory_limit: false,
                cpu_limit: None,
            },
            Fact::CleanupResult {
                role: Role::S,
                cleanup: Cleanup::Confirmed,
            },
            Fact::CleanupResult {
                role: Role::I,
                cleanup: Cleanup::Confirmed,
            },
            Fact::ValidationDone {
                role: Role::I,
                outcome: ValidationResult::Ok(AuthorityResult::Passed),
            },
        ]);
        record.wakeup(vec![Fact::Started {
            role: Role::Checker,
        }]);
        record.wakeup(vec![
            Fact::RootExited {
                role: Role::Checker,
                status: Termination::Exited { code: 2 },
                provenance: Provenance::Natural,
                memory_limit: false,
                cpu_limit: None,
            },
            Fact::CleanupResult {
                role: Role::Checker,
                cleanup: Cleanup::Confirmed,
            },
            Fact::ValidationDone {
                role: Role::Checker,
                outcome: ValidationResult::NotRead,
            },
        ]);
        assert!(!record.infrastructure());
    }
    #[test]
    fn selection_rechecks_prerequisites_and_coalesces_stops() {
        let mut record = SessionRecord::default();
        let (diagnostics, mut received) = tokio::sync::mpsc::channel(1);
        record.wakeup_with_diagnostics(
            vec![
                Fact::StopRequested {
                    role: Role::I,
                    cause: StopCause::Teardown(Teardown::Cancel),
                },
                Fact::StopRequested {
                    role: Role::S,
                    cause: StopCause::OwnLimit(OwnLimit::DialogueOutput),
                },
                Fact::StopRequested {
                    role: Role::S,
                    cause: StopCause::OwnLimit(OwnLimit::Wall),
                },
                Fact::Started { role: Role::I },
                Fact::Started { role: Role::S },
                Fact::CancelRequested,
                infrastructure(),
            ],
            Some(&diagnostics),
        );
        assert_eq!(
            received.try_recv().unwrap(),
            TransportDiagnostic {
                role: Role::S,
                cause: StopCause::OwnLimit(OwnLimit::DialogueOutput)
            }
        );
        assert!(matches!(
            record.events[0].fact,
            Fact::Started { role: Role::S }
        ));
        assert!(matches!(
            record.events[1].fact,
            Fact::Started { role: Role::I }
        ));
        assert!(matches!(
            record.events[3].fact,
            Fact::StopRequested {
                role: Role::S,
                cause: StopCause::OwnLimit(OwnLimit::Wall)
            }
        ));
        assert!(matches!(record.events[2].fact, Fact::CancelRequested));
        assert!(matches!(
            record.events[4].fact,
            Fact::StopRequested {
                role: Role::I,
                cause: StopCause::Teardown(Teardown::Cancel)
            }
        ));
        for (seq, event) in record.events.iter().enumerate() {
            assert_eq!(event.obs_seq, seq as u64);
        }
        assert_eq!(
            record
                .events
                .iter()
                .filter(|e| matches!(e.fact, Fact::StopRequested { role: Role::S, .. }))
                .count(),
            1
        );
    }
    #[test]
    fn exit_precedes_timer_and_cleanup_becomes_eligible_immediately() {
        let mut record = SessionRecord::default();
        record.wakeup(vec![
            Fact::Started { role: Role::S },
            Fact::Started { role: Role::I },
        ]);
        record.wakeup(vec![
            Fact::StopRequested {
                role: Role::S,
                cause: StopCause::OwnLimit(OwnLimit::Wall),
            },
            Fact::StopRequested {
                role: Role::I,
                cause: StopCause::OwnLimit(OwnLimit::Wall),
            },
            Fact::CleanupResult {
                role: Role::I,
                cleanup: Cleanup::Confirmed,
            },
            Fact::RootExited {
                role: Role::I,
                status: Termination::Exited { code: 0 },
                provenance: Provenance::Natural,
                memory_limit: false,
                cpu_limit: None,
            },
        ]);
        assert!(matches!(
            record.events[2].fact,
            Fact::RootExited { role: Role::I, .. }
        ));
        assert!(matches!(
            record.events[3].fact,
            Fact::CleanupResult { role: Role::I, .. }
        ));
        assert!(matches!(
            record.events[4].fact,
            Fact::StopRequested { role: Role::S, .. }
        ));
        assert_eq!(record.events.len(), 5);
    }
    #[test]
    fn teardown_waits_for_infrastructure_and_stopped_exit_waits_for_stop() {
        let mut record = SessionRecord::default();
        record.wakeup(vec![Fact::Started { role: Role::S }]);
        record.wakeup(vec![
            Fact::RootExited {
                role: Role::S,
                status: Termination::Unknown,
                provenance: Provenance::Stopped(0),
                memory_limit: false,
                cpu_limit: None,
            },
            Fact::StopRequested {
                role: Role::S,
                cause: StopCause::Teardown(Teardown::Infrastructure),
            },
            infrastructure(),
            Fact::CleanupResult {
                role: Role::S,
                cleanup: Cleanup::Incomplete {
                    survivors: u32::MAX,
                },
            },
        ]);
        assert!(matches!(
            record.events[1].fact,
            Fact::Infrastructure { suppressed: 2, .. }
        ));
        assert!(matches!(record.events[2].fact, Fact::StopRequested { .. }));
        assert!(matches!(
            record.events[3].fact,
            Fact::RootExited {
                provenance: Provenance::Stopped(2),
                ..
            }
        ));
        record.wakeup(vec![Fact::Infrastructure {
            detail: InfrastructureDetail::new(InfrastructureKind::Supervisor, "later"),
            suppressed: u32::MAX,
        }]);
        assert!(matches!(
            record.events[1].fact,
            Fact::Infrastructure {
                suppressed: u32::MAX,
                ..
            }
        ));
    }
    #[test]
    fn validation_and_authority_positions_are_attributed_to_judge_exit() {
        let mut record = SessionRecord::default();
        record.wakeup(vec![Fact::Started { role: Role::I }]);
        record.wakeup(vec![Fact::RootExited {
            role: Role::I,
            status: Termination::Exited { code: 0 },
            provenance: Provenance::Natural,
            memory_limit: false,
            cpu_limit: None,
        }]);
        record.wakeup(vec![Fact::CleanupResult {
            role: Role::I,
            cleanup: Cleanup::Confirmed,
        }]);
        record.wakeup(vec![
            Fact::AuthorityComplete {
                result: AuthorityResult::Passed,
            },
            Fact::ValidationDone {
                role: Role::I,
                outcome: ValidationResult::Ok(AuthorityResult::Passed),
            },
        ]);
        assert_eq!(record.events[3].decision_pos, 1);
        assert_eq!(record.events[4].decision_pos, 1);
        for event in &record.events[..3] {
            assert_eq!(event.decision_pos, event.obs_seq);
        }
    }
    #[test]
    fn largest_variants_and_record_fit_json_bound() {
        let text = BoundedText::new(&"\u{0}\n\"\\🦀".repeat(1000));
        assert!(text.truncated);
        assert!(serde_json::to_string(&text.text).unwrap().len() - 2 <= 256);
        // All variant payload alternatives, including integer and reason extremes.
        let mut facts = vec![
            Fact::Started { role: Role::I },
            Fact::CancelRequested,
            Fact::CheckerSkipped {
                reason: CheckerSkipReason::NotEligible,
            },
            Fact::ValidationDone {
                role: Role::Checker,
                outcome: ValidationResult::Ok(AuthorityResult::Scored {
                    raw: crate::report::Score::parse("999999999.999999999").unwrap(),
                    scale: crate::report::Score::parse("1000000000").unwrap(),
                }),
            },
            Fact::AuthorityComplete {
                result: AuthorityResult::Failed {
                    kind: crate::report::JudgeFail::PresentationError,
                },
            },
            Fact::Infrastructure {
                detail: InfrastructureDetail {
                    kind: InfrastructureKind::UnknownTermination,
                    text: text.clone(),
                },
                suppressed: u32::MAX,
            },
        ];
        for kind in [
            StartFailureKind::Unsupported,
            StartFailureKind::CancelledBeforeStart,
            StartFailureKind::Worker,
            StartFailureKind::CleanupCapacity,
            StartFailureKind::UnsupportedLimit,
            StartFailureKind::InvalidLimit,
            StartFailureKind::Limit,
            StartFailureKind::CreateFailed,
            StartFailureKind::Setup,
            StartFailureKind::RetentionBudget,
            StartFailureKind::SpecTooLarge,
        ] {
            facts.push(Fact::NotStarted {
                role: Role::I,
                reason: StartFailure {
                    kind,
                    code: i32::MIN,
                    text: text.clone(),
                },
            });
        }
        for cause in [
            StopCause::OwnLimit(OwnLimit::Wall),
            StopCause::OwnLimit(OwnLimit::DialogueOutput),
            StopCause::OwnLimit(OwnLimit::Memory),
            StopCause::PeerAllowanceExpired,
            StopCause::SessionLimit,
            StopCause::Idle,
            StopCause::Teardown(Teardown::Cancel),
            StopCause::Teardown(Teardown::Infrastructure),
        ] {
            facts.push(Fact::StopRequested {
                role: Role::I,
                cause,
            });
        }
        for status in [
            Termination::Exited { code: i64::MIN },
            Termination::Signalled {
                signal: i32::MIN,
                core_dumped: false,
            },
            Termination::Unknown,
        ] {
            for provenance in [Provenance::Natural, Provenance::Stopped(u64::MAX)] {
                facts.push(Fact::RootExited {
                    role: Role::I,
                    status,
                    provenance,
                    memory_limit: false,
                    cpu_limit: None,
                });
            }
        }
        let reasons = [
            UnverifiedReason::NamespaceUnknown,
            UnverifiedReason::ProcFiltered,
            UnverifiedReason::ProcUnavailable,
            UnverifiedReason::ScanFailed,
            UnverifiedReason::RootNotObserved,
            UnverifiedReason::ObserverFailed,
            UnverifiedReason::Malformed,
            UnverifiedReason::ScanIncomplete,
            UnverifiedReason::ReapDeadline,
        ];
        let mut cleanups = vec![
            Cleanup::Confirmed,
            Cleanup::Incomplete {
                survivors: u32::MAX,
            },
        ];
        cleanups.extend(reasons.map(|reason| Cleanup::Unverified { reason }));
        for cleanup in cleanups {
            facts.push(Fact::CleanupResult {
                role: Role::I,
                cleanup,
            });
        }
        let mut largest = 0;
        for fact in facts {
            let event = Event {
                obs_seq: u64::MAX,
                decision_pos: u64::MAX,
                fact,
            };
            let json = event.to_json();
            let _: serde_json::Value = serde_json::from_str(&json).unwrap();
            let text_len = match &event.fact {
                Fact::NotStarted { reason, .. } => {
                    serde_json::to_string(&reason.text.text).unwrap().len() - 2
                }
                Fact::Infrastructure { detail, .. } => {
                    serde_json::to_string(&detail.text.text).unwrap().len() - 2
                }
                _ => 0,
            };
            assert!(json.len() - text_len <= 512, "{json}");
            largest = largest.max(json.len());
        }
        assert!(17 * (largest + 1) + 2 <= 16 * 1024);
        let record = SessionRecord {
            observed: Vec::new(),
            checker_profile: crate::report::JudgeProfile::Testlib,
            events: (0..17)
                .map(|seq| Event {
                    obs_seq: seq,
                    decision_pos: seq,
                    fact: Fact::Infrastructure {
                        detail: InfrastructureDetail {
                            kind: InfrastructureKind::UnknownTermination,
                            text: text.clone(),
                        },
                        suppressed: u32::MAX,
                    },
                })
                .collect(),
        };
        assert!(record.to_json().len() <= 13_074);
        assert!(record.to_json().len() <= 16 * 1024);
        let _: serde_json::Value = serde_json::from_str(&record.to_json()).unwrap();
        assert_eq!(SessionRecord::default().events.capacity(), 32);
    }
}
