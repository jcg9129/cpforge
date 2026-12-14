//! Bounded ascending size search, independent of execution shape.
use std::time::Duration;

use super::{BatchDecision, FailureId, IterationClass};

#[derive(Clone, Copy, Debug)]
pub struct ShrinkBudget {
    pub attempts: u32,
    pub time: Duration,
    pub extra_seeds: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ShrinkTuple {
    pub seed: u64,
    pub size: u64,
    pub bytes: u64,
}

#[derive(Clone, Debug)]
pub struct ShrinkReport {
    pub attempts: u32,
    pub budget: ShrinkBudget,
    pub from: ShrinkTuple,
    pub to: ShrinkTuple,
    pub stop: &'static str,
    pub elapsed: Duration,
    pub original: FailureId,
    pub best_attempt: Option<u32>,
    pub original_path: std::path::PathBuf,
    pub original_binaries: super::Binaries,
    pub publication: super::SaveOutcome,
    pub publication_path: std::path::PathBuf,
    pub publication_binaries: super::Binaries,
}

/// A size appears once per phase; no multiplication can overflow a u64.
#[derive(Debug)]
struct Sizes {
    min: u64,
    max: u64,
    current: Option<u64>,
    previous: Option<u64>,
    refinement: Option<std::vec::IntoIter<u64>>,
}

impl Sizes {
    fn new(min: u64, max: u64) -> Self {
        Self {
            min,
            max,
            current: (min < max).then_some(min),
            previous: None,
            refinement: None,
        }
    }

    fn finish_size(&mut self, matched: bool, all_passed: bool) {
        let Some(size) = self.current else {
            return;
        };
        if let Some(refinement) = &mut self.refinement {
            self.current = if matched { None } else { refinement.next() };
        } else if matched {
            let candidates =
                self.previous
                    .filter(|_| size > self.min)
                    .map_or_else(Vec::new, |previous| {
                        let mut values = Vec::with_capacity(8);
                        for i in 1..=8u64 {
                            let next = previous
                                + ((u128::from(i) * u128::from(size - previous)) / 9) as u64;
                            if next > previous && next < size && values.last() != Some(&next) {
                                values.push(next);
                            }
                        }
                        values
                    });
            let mut refinement = candidates.into_iter();
            self.current = refinement.next();
            self.refinement = Some(refinement);
        } else {
            let limit = self.max - 1;
            let next = if size > limit / 2 { limit } else { size * 2 };
            self.previous = all_passed.then_some(size);
            self.current = (next > size && next < self.max).then_some(next);
        }
    }
}

#[derive(Debug)]
pub(crate) struct ShrinkSearch {
    pub report: ShrinkReport,
    pub started: Duration,
    verdict: &'static str,
    sizes: Sizes,
    seed_index: u32,
    all_passed: bool,
}

impl ShrinkSearch {
    pub fn new(
        min: u64,
        original: ShrinkTuple,
        id: FailureId,
        verdict: &'static str,
        budget: ShrinkBudget,
        started: Duration,
    ) -> Self {
        Self {
            sizes: Sizes::new(min, original.size),
            started,
            verdict,
            seed_index: 0,
            all_passed: true,
            report: ShrinkReport {
                attempts: 0,
                budget,
                from: original,
                to: original,
                stop: "schedule_exhausted",
                elapsed: Duration::ZERO,
                original: id.clone(),
                best_attempt: None,
                original_path: std::path::PathBuf::from("stress")
                    .join("failures")
                    .join(id.to_string()),
                original_binaries: super::Binaries::None,
                publication: super::SaveOutcome::Promoted,
                publication_path: std::path::PathBuf::from("stress")
                    .join("failures")
                    .join(id.to_string()),
                publication_binaries: super::Binaries::None,
            },
        }
    }

    /// Called only before the first role of a new pipeline. Time wins ties.
    pub fn next(
        &mut self,
        now: Duration,
        interrupted: Option<&'static str>,
    ) -> Result<(u32, u64, u64), &'static str> {
        self.report.elapsed = now.saturating_sub(self.started);
        if let Some(stop) = interrupted {
            return Err(stop);
        }
        if self.report.elapsed >= self.report.budget.time {
            return Err("budget");
        }
        if self.report.attempts >= self.report.budget.attempts {
            return Err("attempts");
        }
        let size = self.sizes.current.ok_or("schedule_exhausted")?;
        let seed = if self.seed_index == 0 {
            self.report.from.seed
        } else {
            extra_seed(self.report.from.seed, size, self.seed_index)
        };
        Ok((self.report.attempts, size, seed))
    }

    pub fn admitted(&mut self) {
        self.report.attempts += 1;
    }

    pub fn predicate(&self, decision: BatchDecision) -> bool {
        decision.class == IterationClass::CandidateFailure
            && candidate_verdict(decision) == Some(self.verdict)
    }

    pub fn completed(&mut self, tuple: ShrinkTuple, matched: bool, passed: bool) -> bool {
        let best =
            matched && (tuple.size, tuple.bytes) < (self.report.to.size, self.report.to.bytes);
        if best {
            self.report.to = tuple;
            self.report.best_attempt = Some(self.report.attempts - 1);
            self.report.publication =
                super::SaveOutcome::Staged(super::NotPromotedReason::Unsupported);
            self.report.publication_path = std::path::PathBuf::from("shrink")
                .join(format!("{}.generator", self.report.attempts - 1));
        }
        self.all_passed &= passed;
        if matched || self.seed_index >= self.report.budget.extra_seeds {
            self.sizes.finish_size(matched, self.all_passed);
            self.seed_index = 0;
            self.all_passed = true;
        } else {
            self.seed_index += 1;
        }
        best
    }
}

/// Classification already enforces the effective score threshold. Comparator
/// differences all belong to the same wrong-answer verdict category.
pub(super) fn candidate_verdict(decision: BatchDecision) -> Option<&'static str> {
    if decision.class != IterationClass::CandidateFailure {
        return None;
    }
    Some(match decision.reason {
        "score_below_threshold" => "scored",
        "wrong_answer" | "presentation_error" | "nonzero_exit" | "signal" | "runtime_error"
        | "wall_deadline" | "output_budget" | "memory_limit" | "cpu_time_limit"
        | "session_limit" | "idle" => decision.reason,
        _ => "wrong_answer",
    })
}

fn extra_seed(original: u64, size: u64, index: u32) -> u64 {
    use sha2::{Digest, Sha256};
    // Stress §8.1 with §3.2 framing: domain, NUL, fixed-width LE integers.
    let mut hash = Sha256::new();
    hash.update(b"cpf-shrink-seed-v1\0");
    for value in [original, size, u64::from(index)] {
        hash.update(value.to_le_bytes());
    }
    u64::from_le_bytes(hash.finalize()[..8].try_into().expect("eight bytes"))
}

pub(super) fn remove_best(
    runs: &mut Vec<(std::path::PathBuf, u64)>,
    root: &std::path::Path,
    budget: &crate::storage::budget::JobBudget,
    hooks: &mut dyn super::RetirementHooks,
) -> bool {
    let mut remaining = Vec::new();
    for (path, bytes) in runs.drain(..) {
        let removed = hooks
            .remove(root, &path)
            .is_ok_and(|report| report.errors.is_empty() && report.skipped.is_empty());
        if removed {
            budget.release_retained(bytes).expect("kept run accounting");
        } else {
            remaining.push((path, bytes));
        }
    }
    *runs = remaining;
    runs.is_empty()
}

#[allow(clippy::too_many_arguments)] // One bounded attempt summary, assembled at retirement.
pub(super) fn write_summary(
    context: &crate::jobs::engine::Context<'_>,
    attempt: u32,
    seed: u64,
    size: u64,
    seeds: Option<&crate::report::SessionSeeds>,
    decision: BatchDecision,
    predicate: bool,
    input_bytes: Option<u64>,
    runs: &[super::BatchRunEvidence],
    records: &[super::SettledRun],
) -> Result<AttemptSummary, super::StopReason> {
    use serde_json::json;
    let seed_value = |seed| match seed {
        Some(
            crate::report::SessionSeed::Env { value } | crate::report::SessionSeed::Argv { value },
        ) => json!(value.to_string()),
        _ => serde_json::Value::Null,
    };
    let runs: Vec<_> = runs
        .iter()
        .map(|run| {
            let record = records.iter().find(|record| record.id.role == run.role);
            Ok(json!({
                "role": run.role.token(), "class": run.class.wire_token(),
                "record": record.map(|record| record_reference(&record.record)).transpose()?,
            }))
        })
        .collect::<Result<_, super::StopReason>>()?;
    let summary = json!({
        "schema": 1, "attempt": attempt, "seed": seed.to_string(), "size": size.to_string(),
        "seeds": { "generator": seed.to_string(), "interactor": seed_value(seeds.map(|s| s.interactor)), "solution": seed_value(seeds.map(|s| s.solution)) },
        "class": decision.class.token(), "candidate_verdict": candidate_verdict(decision),
        "predicate": predicate, "input_bytes": input_bytes.map(|n| n.to_string()), "runs": runs,
    });
    let encoded = serde_json::to_vec(&summary).map_err(|_| super::StopReason::Infrastructure)?;
    if encoded.len() > 16 * 1024 || attempt >= 1000 {
        return Err(super::StopReason::Infrastructure);
    }
    let mut stored = AttemptSummary {
        attempt,
        value: summary,
        bytes: 0,
    };
    stored.write(context, &encoded, false)?;
    Ok(stored)
}

/// Only the staged best needs to stay in memory. Clear its references before
/// removing its records, so even a later removal failure cannot leave stale refs.
#[derive(Debug)]
pub(super) struct AttemptSummary {
    attempt: u32,
    value: serde_json::Value,
    bytes: u64,
}

impl AttemptSummary {
    pub(super) fn clear_records(
        &mut self,
        context: &crate::jobs::engine::Context<'_>,
    ) -> Result<(), super::StopReason> {
        for run in self.value["runs"].as_array_mut().expect("summary runs") {
            run["record"] = serde_json::Value::Null;
        }
        let encoded =
            serde_json::to_vec(&self.value).map_err(|_| super::StopReason::Infrastructure)?;
        self.write(context, &encoded, true)
    }

    fn write(
        &mut self,
        context: &crate::jobs::engine::Context<'_>,
        encoded: &[u8],
        replacing: bool,
    ) -> Result<(), super::StopReason> {
        let mut reservation = context
            .budget
            .reserve(encoded.len() as u64)
            .map_err(|_| super::StopReason::AdmissionClosed)?;
        let path = context
            .dir
            .join("shrink")
            .join(format!("{}.json", self.attempt));
        let mut options = std::fs::OpenOptions::new();
        options.write(true);
        if !replacing {
            options.create_new(true);
        }
        let mut file = options
            .open(&path)
            .map_err(|_| super::StopReason::Infrastructure)?;
        if replacing {
            file.set_len(0)
                .map_err(|_| super::StopReason::Infrastructure)?;
            context
                .budget
                .release_retained(self.bytes)
                .map_err(|_| super::StopReason::Infrastructure)?;
            self.bytes = 0;
        }
        let mut written = 0;
        if write_bytes(&mut file, encoded, &mut written).is_err() {
            drop(file);
            if std::fs::remove_file(path).is_err() {
                reservation
                    .commit(written as u64)
                    .map_err(|_| super::StopReason::Infrastructure)?;
                self.bytes = written as u64;
            }
            return Err(super::StopReason::Infrastructure);
        }
        self.bytes = encoded.len() as u64;
        reservation
            .commit(self.bytes)
            .map_err(|_| super::StopReason::Infrastructure)?;
        Ok(())
    }
}

fn record_reference(
    record: &crate::jobs::engine::ArtifactRef,
) -> Result<serde_json::Value, super::StopReason> {
    use std::fmt::Write;
    let path = record
        .path
        .as_ref()
        .ok_or(super::StopReason::Infrastructure)?;
    if record.error.is_some() {
        return Err(super::StopReason::Infrastructure);
    }
    let parts = path
        .components()
        .map(|part| {
            part.as_os_str()
                .to_str()
                .ok_or(super::StopReason::Infrastructure)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let digest = record.digest.map(|digest| {
        let mut text = String::with_capacity(64);
        for byte in digest {
            write!(text, "{byte:02x}").expect("string write");
        }
        text
    });
    Ok(serde_json::json!({"digest": digest, "path": parts.join("/"), "error": null}))
}

fn write_bytes(
    file: &mut std::fs::File,
    encoded: &[u8],
    written: &mut usize,
) -> std::io::Result<()> {
    use std::io::Write;
    while *written < encoded.len() {
        match file.write(&encoded[*written..]) {
            Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
            Ok(bytes) => *written += bytes,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_best_releases_only_confirmed_directory_charges() {
        use std::path::Path;
        use std::sync::Arc;
        struct Removal(bool);
        impl crate::jobs::engine::stress::RetirementHooks for Removal {
            fn remove(
                &mut self,
                _: &Path,
                path: &Path,
            ) -> Result<crate::storage::WalkReport, crate::storage::StorageError> {
                let errors = if self.0 && path.ends_with("4.generator") {
                    vec![(
                        path.to_owned(),
                        std::io::Error::other("injected removal failure"),
                    )]
                } else {
                    Vec::new()
                };
                Ok(crate::storage::WalkReport {
                    errors,
                    ..Default::default()
                })
            }
        }
        let budget = Arc::new(crate::storage::budget::JobBudget::new(100));
        let root = Path::new("job");
        let first = root.join("shrink").join("4.generator");
        let second = root.join("shrink").join("4.candidate");
        budget.reserve(18).unwrap().commit(18).unwrap();
        let mut runs = vec![(first.clone(), 7), (second, 11)];
        let mut hooks = Removal(true);
        assert!(!remove_best(&mut runs, root, &budget, &mut hooks));
        assert_eq!(runs, [(first, 7)]);
        assert_eq!(budget.usage().retained, 7);
        hooks.0 = false;
        assert!(remove_best(&mut runs, root, &budget, &mut hooks));
        assert_eq!(budget.usage().retained, 0);
    }

    fn sizes(min: u64, max: u64) -> Vec<u64> {
        let mut schedule = Sizes::new(min, max);
        let mut seen = Vec::new();
        while let Some(size) = schedule.current {
            seen.push(size);
            schedule.finish_size(false, true);
        }
        seen
    }

    #[test]
    fn doubling_clamps_without_wraparound() {
        assert!(sizes(100, 100).is_empty());
        assert_eq!(sizes(3, 100), [3, 6, 12, 24, 48, 96, 99]);
        assert_eq!(sizes(99, 100), [99]);
        let max = i64::MAX as u64;
        assert_eq!(sizes(max / 2, max), [max / 2, max - 1]);
        let sequence = sizes(1, max);
        assert_eq!(sequence.last(), Some(&(max - 1)));
        assert!(sequence.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(sequence.iter().all(|size| *size < max));
    }

    #[test]
    fn refinement_and_first_match_schedule() {
        let original = ShrinkTuple {
            seed: 7,
            size: 100,
            bytes: 1,
        };
        let id = FailureId::parse("f-0123456789abcdef0123456789abcdef-0-0").unwrap();
        let mut search = ShrinkSearch::new(
            3,
            original,
            id,
            "wrong_answer",
            ShrinkBudget {
                attempts: 100,
                time: Duration::from_secs(30),
                extra_seeds: 8,
            },
            Duration::ZERO,
        );
        let mut visited = Vec::new();
        while let Ok((_, size, _)) = search.next(Duration::ZERO, None) {
            if visited.last() != Some(&size) {
                visited.push(size);
            }
            let matched =
                (size == 96 && search.seed_index == 1) || (size == 64 && search.seed_index == 2);
            search.admitted();
            search.completed(
                ShrinkTuple {
                    seed: 7,
                    size,
                    bytes: size,
                },
                matched,
                !matched,
            );
        }
        assert_eq!(visited, [3, 6, 12, 24, 48, 96, 53, 58, 64]);
        assert_eq!(search.report.attempts, 68);
        let mut schedule = Sizes::new(3, 100);
        for _ in 0..5 {
            schedule.finish_size(false, true);
        }
        schedule.finish_size(true, false);
        let mut refinement = Vec::new();
        while let Some(size) = schedule.current {
            refinement.push(size);
            schedule.finish_size(false, true);
        }
        assert_eq!(refinement, [53, 58, 64, 69, 74, 80, 85, 90]);
    }

    #[test]
    fn time_precedes_attempts_and_schedule() {
        let id = FailureId::parse("f-0123456789abcdef0123456789abcdef-0-0").unwrap();
        let mut search = ShrinkSearch::new(
            1,
            ShrinkTuple {
                seed: 0,
                size: 1,
                bytes: 0,
            },
            id,
            "wrong_answer",
            ShrinkBudget {
                attempts: 1,
                time: Duration::from_secs(1),
                extra_seeds: 0,
            },
            Duration::ZERO,
        );
        search.report.attempts = 1;
        assert_eq!(search.next(Duration::from_secs(1), None), Err("budget"));
        assert_eq!(
            search.next(Duration::from_secs(1), Some("cancelled")),
            Err("cancelled")
        );
    }
    #[test]
    fn only_same_candidate_verdict_matches_and_size_wins_over_bytes() {
        let id = FailureId::parse("f-0123456789abcdef0123456789abcdef-0-0").unwrap();
        let original = ShrinkTuple {
            seed: 7,
            size: 100,
            bytes: 1,
        };
        let mut search = ShrinkSearch::new(
            3,
            original,
            id,
            "wrong_answer",
            ShrinkBudget {
                attempts: 64,
                time: Duration::from_secs(30),
                extra_seeds: 0,
            },
            Duration::ZERO,
        );
        let decision = |class, reason| BatchDecision {
            class,
            role: Some(super::super::BatchRole::Candidate),
            reason,
            invariant: false,
        };
        assert!(search.predicate(decision(IterationClass::CandidateFailure, "token_mismatch")));
        assert!(!search.predicate(decision(
            IterationClass::CandidateFailure,
            "presentation_error"
        )));
        assert!(!search.predicate(decision(IterationClass::CandidateFailure, "nonzero_exit")));
        for class in [
            IterationClass::Passed,
            IterationClass::GeneratorFailure,
            IterationClass::ValidatorFailure,
            IterationClass::OracleFailure,
            IterationClass::JudgeFailure,
            IterationClass::Infrastructure,
            IterationClass::Cancelled,
        ] {
            assert!(!search.predicate(decision(class, "wrong_answer")));
        }
        search.admitted();
        assert!(search.completed(
            ShrinkTuple {
                seed: 7,
                size: 96,
                bytes: 10
            },
            true,
            false
        ));
        search.admitted();
        assert!(search.completed(
            ShrinkTuple {
                seed: 8,
                size: 64,
                bytes: 1000
            },
            true,
            false
        ));
        search.admitted();
        assert!(!search.completed(
            ShrinkTuple {
                seed: 9,
                size: 64,
                bytes: 1000
            },
            true,
            false
        ));
        assert_eq!(search.report.best_attempt, Some(1));
        assert_eq!(search.report.to.seed, 8);
    }

    #[test]
    fn extra_seeds_match_the_contract_vectors() {
        assert_eq!(extra_seed(0, 1, 1), 6149183078962542090);
        assert_eq!(extra_seed(17, 96, 1), 7127281483964224965);
        assert_eq!(extra_seed(17, 96, 2), 463221069292340194);
        assert_eq!(
            extra_seed(u64::MAX, (1 << 63) - 1, 64),
            10433106933380709408
        );
    }

    #[test]
    fn refinement_requires_a_previous_size_that_passed_every_seed() {
        let mut sizes = Sizes::new(3, 100);
        sizes.finish_size(false, false);
        sizes.finish_size(true, false);
        assert!(sizes.current.is_none());
        let mut sizes = Sizes::new(3, 100);
        sizes.finish_size(true, false);
        assert!(sizes.current.is_none());
    }

    #[test]
    fn scored_predicate_uses_the_effective_threshold_and_rejects_other_failures() {
        use super::super::{BatchEvidence, BatchRole, BatchRunEvidence, classify_batch};
        use crate::report::{CheckKind, CheckOutcome, JudgeRole, JudgedCheck, RunClass, Score};
        let id = FailureId::parse("f-0123456789abcdef0123456789abcdef-0-0").unwrap();
        let search = ShrinkSearch::new(
            3,
            ShrinkTuple {
                seed: 7,
                size: 100,
                bytes: 4,
            },
            id,
            "scored",
            ShrinkBudget {
                attempts: 64,
                time: Duration::from_secs(30),
                extra_seeds: 8,
            },
            Duration::ZERO,
        );
        let runs = [
            BatchRole::Generator,
            BatchRole::Brute,
            BatchRole::Candidate,
            BatchRole::Checker,
        ]
        .map(|role| BatchRunEvidence {
            role,
            class: RunClass::ExitedZero,
            stdout_complete: true,
        });
        for (raw, threshold, matches) in [
            ("39", Some("40"), true),
            ("40", Some("40"), false),
            ("99", None, true),
            ("100", None, false),
        ] {
            let check = CheckOutcome {
                kind: CheckKind::Judged {
                    outcome: Box::new(JudgedCheck::Scored {
                        raw: Score::parse(raw).unwrap(),
                        scale: Score::parse("100").unwrap(),
                        role: JudgeRole::Checker,
                    }),
                },
                diagnostic: false,
            };
            let decision = classify_batch(
                &BatchEvidence {
                    from_input: false,
                    runs: &runs,
                    check: Some(&check),
                    validation: None,
                    invalid_answer: false,
                    min_score: threshold.map(|value| Score::parse(value).unwrap()),
                },
                None,
            );
            assert_eq!(search.predicate(decision), matches);
            assert_eq!(candidate_verdict(decision), matches.then_some("scored"));
        }
        for (role, expected) in [
            (BatchRole::Generator, IterationClass::GeneratorFailure),
            (BatchRole::Brute, IterationClass::OracleFailure),
        ] {
            let end = runs.iter().position(|run| run.role == role).unwrap();
            let mut failed = runs[..=end].to_vec();
            failed.last_mut().unwrap().class = RunClass::NonzeroExit { code: 1 };
            let decision = classify_batch(
                &BatchEvidence {
                    from_input: false,
                    runs: &failed,
                    check: None,
                    validation: None,
                    invalid_answer: false,
                    min_score: None,
                },
                None,
            );
            assert_eq!(decision.class, expected);
            assert!(!search.predicate(decision));
        }
        let invalid = [
            BatchRunEvidence {
                role: BatchRole::Generator,
                class: RunClass::ExitedZero,
                stdout_complete: true,
            },
            BatchRunEvidence {
                role: BatchRole::Validator,
                class: RunClass::NonzeroExit { code: 1 },
                stdout_complete: true,
            },
        ];
        let decision = classify_batch(
            &BatchEvidence {
                from_input: false,
                runs: &invalid,
                check: None,
                validation: Some(crate::report::ValidationOutcome::Invalid),
                invalid_answer: false,
                min_score: None,
            },
            None,
        );
        assert_eq!(decision.class, IterationClass::ValidatorFailure);
        assert!(!search.predicate(decision));
        let check = CheckOutcome {
            kind: CheckKind::Judged {
                outcome: Box::new(JudgedCheck::JudgeFailed {
                    class: crate::report::JudgeFailClass::DeclaredFail,
                    role: JudgeRole::Checker,
                    reason: crate::report::JudgeReason::DeclaredFail,
                }),
            },
            diagnostic: false,
        };
        let mut failed_judge = runs;
        failed_judge.last_mut().unwrap().class = RunClass::NonzeroExit { code: 3 };
        let decision = classify_batch(
            &BatchEvidence {
                from_input: false,
                runs: &failed_judge,
                check: Some(&check),
                validation: None,
                invalid_answer: false,
                min_score: None,
            },
            None,
        );
        assert_eq!(decision.class, IterationClass::JudgeFailure);
        assert!(!search.predicate(decision));
    }
}
