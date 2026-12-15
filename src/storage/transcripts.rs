//! Retained transcript selectors. Validation owns the exact bytes before any
//! new job admission, so freezing has no dependency on the original job lease.
use crate::report::{self as r, wire};
use crate::supervisor::session::{self as c, playback::*};
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    Job {
        job: String,
        test: String,
        run: String,
    },
    Failure {
        failure: String,
        run: String,
        seed: u64,
    },
}

#[derive(Debug)]
pub struct Source {
    pub origin: Origin,
    pub transcript: Arc<VerifiedTranscript>,
}
impl Source {
    pub fn freeze(
        &self,
        job: &super::admission::RegisteredJob,
    ) -> Result<PathBuf, super::inputs::InputsError> {
        // Destination budget/I/O errors are not corrupt source metadata.
        self.transcript.freeze(job)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Ineligible(String),
    Workspace(String),
}
impl Error {
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Ineligible(_) => 7,
            Self::Workspace(_) => 8,
        }
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ineligible(message) | Self::Workspace(message) => f.write_str(message),
        }
    }
}
impl std::error::Error for Error {}
impl From<SourceError> for Error {
    fn from(error: SourceError) -> Self {
        match error {
            SourceError::Ineligible(message) => Self::Ineligible(message.into()),
            SourceError::Invalid(message) => Self::Workspace(message),
        }
    }
}
fn ineligible(message: &str) -> Error {
    Error::Ineligible(message.into())
}
fn workspace(message: impl fmt::Display) -> Error {
    Error::Workspace(message.to_string())
}

/// Called only after the ordinary platform boundary. Select among all session
/// occurrences before inspecting the selected session's eligibility.
pub fn load_test(root: &Path, problem: &str, selector: &str) -> Result<Box<Source>, Error> {
    let (job, suffix) = selector
        .split_once('/')
        .ok_or_else(|| ineligible("expected <job>/<test-id> or <job>/<run-id>"))?;
    super::job::JobId::parse(job).map_err(|e| ineligible(&e.to_string()))?;
    crate::names::Identifier::new(suffix.to_owned()).map_err(|e| ineligible(&e.to_string()))?;
    let relative = Path::new(".cpforge").join("runs").join(job);
    let directory = super::checked_path(root, &relative, false).map_err(workspace)?;
    let report_path =
        super::checked_path(&directory, Path::new("report.json"), false).map_err(workspace)?;
    if !report_path.try_exists().map_err(workspace)? {
        return Err(ineligible("transcript source job is not retained"));
    }
    let report = wire::read::read_job_report(&report_path).map_err(workspace)?;
    if report["outcome"] != "finished"
        || report["command"] != "test"
        || report["job"]["id"] != job
        || report["problem"]["identity"] != problem
        || report["problem"]["kind"] != "interactive"
        || report["target"]["check"]["kind"] != "interactive"
    {
        return Err(ineligible(
            "source must be an interactive test job of this problem",
        ));
    }
    let tests = report["tests"]
        .as_array()
        .ok_or_else(|| workspace("missing source tests"))?;
    let test_provenance = !report["fact"].is_null()
        || (!tests.is_empty() && tests.iter().all(|test| !test["rerun"].is_null()));
    if !test_provenance {
        return Err(ineligible("source is not an ordinary or seeded test job"));
    }
    let executions = report["executions"]
        .as_array()
        .ok_or_else(|| workspace("missing source executions"))?;
    let mut candidates = Vec::new();
    let mut occurrences = Vec::new();
    for test in tests {
        let run = if test["solution"].is_null() {
            None
        } else {
            let index = test["solution"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| workspace("invalid solution execution index"))?;
            executions
                .get(index)
                .ok_or_else(|| workspace("missing solution execution"))?["run"]
                .as_str()
                .map(str::to_owned)
        };
        candidates.push(CandidateSession {
            test: test["id"]
                .as_str()
                .ok_or_else(|| workspace("invalid test id"))?
                .into(),
            run,
        });
        occurrences.push(test);
    }
    let selected =
        select_occurrence(&candidates, suffix).map_err(|e| ineligible(&e.to_string()))?;
    let occurrence = occurrences[selected];
    let run = candidates[selected]
        .run
        .as_ref()
        .ok_or_else(|| ineligible("session has no admitted solution run"))?;
    if occurrence["session"].is_null() {
        return Err(ineligible(
            "source has no complete format-2 session transcript",
        ));
    }
    let session = wire::read::read_session(&occurrence["session"]).map_err(workspace)?;
    if !failed(&session.verdict) {
        return Err(ineligible("source is not a retained failed test session"));
    }
    let path = match &session.transcript {
        r::SessionTranscript::Complete {
            format: Some(2),
            dir,
        } if session.mode == r::InteractiveMode::Relay => dir,
        _ => {
            return Err(ineligible(
                "source has no complete format-2 session transcript",
            ));
        }
    };
    let path: PathBuf = path.split('/').collect();
    let path = super::checked_path(&directory, &path, false).map_err(workspace)?;
    let mut evidence = evidence(&session);
    // Root-exit facts are bounded session evidence. The ordinary finalized
    // executions also preserve raw status, and must agree whenever available.
    // Do not silently prefer the trace or one report representation over another.
    let solution = occurrence["solution"].as_u64();
    let interactor = occurrence["judges"]
        .as_array()
        .and_then(|judges| judges.iter().find(|judge| judge["role"] == "interactor"))
        .and_then(|judge| judge["execution"].as_u64());
    for (side, index) in [solution, interactor].into_iter().enumerate() {
        let Some(index) = index else { continue };
        let execution = usize::try_from(index)
            .ok()
            .and_then(|index| executions.get(index))
            .ok_or_else(|| workspace("missing session execution"))?;
        let role = if side == 0 { "test" } else { "interactor" };
        if execution["role"]["kind"] != role || execution["role"]["test"] != occurrence["id"] {
            return Err(workspace(
                "execution does not belong to the selected session",
            ));
        }
        if side == 1 {
            let run = execution["run"]
                .as_str()
                .ok_or_else(|| ineligible("session has no admitted interactor run"))?;
            // Ordinary session traces belong to I; the new playback trace
            // belongs to S and cannot itself be used as a session source.
            if path != directory.join(run).join("transcript") {
                return Err(workspace(
                    "transcript path does not match the selected interactor run",
                ));
            }
        }
        let raw = &execution["summary"]["execution"];
        if raw["kind"] != "started" {
            continue;
        }
        let status = wire::read_termination(&raw["status"]).map_err(workspace)?;
        if evidence.termination[side].is_some_and(|fact| fact != status) {
            return Err(workspace(
                "session facts disagree with finalized root status",
            ));
        }
        evidence.termination[side] = Some(status);
    }
    if evidence.termination.iter().any(Option::is_none) {
        return Err(ineligible(
            "source has no preserved termination evidence for both roots",
        ));
    }
    let transcript = Arc::new(VerifiedTranscript::open(&path, &evidence)?);
    let selected = &candidates[selected];
    Ok(Box::new(Source {
        origin: Origin::Job {
            job: job.into(),
            test: selected.test.clone(),
            run: run.clone(),
        },
        transcript,
    }))
}

/// Saved candidate files are verified through failure.toml, without opening
/// the prunable source job or treating a stored command as executable policy.
pub fn load_failure(
    problem_directory: &Path,
    problem: &str,
    id: &str,
) -> Result<Box<Source>, Error> {
    crate::jobs::engine::stress::FailureId::parse(id).map_err(ineligible)?;
    let entries = super::stress_failures::entries(problem_directory)
        .map_err(|(path, error)| workspace(format!("{}: {error}", path.display())))?;
    if !entries
        .iter()
        .any(|path| path.file_name().is_some_and(|name| name == id))
    {
        return Err(ineligible("saved transcript failure is not retained"));
    }
    let (directory, failure) =
        super::stress_failures::load(problem_directory, problem, id).map_err(workspace)?;
    if failure.shape != "interactive" {
        return Err(ineligible("saved failure is not interactive"));
    }
    let mut files = Vec::with_capacity(4);
    for (name, cap) in [
        ("meta.json", 1024),
        ("events.jsonl", 2 * 65_536 * 512),
        ("s_to_i.bin", 1024 * 1024),
        ("i_to_s.bin", 1024 * 1024),
    ] {
        let name = format!("transcript/candidate/{name}");
        let listed = failure
            .files
            .iter()
            .find(|file| file.path == name)
            .ok_or_else(|| ineligible("saved candidate has no complete transcript files"))?;
        if listed.bytes > cap {
            return Err(workspace("saved transcript exceeds its byte cap"));
        }
        let bytes = failure
            .copy_verified(&directory, &name, |reader| {
                let mut bytes = Vec::new();
                reader.take(cap + 1).read_to_end(&mut bytes)?;
                Ok(bytes)
            })
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    ineligible("saved transcript source is no longer retained")
                } else {
                    workspace(error)
                }
            })?;
        files.push(bytes);
    }
    let [meta, events, solution, interactor] = files.as_slice() else {
        unreachable!("four transcript files")
    };
    let transcript = Arc::new(VerifiedTranscript::read(
        [
            &mut meta.as_slice(),
            &mut events.as_slice(),
            &mut solution.as_slice(),
            &mut interactor.as_slice(),
        ],
        &Evidence::default(),
    )?);
    Ok(Box::new(Source {
        origin: Origin::Failure {
            failure: failure.id.clone(),
            run: format!("{}.candidate", failure.iteration),
            seed: failure.seed,
        },
        transcript,
    }))
}

fn failed(verdict: &r::SessionVerdict) -> bool {
    match verdict {
        r::SessionVerdict::Passed
        | r::SessionVerdict::Cancelled
        | r::SessionVerdict::Infrastructure
        | r::SessionVerdict::InternalPolicyError => false,
        r::SessionVerdict::Scored { raw, scale, .. } => raw != scale,
        _ => true,
    }
}
fn evidence(session: &r::Session) -> Evidence {
    let mut evidence = Evidence::default();
    for event in &session.facts {
        if let c::Fact::RootExited { role, status, .. } = event.fact {
            match role {
                c::Role::S => evidence.termination[0] = Some(status),
                c::Role::I => evidence.termination[1] = Some(status),
                c::Role::Checker => {}
            }
        }
    }
    for direction in &session.directions {
        let index = match direction.direction {
            r::SessionDirectionName::SToI => 0,
            r::SessionDirectionName::IToS => 1,
        };
        evidence.read[index] = direction.read;
        evidence.forwarded[index] = direction.forwarded;
    }
    evidence
}
