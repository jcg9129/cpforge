//! Resolve occurrences before testing transcript eligibility. Repeated test
//! ids and collisions between test and run ids must never select by accident.
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidateSession {
    pub test: String,
    pub run: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionError {
    pub runs: Vec<String>,
    pub unadmitted: usize,
}
impl fmt::Display for SelectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.runs.is_empty() && self.unadmitted == 0 {
            f.write_str("no retained failed session matches the transcript selector")
        } else {
            write!(
                f,
                "ambiguous transcript selector; select a solution run: {}",
                self.runs.join(", ")
            )?;
            if self.unadmitted != 0 {
                write!(
                    f,
                    "; {} session occurrence(s) have no admitted solution run",
                    self.unadmitted
                )?;
            }
            Ok(())
        }
    }
}
impl std::error::Error for SelectionError {}

/// `sessions` includes every candidate session occurrence for the relevant
/// source job. The caller applies failed-test and transcript eligibility to
/// the selected occurrence only after this resolution succeeds.
pub fn select_occurrence(
    sessions: &[CandidateSession],
    suffix: &str,
) -> Result<usize, SelectionError> {
    let matches: Vec<_> = sessions
        .iter()
        .enumerate()
        .filter(|(_, session)| session.test == suffix || session.run.as_deref() == Some(suffix))
        .collect();
    match matches.as_slice() {
        [(index, _)] => Ok(*index),
        _ => Err(SelectionError {
            unadmitted: matches
                .iter()
                .filter(|(_, session)| session.run.is_none())
                .count(),
            runs: matches
                .into_iter()
                .filter_map(|(_, session)| session.run.clone())
                .collect(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn occurrence(test: &str, run: &str) -> CandidateSession {
        CandidateSession {
            test: test.into(),
            run: Some(run.into()),
        }
    }
    #[test]
    fn resolves_unique_tests_explicit_runs_and_same_occurrence_collision() {
        let sessions = [occurrence("a", "r00000"), occurrence("r00001", "r00001")];
        assert_eq!(select_occurrence(&sessions, "a"), Ok(0));
        assert_eq!(select_occurrence(&sessions, "r00000"), Ok(0));
        assert_eq!(select_occurrence(&sessions, "r00001"), Ok(1));
        assert!(
            select_occurrence(&sessions, "missing")
                .unwrap_err()
                .runs
                .is_empty()
        );
    }
    #[test]
    fn repeated_ids_count_all_occurrences_before_any_eligibility_filter() {
        let sessions = [occurrence("a", "r00000"), occurrence("a", "r00002")];
        assert_eq!(
            select_occurrence(&sessions, "a").unwrap_err().runs,
            ["r00000", "r00002"]
        );
        assert_eq!(select_occurrence(&sessions, "r00000"), Ok(0));
        assert_eq!(select_occurrence(&sessions, "r00002"), Ok(1));
    }
    #[test]
    fn suffix_collision_across_different_sessions_names_all_solution_runs() {
        let sessions = [occurrence("r00002", "r00000"), occurrence("b", "r00002")];
        let error = select_occurrence(&sessions, "r00002").unwrap_err();
        assert_eq!(error.runs, ["r00000", "r00002"]);
        assert!(error.to_string().contains("r00000, r00002"));
    }
    #[test]
    fn unadmitted_occurrences_participate_without_inventing_a_run_id() {
        let sessions = [
            CandidateSession {
                test: "a".into(),
                run: None,
            },
            occurrence("a", "r00002"),
            occurrence("b", "r00004"),
        ];
        let error = select_occurrence(&sessions, "a").unwrap_err();
        assert_eq!(error.runs, ["r00002"]);
        assert_eq!(error.unadmitted, 1);
        assert_eq!(select_occurrence(&sessions, "r00002"), Ok(1));
        assert_eq!(select_occurrence(&sessions, "b"), Ok(2));
        assert_eq!(select_occurrence(&sessions[..1], "a"), Ok(0));
    }
}
