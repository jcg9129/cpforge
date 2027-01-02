//! Supervisor support for a solution shared by several interactors.
//!
//! Budget planning is portable and read-only. The Unix transport retains S's
//! endpoints across case boundaries. The Unix driver owns the shared root and
//! per-case roots; the engine supplies judge results before further admission.
use std::fmt;

mod lifecycle;
pub use lifecycle::{CaseDisposition, CaseState, Coordinator, EndReason, State, TransitionError};

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod transport;

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod driver;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use driver::{CaseExecution, Driver, Outcome, PreparationError, SessionCase, Spec};

const DIALOGUE_CAP: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaseBudget {
    pub wall_us: u64,
    /// Independent helper deadline when judge time changes the solution budget.
    pub interactor_wall_us: Option<u64>,
    /// An absent limit makes the whole session's CPU budget unlimited.
    pub cpu_seconds: Option<u64>,
    pub stdout_bytes: u64,
    pub stderr_bytes: u64,
}

impl CaseBudget {
    pub fn interactor_wall_us(self, allowance_us: u64) -> Option<u64> {
        self.interactor_wall_us
            .or_else(|| self.wall_us.checked_add(allowance_us))
    }
    fn session_wall_us(self, allowance_us: u64) -> Result<u64, BudgetOverflow> {
        self.interactor_wall_us(allowance_us)
            .map(|wall| wall.max(self.wall_us))
            .ok_or(BudgetOverflow)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budgets {
    pub cases: u64,
    pub session_us: u64,
    pub cpu_seconds: Option<u64>,
    pub stdout_bytes: u64,
    pub stderr_bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BudgetOverflow;

impl fmt::Display for BudgetOverflow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("persistent session limits overflow; select fewer cases or lower the limits")
    }
}
impl std::error::Error for BudgetOverflow {}

impl Budgets {
    /// Constant-space planning before the selected test count has been capped.
    pub fn repeated(
        case: CaseBudget,
        cases: usize,
        interactor_allowance_us: u64,
    ) -> Result<Self, BudgetOverflow> {
        let cases = u64::try_from(cases).map_err(|_| BudgetOverflow)?;
        if cases == 0 {
            return Self::checked([], interactor_allowance_us);
        }
        let walls = case
            .session_wall_us(interactor_allowance_us)?
            .checked_mul(cases)
            .ok_or(BudgetOverflow)?;
        Ok(Self {
            cases,
            session_us: walls.checked_add(1_000_000).ok_or(BudgetOverflow)?,
            cpu_seconds: case
                .cpu_seconds
                .map(|n| n.checked_mul(cases).ok_or(BudgetOverflow))
                .transpose()?,
            stdout_bytes: case
                .stdout_bytes
                .checked_mul(cases)
                .ok_or(BudgetOverflow)?
                .min(DIALOGUE_CAP),
            stderr_bytes: case
                .stderr_bytes
                .checked_mul(cases)
                .ok_or(BudgetOverflow)?
                .min(DIALOGUE_CAP),
        })
    }

    /// Σ max(S deadline, I deadline) + 1 s. By default I gets S + allowance.
    /// No intermediate
    /// saturation is permitted, including when a capture cap will be clamped.
    /// Empty membership has no solution to start and only the fixed allowance.
    pub fn checked(
        cases: impl IntoIterator<Item = CaseBudget>,
        interactor_allowance_us: u64,
    ) -> Result<Self, BudgetOverflow> {
        let mut result = Self {
            cases: 0,
            session_us: 1_000_000,
            cpu_seconds: Some(0),
            stdout_bytes: 0,
            stderr_bytes: 0,
        };
        // Keep the sums unclamped until all checked arithmetic has completed.
        for case in cases {
            result.cases = result.cases.checked_add(1).ok_or(BudgetOverflow)?;
            result.session_us = result
                .session_us
                .checked_add(case.session_wall_us(interactor_allowance_us)?)
                .ok_or(BudgetOverflow)?;
            result.cpu_seconds = match (result.cpu_seconds, case.cpu_seconds) {
                (Some(total), Some(seconds)) => {
                    Some(total.checked_add(seconds).ok_or(BudgetOverflow)?)
                }
                _ => None,
            };
            result.stdout_bytes = result
                .stdout_bytes
                .checked_add(case.stdout_bytes)
                .ok_or(BudgetOverflow)?;
            result.stderr_bytes = result
                .stderr_bytes
                .checked_add(case.stderr_bytes)
                .ok_or(BudgetOverflow)?;
        }
        result.stdout_bytes = result.stdout_bytes.min(DIALOGUE_CAP);
        result.stderr_bytes = result.stderr_bytes.min(DIALOGUE_CAP);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CASE: CaseBudget = CaseBudget {
        interactor_wall_us: None,
        wall_us: 2_000_000,
        cpu_seconds: Some(2),
        stdout_bytes: 32 * 1024 * 1024,
        stderr_bytes: 1024 * 1024,
    };

    #[test]
    fn shared_solution_budgets_include_each_deadline_and_allowance() {
        assert_eq!(
            Budgets::checked([CASE; 3], 500_000).unwrap(),
            Budgets {
                cases: 3,
                session_us: 8_500_000,
                cpu_seconds: Some(6),
                stdout_bytes: DIALOGUE_CAP,
                stderr_bytes: 3 * 1024 * 1024,
            }
        );
        let shorter = Budgets::checked([CASE], 500_000).unwrap();
        assert_eq!(shorter.session_us, 3_500_000);
        assert_eq!(shorter.cpu_seconds, Some(2));
        assert_eq!(shorter.stdout_bytes, CASE.stdout_bytes);
    }

    #[test]
    fn judge_time_preserves_independent_interactor_deadlines_and_covers_both_roots() {
        for (solution, helper, session) in [
            (1_000_000, 6_000_000, 19_000_000),
            (8_000_000, 6_000_000, 25_000_000),
        ] {
            let case = CaseBudget {
                wall_us: solution,
                interactor_wall_us: Some(helper),
                ..CASE
            };
            assert_eq!(case.interactor_wall_us(1_000_000), Some(helper));
            let budget = Budgets::repeated(case, 3, 1_000_000).unwrap();
            assert_eq!(budget.session_us, session);
            assert_eq!(budget, Budgets::checked([case; 3], 1_000_000).unwrap());
        }
    }

    #[test]
    fn heterogeneous_deadlines_sum_and_missing_cpu_limit_stays_unlimited() {
        let other = CaseBudget {
            wall_us: 3_000_000,
            cpu_seconds: None,
            ..CASE
        };
        for cases in [[CASE, other, CASE], [other, CASE, CASE]] {
            let budget = Budgets::checked(cases, 1_000_000).unwrap();
            assert_eq!(budget.session_us, 11_000_000);
            assert_eq!(budget.cpu_seconds, None);
        }
    }

    #[test]
    fn overflows_refuse_instead_of_wrapping_or_hiding_behind_capture_clamping() {
        for cases in [
            vec![CaseBudget {
                wall_us: u64::MAX,
                ..CASE
            }],
            vec![
                CaseBudget {
                    cpu_seconds: Some(u64::MAX),
                    ..CASE
                },
                CASE,
            ],
            vec![
                CaseBudget {
                    stdout_bytes: u64::MAX,
                    ..CASE
                },
                CASE,
            ],
            vec![
                CaseBudget {
                    stderr_bytes: u64::MAX,
                    ..CASE
                },
                CASE,
            ],
        ] {
            assert_eq!(Budgets::checked(cases, 1), Err(BudgetOverflow));
        }
        assert_eq!(Budgets::checked([CASE], u64::MAX), Err(BudgetOverflow));
        let maximal = CaseBudget {
            wall_us: u64::MAX - 1_000_001,
            ..CASE
        };
        assert_eq!(Budgets::checked([maximal], 1).unwrap().session_us, u64::MAX);
    }

    #[test]
    fn repeated_plan_matches_individual_cases_and_refuses_unbounded_counts() {
        for count in [0, 1, 3, 1000] {
            assert_eq!(
                Budgets::repeated(CASE, count, 500_000),
                Budgets::checked(std::iter::repeat_n(CASE, count), 500_000),
            );
        }
        assert_eq!(
            Budgets::repeated(
                CaseBudget {
                    stdout_bytes: u64::MAX,
                    ..CASE
                },
                usize::MAX,
                1
            ),
            Err(BudgetOverflow)
        );
        assert_eq!(Budgets::repeated(CASE, 1, u64::MAX), Err(BudgetOverflow));
    }
}
