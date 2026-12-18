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
    pub interactor: Option<InteractorSource>,
    pub origin: Origin,
    pub transcript: Arc<VerifiedTranscript>,
}
#[derive(Debug)]
pub struct InteractorSource {
    pub test: String,
    pub input: Vec<u8>,
    pub answer: Option<Vec<u8>>,
    pub seed: Option<u64>,
    pub judge: r::JudgeResult,
    pub scoring: r::Scoring,
    pub settings: Option<Box<crate::config::RoleSpec>>,
    pub assets: Vec<(PathBuf, Vec<u8>)>,
}
impl Source {
    pub fn freeze(
        &self,
        job: &super::admission::RegisteredJob,
    ) -> Result<PathBuf, super::inputs::InputsError> {
        // Destination budget/I/O errors are not corrupt source metadata.
        let path = self.transcript.freeze(job)?;
        if let Some(i) = &self.interactor {
            let inputs = job.inputs();
            inputs.copy_exact(
                Path::new("playback/input"),
                &mut i.input.as_slice(),
                i.input.len() as u64,
            )?;
            if let Some(answer) = &i.answer {
                inputs.copy_exact(
                    Path::new("playback/answer"),
                    &mut answer.as_slice(),
                    answer.len() as u64,
                )?;
            }
            for (name, bytes) in &i.assets {
                inputs.copy_exact(
                    &Path::new("playback/assets").join(name),
                    &mut bytes.as_slice(),
                    bytes.len() as u64,
                )?;
            }
        }
        Ok(path)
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
    load_test_side(root, problem, selector, Side::Solution)
}
pub fn load_test_side(
    root: &Path,
    problem: &str,
    selector: &str,
    side: Side,
) -> Result<Box<Source>, Error> {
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
    if side == Side::Solution && report["target"]["check"]["interactive"]["persistent"] == true {
        return Err(ineligible(
            "solution playback is unavailable for persistent sessions: a case depends on earlier cases",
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
        let no_execution = serde_json::Value::Null;
        let selected_execution = if side == Side::Solution {
            &test["solution"]
        } else {
            test["judges"]
                .as_array()
                .and_then(|js| js.iter().find(|j| j["role"] == "interactor"))
                .map(|j| &j["execution"])
                .unwrap_or(&no_execution)
        };
        let run = if selected_execution.is_null() {
            None
        } else {
            let index = selected_execution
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
    if side == Side::Solution && session.persistent.is_some() {
        return Err(ineligible(
            "solution playback is unavailable for persistent sessions: a case depends on earlier cases",
        ));
    }
    if !failed(&session.verdict) {
        return Err(ineligible("source is not a retained failed test session"));
    }
    let path = match &session.transcript {
        r::SessionTranscript::Complete {
            format: Some(format),
            dir,
        } if session.mode == r::InteractiveMode::Relay
            && (*format == 2
                || (*format == 3 && side == Side::Interactor && session.persistent.is_some())) =>
        {
            dir
        }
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
        if let (0, Some(p)) = (side, session.persistent.as_ref()) {
            if execution["role"]["kind"] != "session" || execution["role"]["session"] != p.session {
                return Err(workspace(
                    "solution does not belong to the persistent session",
                ));
            }
            // S can exit in a later case; this trace records only local
            // evidence, but an S exit it does record must match the shared run.
            let raw = &execution["summary"]["execution"];
            if raw["kind"] == "started" {
                let status = wire::read_termination(&raw["status"]).map_err(workspace)?;
                if evidence.termination[0].is_some_and(|fact| fact != status) {
                    return Err(workspace(
                        "session facts disagree with finalized root status",
                    ));
                }
            }
            continue;
        }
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
    if evidence.termination[1].is_none()
        || (session.persistent.is_none() && evidence.termination[0].is_none())
    {
        return Err(ineligible(
            "source has no preserved termination evidence for both roots",
        ));
    }
    let transcript = if side == Side::Interactor {
        VerifiedTranscript::open_interactor(&path, &evidence)?
    } else {
        VerifiedTranscript::open(&path, &evidence)?
    };
    if transcript.persistent()
        != session
            .persistent
            .as_ref()
            .map(|p| (p.session, p.position, p.unconsumed))
    {
        return Err(workspace(
            "transcript disagrees with persistent session participation",
        ));
    }
    let interactor = if side == Side::Interactor {
        let id = &candidates[selected].test;
        let repeated = candidates[..selected].iter().any(|c| &c.test == id);
        let relative = if repeated {
            PathBuf::from(format!("inputs/repeats/{selected}"))
        } else {
            PathBuf::from("inputs")
        };
        let input = recorded_file(
            &directory,
            &relative.join(format!("{id}.in")),
            Some(&occurrence["input_sha256"]),
            true,
        )?;
        let answer = if occurrence["answer_sha256"].is_null() {
            None
        } else {
            match recorded_file(
                &directory,
                &relative.join(format!("{id}.ans")),
                Some(&occurrence["answer_sha256"]),
                true,
            ) {
                Ok(bytes) => Some(bytes),
                // The current answer policy decides whether absence is eligible.
                Err(Error::Ineligible(_)) => None,
                Err(error) => return Err(error),
            }
        };
        let judge = occurrence["judges"]
            .as_array()
            .and_then(|js| js.iter().find(|j| j["role"] == "interactor"))
            .ok_or_else(|| ineligible("source has no recorded interactor judge result"))?;
        let judge = wire::read::read_judge(judge)
            .map_err(workspace)?
            .result
            .ok_or_else(|| ineligible("source has no recorded interactor judge result"))?;
        let seed = match session.seeds.interactor {
            r::SessionSeed::Env { value } | r::SessionSeed::Argv { value } => Some(value),
            _ => None,
        };
        Some(InteractorSource {
            test: id.clone(),
            input,
            answer,
            seed,
            judge,
            scoring: r::Scoring::PassFail,
            settings: None,
            assets: Vec::new(),
        })
    } else {
        None
    };
    let transcript = Arc::new(transcript);
    let selected = &candidates[selected];
    Ok(Box::new(Source {
        interactor,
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
    load_failure_side(
        problem_directory,
        problem,
        id,
        Side::Solution,
        r::Scoring::PassFail,
    )
}
pub fn load_failure_side(
    problem_directory: &Path,
    problem: &str,
    id: &str,
    side: Side,
    scoring: r::Scoring,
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
    let transcript = VerifiedTranscript::read(
        [
            &mut meta.as_slice(),
            &mut events.as_slice(),
            &mut solution.as_slice(),
            &mut interactor.as_slice(),
        ],
        &Evidence::default(),
    )?;
    let interactor = if side == Side::Interactor {
        let input = failure_file(&failure, &directory, "input", true)?;
        // Failures saved before interactor playback recorded no judge result;
        // rebuilding one from current settings would not be historical evidence.
        let judge = failure.interactor_result.clone().ok_or_else(|| {
            ineligible("failure was saved before interactor playback; save it again to replay the interactor")
        })?;
        Some(InteractorSource {
            test: "candidate".into(),
            input,
            answer: None,
            seed: failure.interactor_seed,
            judge,
            scoring,
            settings: None,
            assets: Vec::new(),
        })
    } else {
        None
    };
    let transcript = Arc::new(if side == Side::Interactor {
        transcript.for_interactor()?
    } else {
        transcript
    });
    Ok(Box::new(Source {
        interactor,
        origin: Origin::Failure {
            failure: failure.id.clone(),
            run: format!(
                "{}.{}",
                failure.iteration,
                if side == Side::Interactor {
                    "candidate_interactor"
                } else {
                    "candidate"
                }
            ),
            seed: failure.seed,
        },
        transcript,
    }))
}

fn failure_file(
    failure: &super::stress_failures::Failure,
    directory: &Path,
    name: &str,
    input: bool,
) -> Result<Vec<u8>, Error> {
    if !failure.files.iter().any(|f| f.path == name) {
        return Err(ineligible(
            "interactor playback needs the recorded test input",
        ));
    }
    failure
        .copy_verified(directory, name, |reader| {
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes)?;
            Ok(bytes)
        })
        .map_err(|e| {
            if input && e.kind() == std::io::ErrorKind::NotFound {
                ineligible("interactor playback needs the recorded test input")
            } else {
                workspace(e)
            }
        })
}
fn recorded_file(
    directory: &Path,
    relative: &Path,
    hash: Option<&serde_json::Value>,
    required: bool,
) -> Result<Vec<u8>, Error> {
    use sha2::{Digest, Sha256};
    let path = super::checked_path(directory, relative, false).map_err(workspace)?;
    let mut file = super::stress_failures::open_regular(&path).map_err(|e| {
        if required && e.kind() == std::io::ErrorKind::NotFound {
            ineligible("interactor playback needs the recorded test input")
        } else {
            workspace(e)
        }
    })?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(workspace)?;
    if hash
        .is_some_and(|hash| hash.as_str() != Some(format!("{:x}", Sha256::digest(&bytes)).as_str()))
    {
        return Err(workspace("recorded test input or answer SHA-256 mismatch"));
    }
    Ok(bytes)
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
