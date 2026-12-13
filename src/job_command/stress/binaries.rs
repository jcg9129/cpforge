//! Compose current run stages against verified, job-owned preserved programs.
use super::*;
use crate::config::{Artifacts, RoleInput, RoleSpec};
use crate::jobs::engine::stress::{BatchRole, ReplayReport};
use crate::report::{Header, JudgeText, RoleCapture, RoleOrigin, RoleProvenance, RoleReport};

struct Needed {
    name: &'static str,
    role: Option<RoleName>,
    target: Box<TargetPlan>,
    spec: Option<Box<RoleSpec>>,
}
fn needed(config: &LoadedConfig, candidate: &TargetPlan) -> Result<Vec<Needed>, Error> {
    let check = config
        .judging()
        .map_err(|e| Error::Config(e.to_string()))?
        .expect("check");
    let stress = config
        .stress()
        .map_err(|e| Error::Config(e.to_string()))?
        .expect("stress");
    let mut roles = vec![Needed {
        name: "candidate",
        role: None,
        target: Box::new(candidate.clone()),
        spec: None,
    }];
    let extra = [
        (RoleName::Generator, Some(stress.generator.as_ref())),
        (RoleName::Brute, stress.brute.as_deref()),
    ]
    .into_iter()
    .filter_map(|(name, spec)| spec.map(|spec| (name, spec)));
    for (role, spec) in
        crate::storage::inputs::roles::declarations(&check.for_stress()).chain(extra)
    {
        roles.push(Needed {
            name: role.wire_token(),
            role: Some(role),
            target: Box::new(TargetPlan::for_role(spec)),
            spec: Some(Box::new(spec.clone())),
        });
    }
    Ok(roles)
}
fn joined(root: &Path, name: &str) -> PathBuf {
    name.split('/').fold(root.to_owned(), |p, c| p.join(c))
}
fn root(job: &Path, role: &str) -> PathBuf {
    job.join("inputs").join("bin").join(role)
}
#[cfg(unix)]
fn executed(role: &Needed) -> Option<String> {
    match &role.target.artifacts {
        Some(Artifacts::File { name }) => Some(name.value.clone()),
        _ => role.spec.as_ref().and_then(|s| match &s.input {
            RoleInput::Prebuilt(p) => Some(p.program.value.clone()),
            _ => None,
        }),
    }
}
impl ReplaySource {
    pub(in crate::job_command) fn validate_programs(
        &self,
        config: &LoadedConfig,
        candidate: &TargetPlan,
    ) -> Result<(), Error> {
        for role in needed(config, candidate)? {
            let prefix = format!("bin/{}/", role.name);
            let has = |name: &str| {
                self.failure
                    .files
                    .iter()
                    .any(|f| f.path == format!("{prefix}{name}"))
            };
            if !self
                .failure
                .files
                .iter()
                .any(|f| f.path.starts_with(&prefix))
            {
                return Err(Error::Config(format!(
                    "{}: no preserved program (absent or omitted)",
                    role.name
                )));
            }
            let required = if role.target.build.is_some() {
                match &role.target.artifacts {
                    Some(Artifacts::File { name }) => vec![name.value.clone()],
                    Some(Artifacts::Dir { required }) => {
                        required.iter().map(|p| p.value.clone()).collect()
                    }
                    None => Vec::new(),
                }
            } else {
                role.target
                    .sources
                    .iter()
                    .map(|p| p.value.components().join("/"))
                    .collect()
            };
            for name in required {
                if !has(&name) {
                    return Err(Error::Config(format!(
                        "{}: missing preserved program file {name}",
                        role.name
                    )));
                }
            }
            for stage in role
                .target
                .build
                .iter()
                .chain(std::iter::once(&role.target.run))
            {
                let errors = exec::limit_errors(&stage.limits);
                if !errors.is_empty() {
                    return Err(Error::Config(errors.join("\n")));
                }
            }
            if !matches!(role.target.run.cwd.value, crate::config::Cwd::Run) {
                return Err(Error::Config(format!(
                    "{} run cwd must select the private run directory",
                    role.name
                )));
            }
        }
        Ok(())
    }
    pub(in crate::job_command) fn freeze_programs(
        &self,
        job: &crate::storage::admission::RegisteredJob,
        config: &LoadedConfig,
        candidate: &TargetPlan,
        problem: &Path,
    ) -> Result<(), Error> {
        for role in needed(config, candidate)? {
            if let Some(spec) = &role.spec {
                for asset in &spec.assets {
                    let relative: PathBuf = asset.value.split('/').collect();
                    let source = crate::storage::checked_path(problem, &relative, false)
                        .map_err(|e| Error::Workspace(e.to_string()))?;
                    let mut reader = crate::tests_store::open_regular(&source)
                        .map_err(|e| Error::Workspace(format!("{}: {e}", source.display())))?;
                    let destination = relative
                        .components()
                        .fold(Path::new("replay-assets").join(role.name), |p, c| p.join(c));
                    job.inputs()
                        .copy(&destination, &mut reader)
                        .map_err(|e| Error::Workspace(e.to_string()))?;
                }
            }
            let prefix = format!("bin/{}/", role.name);
            for file in self
                .failure
                .files
                .iter()
                .filter(|f| f.path.starts_with(&prefix))
            {
                let relative: PathBuf = file.path.split('/').collect();
                let copy = self
                    .failure
                    .copy_verified(&self.directory, &file.path, |mut reader| {
                        job.inputs()
                            .copy(&relative, &mut reader)
                            .map_err(|e| io::Error::other(e.to_string()))
                    })
                    .map_err(|e| Error::Workspace(format!("{}: {e}", file.path)))?;
                #[cfg(unix)]
                if executed(&role).is_some_and(|name| file.path == format!("{prefix}{name}")) {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&copy.path, std::fs::Permissions::from_mode(0o700))
                        .map_err(|e| Error::Workspace(format!("{}: {e}", copy.path.display())))?;
                }
                #[cfg(not(unix))]
                let _ = copy;
            }
        }
        Ok(())
    }
}

pub(super) fn prepare(
    ready: &crate::jobs::ReadyExecutionJob<'_>,
    config: &LoadedConfig,
    schedule: Schedule,
    baseline: &Baseline,
    replay: &ReplaySource,
    input: Option<crate::storage::inputs::FrozenFile>,
) -> Result<StressRequest, Error> {
    let candidate = ready.target.as_ref().expect("target");
    let mut templates: [Option<RunTemplate<Recipe>>; crate::jobs::engine::stress::ROLE_SLOTS] =
        Default::default();
    let mut assets: [Vec<crate::jobs::roles::StagedFile>; crate::jobs::engine::stress::ROLE_SLOTS] =
        Default::default();
    let mut reports = Vec::new();
    for role in needed(config, candidate)? {
        let index = match role.role {
            None => BatchRole::Candidate,
            Some(RoleName::Generator) => BatchRole::Generator,
            Some(RoleName::Validator) => BatchRole::Validator,
            Some(RoleName::Brute) => BatchRole::Brute,
            Some(RoleName::Checker) => BatchRole::Checker,
            Some(RoleName::Interactor) => BatchRole::BruteInteractor,
            Some(RoleName::Bridge) => BatchRole::BruteBridge,
        }
        .index();
        let directory = root(&ready.dir, role.name);
        let target = &role.target;
        let bindings = TargetBindings {
            sources: target
                .sources
                .iter()
                .map(|p| {
                    p.value
                        .components()
                        .iter()
                        .fold(directory.clone(), |p, c| p.join(c))
                })
                .collect(),
            artifact: match &target.artifacts {
                Some(Artifacts::File { name }) => Some(joined(&directory, &name.value)),
                _ => None,
            },
            artifact_dir: target.build.as_ref().map(|_| directory.clone()),
            entry: target.entry.as_ref().map(|e| e.value.clone()),
        };
        let ctx = Context::target_run(
            target,
            InvocationDirs {
                run_cwd: ready
                    .dir
                    .join("iterations")
                    .join(format!("0.{}", role.name))
                    .join("cwd"),
                problem: ready.problem.clone(),
                workspace: Some(ready.workspace.clone()),
            },
            bindings,
        )
        .map_err(|e| Error::Config(e.to_string()))?;
        let prepared = exec::prepare(&target.run, &ctx, baseline, ready.platform, &[])
            .map_err(|e| Error::Config(e.to_string()))?;
        let capture_check = crate::jobs::guard::check_capture(
            &target.run,
            &crate::build::ExpandedArguments::from_command(&prepared.command),
            &prepared.cwd,
            &ready.workspace,
            &ready.dir,
            ready.platform,
        )
        .map_err(|e| Error::Config(e.to_string()))?;
        let stage = exec::resolve(prepared, &NativeProbe, ready.platform)
            .map_err(|e| Error::Config(e.to_string()))?;
        // Preserved artifacts have already been produced and verified. Resolve
        // them now; no build producer exists in this job.
        let stage = match stage {
            Resolution::Resolved(stage) => stage,
            Resolution::AwaitingProducer(stage) => stage
                .complete(&NativeProbe)
                .map_err(|e| Error::Config(e.to_string()))?,
        };
        templates[index] = Some(
            RunTemplate::new(
                Recipe::Resolved(Box::new(stage)),
                target.run.stdout.bytes.value,
                target.run.stderr.bytes.value,
            )
            .map_err(|e| Error::Config(e.to_string()))?,
        );
        if let Some(spec) = &role.spec {
            for asset in &spec.assets {
                assets[index].push(crate::jobs::roles::StagedFile {
                    source: Some(joined(
                        &ready
                            .dir
                            .join("inputs")
                            .join("replay-assets")
                            .join(role.name),
                        &asset.value,
                    )),
                    bytes: None,
                    destination: asset.value.split('/').collect(),
                });
            }
        }
        if let Some(name) = role.role {
            let prefix = format!("bin/{}/", role.name);
            let files: Vec<_> = replay
                .failure
                .files
                .iter()
                .filter(|f| f.path.starts_with(&prefix))
                .collect();
            let copies: Vec<_> = files
                .iter()
                .map(|file| {
                    let relative = &file.path[prefix.len()..];
                    let mut declaration = target.language.clone();
                    declaration.value = relative.into();
                    let mut sha256 = [0; 32];
                    for (index, byte) in sha256.iter_mut().enumerate() {
                        *byte = u8::from_str_radix(&file.sha256[index * 2..index * 2 + 2], 16)
                            .expect("validated hash");
                    }
                    crate::storage::inputs::CapturedSourceCopy {
                        role: crate::storage::inputs::SourceRole::Source,
                        problem_path: crate::config::ProblemPath::from_role(&declaration),
                        copy_path: joined(&directory, relative),
                        len: file.bytes,
                        sha256,
                    }
                })
                .collect();
            let capture =
                crate::jobs::engine::CaptureReport::from_sources(capture_check.clone(), &copies);
            let content = crate::storage::facts::fingerprint::captured_content_fingerprint(&copies)
                .map_err(|e| Error::Workspace(e.to_string()))?;
            let prebuilt = role.spec.as_ref().and_then(|s| match &s.input {
                RoleInput::Prebuilt(p) => Some(p.program.value.as_str()),
                _ => None,
            });
            reports.push(RoleReport {
                name: None,
                role: name,
                profile: role
                    .spec
                    .as_ref()
                    .filter(|_| !matches!(name, RoleName::Generator | RoleName::Brute))
                    .map(|s| s.profile.value),
                origin: prebuilt.map_or_else(
                    || RoleOrigin::Built {
                        language: target.language.value.clone(),
                        entry: target
                            .entry
                            .as_ref()
                            .map(|e| JudgeText::new(e.value.as_bytes(), 128)),
                    },
                    |p| RoleOrigin::Prebuilt {
                        program: JudgeText::new(p.as_bytes(), 128),
                    },
                ),
                build: None,
                capture: RoleCapture {
                    checked: matches!(capture_check, crate::jobs::CaptureCheck::Checked),
                    sources: files
                        .iter()
                        .take(16)
                        .map(|f| JudgeText::new(&f.path.as_bytes()[prefix.len()..], 128))
                        .collect(),
                    sources_dropped: files.len().saturating_sub(16) as u32,
                    support_files: Vec::new(),
                    support_files_dropped: 0,
                    counts: [files.len() as u32, 0],
                    bytes: files.iter().map(|f| f.bytes).sum(),
                    lists_sha256: capture.lists_sha256,
                    content_sha256: content,
                },
                provenance: if prebuilt.is_some() {
                    RoleProvenance::Declared
                } else {
                    RoleProvenance::Built {
                        header: if role.spec.as_ref().is_some_and(|s| {
                            s.profile.value == crate::report::JudgeProfile::Testlib
                        }) {
                            Header::NotIdentified {
                                reason: crate::report::HeaderReason::None,
                            }
                        } else {
                            Header::NotApplicable
                        },
                    }
                },
            });
        }
    }
    let interactor = templates[BatchRole::BruteInteractor.index()].take();
    let bridge = templates[BatchRole::BruteBridge.index()].take();
    let mut templates = BatchTemplates::new(
        templates[BatchRole::Generator.index()]
            .take()
            .expect("generator"),
        templates[BatchRole::Validator.index()].take(),
        templates[BatchRole::Brute.index()].take(),
        templates[BatchRole::Candidate.index()]
            .take()
            .expect("candidate"),
        templates[BatchRole::Checker.index()].take(),
    )
    .map_err(|e| Error::Config(e.to_string()))?;
    if let Some(interactor) = interactor {
        templates = templates
            .interactive(interactor)
            .map_err(|e| Error::Config(e.to_string()))?;
    }
    let check = config
        .judging()
        .map_err(|e| Error::Config(e.to_string()))?
        .expect("check")
        .for_stress();
    if check.run_twice.is_some() {
        templates = templates
            .two_pass(bridge)
            .map_err(|e| Error::Config(e.to_string()))?;
        for (destination, source) in [
            (BatchRole::CandidateBridge, BatchRole::BruteBridge),
            (BatchRole::BruteRun1, BatchRole::Brute),
            (BatchRole::BruteRun2, BatchRole::Brute),
            (BatchRole::CandidateRun1, BatchRole::Candidate),
            (BatchRole::CandidateRun2, BatchRole::Candidate),
        ] {
            assets[destination.index()] = assets[source.index()].clone();
        }
    }
    assets[BatchRole::BruteChecker.index()] = assets[BatchRole::Checker.index()].clone();
    assets[BatchRole::CandidateInteractor.index()] =
        assets[BatchRole::BruteInteractor.index()].clone();
    assets[BatchRole::CandidateChecker.index()] = assets[BatchRole::Checker.index()].clone();
    let mut request = StressRequest::planned(templates, schedule, candidate.compare.value.clone());
    request.two_pass = check.run_twice.clone();
    request.answer_none = check.answer.value == crate::report::AnswerPolicy::None;
    if check.interactive.is_some() {
        request.interactive = Some(Box::new(check.clone()));
        request.seeds = Some(replay.seeds(&check));
    }
    request.validator_profile = check
        .validator
        .as_ref()
        .map_or(crate::report::JudgeProfile::Simple, |r| r.profile.value);
    request.checker_profile = check
        .checker
        .as_ref()
        .map_or(crate::report::JudgeProfile::Simple, |r| r.profile.value);
    request.check_config = Some(Box::new(check.report_config()));
    request.scoring = check.report_config().scoring;
    request.min_score = config
        .stress()
        .map_err(|e| Error::Config(e.to_string()))?
        .and_then(|s| s.min_score.as_ref())
        .map(|s| s.value);
    request.assets = assets;
    request.role_reports = reports;
    request.input = input.map(|f| (f.path, f.len));
    request.replay = Some(ReplayReport {
        binaries: true,
        ..replay.report()
    });
    Ok(request)
}
