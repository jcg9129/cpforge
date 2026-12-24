//! Persistent-session restrictions, checked before target or job admission.
use super::{Error, JobKind};

pub(super) fn validate(
    kind: JobKind,
    jobs: u8,
    transcript_playback: bool,
    interactor_playback: bool,
    for_each_test: bool,
) -> Result<(), Error> {
    if jobs > 1 {
        return Err(crate::cli::usage_error(
            clap::error::ErrorKind::ArgumentConflict,
            "--jobs greater than 1 is unavailable for persistent sessions",
        )
        .into());
    }
    if kind == JobKind::Stress {
        return Err(Error::Config(
            "cpf stress is unavailable for persistent sessions".into(),
        ));
    }
    if kind == JobKind::Cmd && for_each_test {
        return Err(Error::Config(
            "cmd with for_each_test is unavailable for persistent sessions".into(),
        ));
    }
    if transcript_playback && !interactor_playback {
        return Err(Error::Config(
            "solution playback is unavailable for persistent sessions: a case depends on earlier cases"
                .into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::FailureClass;

    #[test]
    fn persistent_restrictions_are_pre_admission_errors() {
        for (kind, playback, each, message) in [
            (JobKind::Stress, false, false, "cpf stress"),
            (JobKind::Stress, true, false, "cpf stress"),
            (JobKind::Cmd, false, true, "for_each_test"),
            (
                JobKind::Test,
                true,
                false,
                "solution playback is unavailable for persistent sessions: a case depends on earlier cases",
            ),
        ] {
            let error = validate(kind, 1, playback, false, each).unwrap_err();
            assert_eq!(error.class(), FailureClass::Config);
            assert!(error.to_string().contains(message), "{error}");
        }
        for jobs in [2, 3, 4] {
            let error = validate(JobKind::Test, jobs, false, false, false).unwrap_err();
            assert_eq!(error.class(), FailureClass::Usage);
            assert!(error.to_string().contains("--jobs"));
        }
    }

    #[test]
    fn fresh_interactor_playback_and_commands_without_test_loops_are_eligible() {
        assert!(validate(JobKind::Test, 1, true, true, false).is_ok());
        assert!(validate(JobKind::Test, 1, false, false, false).is_ok());
        assert!(validate(JobKind::Cmd, 1, false, false, false).is_ok());
        assert!(validate(JobKind::Build, 1, false, false, false).is_ok());
    }
}
