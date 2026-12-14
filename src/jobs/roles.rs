//! Resolve captured judge stages and freeze their provenance before execution.
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::{
    CaptureCheck, PrepareJobInputs, ReadyError, guard,
    plan::{self, ExecutionRole, TestJobPlan},
};
use crate::build::{self, BuildArea, BuildId, PendingBuild, PlanInputs, PlannedTarget};
use crate::config::TargetPlan;
use crate::exec::{self, Context, InvocationDirs, Resolution, ResolvedStage};
use crate::report::{JudgeProfile, RoleName};
use crate::storage::budget::Reservation;
use crate::storage::inputs::{CapturedRole, FrozenJudging, SourceRole};
use crate::tests_store::{FrozenAnswer, FrozenManifest};

#[derive(Clone, Debug)]
pub struct StagedFile {
    /// None means an intentionally empty answer, never a live input path.
    pub source: Option<PathBuf>,
    pub destination: PathBuf,
    /// Exact frozen capture length; None for immutable captured inputs/assets.
    pub bytes: Option<u64>,
}

impl StagedFile {
    /// Pass 2 reads a staged capture outside its fresh private cwd. Tests bind
    /// its frozen length after the producer; stress already holds that length.
    pub(crate) fn pass_input(
        directory: &Path,
        source: Option<PathBuf>,
        bytes: Option<u64>,
    ) -> Self {
        Self {
            source,
            destination: directory.join("input"),
            bytes,
        }
    }
}

#[derive(Debug)]
pub struct JudgeRun {
    pub execution: u32,
    /// A generated program stays deferred until its build has been validated.
    pub stage: Box<Resolution>,
    pub stdin: Option<PathBuf>,
    pub staged: Vec<StagedFile>,
}

#[derive(Debug)]
pub struct ReadyRole<'probe> {
    pub captured: CapturedRole,
    pub target: Box<TargetPlan>,
    pub capture_check: CaptureCheck,
    pub pending_build: Option<Box<PendingBuild<'probe>>>,
    pub report: crate::report::RoleReport,
    pub build_stage: Option<Box<ResolvedStage>>,
    pub runs: Vec<JudgeRun>,
    /// Stress jobs only: the role's frozen run recipe for iteration runs.
    pub template: Option<Box<Resolution>>,
}

#[derive(Debug)]
pub struct ReadyJudging<'probe> {
    pub check: Box<crate::config::CheckConfig>,
    pub plan: TestJobPlan,
    pub roles: Vec<ReadyRole<'probe>>,
    /// Held until eventual report publication; independent of run allowances.
    pub report_reservation: Reservation,
    pub judge_fingerprint: Option<[u8; 32]>,
    pub fingerprints: Option<([u8; 32], [u8; 32])>,
}

pub(super) fn prepare_roles<'probe>(
    frozen: FrozenJudging,
    manifest: &FrozenManifest,
    target: &TargetPlan,
    registered: &crate::storage::admission::RegisteredJob,
    inputs: &PrepareJobInputs<'probe>,
    prefix: usize,
    submitted_outputs: &[crate::storage::outputs::Output],
) -> Result<ReadyJudging<'probe>, ReadyError> {
    let stress = frozen.roles.iter().any(|r| r.role == RoleName::Generator);
    // Captured byte counts by test id, indexed once for per-test lookups.
    let captured_bytes: std::collections::BTreeMap<&str, u64> = submitted_outputs
        .iter()
        .filter_map(|output| match output.state {
            crate::report::SubmittedOutput::Captured { bytes, .. } => {
                Some((output.test.as_str(), bytes))
            }
            _ => None,
        })
        .collect();
    let mut plan = plan::plan_test_job(
        target,
        Some(&frozen.check),
        manifest.entries().len(),
        inputs.judge_options.hooks,
        inputs.judge_options.output_file,
        &registered.dir,
    )
    .map_err(ReadyError::JudgingPlan)?;
    for execution in &mut plan.executions {
        execution.index += prefix as u32;
        execution.layout = plan::RunLayout::new(&registered.dir, execution.index as usize);
    }
    plan.report_bytes = crate::report::wire::report_reservation(
        plan.executions.len() + prefix,
        plan.tests,
        0,
        Some(plan.shape),
    )
    .map_err(|_| ReadyError::JudgingPlan(plan::PlanError::ReportCap))?
        + if prefix > 0 {
            2 * crate::report::wire::SUBMIT_HEADER_ALLOWANCE as u64
        } else {
            0
        };
    for role in frozen
        .roles
        .iter()
        .filter(|r| matches!(r.role, RoleName::Generator | RoleName::Brute))
    {
        if TargetPlan::for_role(&role.spec).build.is_some() {
            let index = plan.executions.len();
            plan.executions.push(plan::Execution {
                index: index as u32,
                stage: super::engine::Stage::Build,
                role: ExecutionRole::RoleBuild(role.role),
                test: None,
                name: None,
                layout: plan::RunLayout::new(&registered.dir, index),
            });
        }
    }
    if stress {
        plan.report_bytes = 2 * super::engine::stress::STRESS_REPORT_BOUND as u64;
    }
    plan::validate_answer_presence(
        &frozen.check,
        manifest
            .entries()
            .iter()
            .filter(|test| {
                target.output_only.is_none() || captured_bytes.contains_key(test.id.as_str())
            })
            .filter(
                |test| match frozen.check.effective_override(test.id.as_str()) {
                    Some(crate::config::CheckOverride::Compare(_)) => false,
                    Some(crate::config::CheckOverride::Checker(_)) => true,
                    None => frozen.check.kind.value != crate::report::CheckMode::Compare,
                },
            )
            .map(|test| {
                (
                    test.id.to_string(),
                    matches!(test.answer, FrozenAnswer::Present { .. }),
                )
            }),
    )
    .map_err(ReadyError::Judging)?;
    // Retention, not configuration: refused like the capture manifest's.
    let report_reservation = registered.budget.reserve(plan.report_bytes).map_err(|e| {
        ReadyError::Storage(crate::storage::StorageError::io(
            &registered.dir,
            std::io::Error::other(e.to_string()),
        ))
    })?;
    let area = BuildArea::new(registered.dir.join("builds")).map_err(ReadyError::Storage)?;
    // Solution-side executions by (test, kind): 0 solution, 1 pass 1, 2 pass 2.
    // Indexed once so per-test judge preparation stays linear.
    let solution_runs: std::collections::BTreeMap<(usize, u32), usize> = plan
        .executions
        .iter()
        .enumerate()
        .filter_map(|(position, e)| {
            let kind = match e.role {
                ExecutionRole::Solution => 0,
                ExecutionRole::Pass(pass) => pass,
                _ => return None,
            };
            Some(((e.test?, kind), position))
        })
        .collect();
    let mut roles = Vec::new();
    for captured in frozen.roles {
        // Boxed at once: the plan is held across every per-run resolution.
        let role_target = Box::new(TargetPlan::for_role(&captured.spec));
        for stage in role_target
            .build
            .iter()
            .chain(std::iter::once(&role_target.run))
        {
            let errors = exec::limit_errors(&stage.limits);
            if !errors.is_empty() {
                return Err(ReadyError::Judging(errors.join("\n")));
            }
        }
        let build = plan
            .executions
            .iter()
            .find(|e| e.role == ExecutionRole::RoleBuild(captured.role) && e.name == captured.name);
        let outputs = build
            .map(|e| {
                build::allocate(
                    &area,
                    BuildId::new(format!(
                        "b{:05}",
                        plan.executions
                            .iter()
                            .take_while(|prior| prior.index != e.index)
                            .filter(|prior| prior.stage == super::engine::Stage::Build)
                            .count()
                    ))
                    .expect("plan build id"),
                )
            })
            .transpose()
            .map_err(ReadyError::Storage)?;
        let source_cwd = build
            .or_else(|| {
                plan.executions.iter().find(|e| {
                    e.role == ExecutionRole::Judge(captured.role) && e.name == captured.name
                })
            })
            .map_or_else(
                || {
                    if stress {
                        registered
                            .dir
                            .join("iterations")
                            .join(format!("0.{}", captured.role.wire_token()))
                            .join("cwd")
                    } else {
                        registered.dir.join("role").join("cwd")
                    }
                },
                |e| e.layout.cwd.clone(),
            );
        let dirs = |cwd| InvocationDirs {
            run_cwd: cwd,
            problem: Some(inputs.problem.clone()),
            workspace: Some(inputs.workspace_root.clone()),
        };
        let sources = captured.files.source_bindings();
        let preflight = build::preflight_target(
            &role_target,
            PlanInputs {
                sources,
                dirs: dirs(source_cwd),
                baseline: inputs.baseline.clone(),
                platform: inputs.platform,
                build_bytes: inputs.build_bytes,
                probe: inputs.probe,
            },
            outputs.as_ref().map(|o| o.path()),
        )
        .map_err(ReadyError::Plan)?;
        let (stage, args) = preflight.source_stage();
        let capture_check = guard::check_capture(
            role_target.build.as_ref().unwrap_or(&role_target.run),
            args,
            &stage.cwd,
            &inputs.workspace_root,
            &registered.dir,
            inputs.platform,
        )
        .map_err(ReadyError::Guard)?;
        let build_stage = role_target.build.as_ref().map(|_| Box::new(stage.clone()));
        let mut runs = Vec::new();
        for execution in plan
            .executions
            .iter()
            .filter(|e| e.role == ExecutionRole::Judge(captured.role) && e.name == captured.name)
        {
            let test_index = execution.test.expect("judge test");
            let test = &manifest.entries()[test_index];
            let cwd = &execution.layout.cwd;
            let mut staged: Vec<_> = captured
                .files
                .files()
                .iter()
                .filter(|f| f.role == SourceRole::Asset)
                .map(|f| StagedFile {
                    source: Some(f.copy_path.clone()),
                    bytes: None,
                    destination: f
                        .problem_path
                        .components()
                        .iter()
                        .fold(cwd.clone(), |p, c| p.join(c)),
                })
                .collect();
            let connected = plan.shape.interactive && captured.role != RoleName::Validator;
            let (stdin, extra) = if !connected {
                staged.push(StagedFile {
                    source: Some(test.input.path.clone()),
                    bytes: None,
                    destination: cwd.join("input"),
                });
                let mut extra: Vec<OsString> = Vec::new();
                let stdin = if captured.role == RoleName::Validator {
                    if captured.spec.profile.value == JudgeProfile::Simple {
                        extra.push(cwd.join("input").into());
                    }
                    Some(cwd.join("input"))
                } else {
                    let source = if target.output_only.is_some() {
                        registered
                            .dir
                            .join("inputs")
                            .join("outputs")
                            .join(format!("{}.out", test.id))
                    } else {
                        let pass = if captured.role == RoleName::Bridge {
                            1
                        } else {
                            2
                        };
                        let solution = &plan.executions[*solution_runs
                            .get(&(test_index, 0))
                            .or_else(|| solution_runs.get(&(test_index, pass)))
                            .expect("solution run")];
                        if plan.shape.output_file {
                            solution.layout.output.clone()
                        } else {
                            solution.layout.stdout.clone()
                        }
                    };
                    staged.push(StagedFile {
                        source: Some(source),
                        destination: cwd.join("output"),
                        // Use the frozen length just like a solution capture,
                        // including the shared staging I/O fault boundary.
                        bytes: captured_bytes.get(test.id.as_str()).copied(),
                    });
                    // Absent is reachable only under `answer = "none"` (checked above).
                    let answer = match &test.answer {
                        FrozenAnswer::Present { path, .. } => Some(path.clone()),
                        FrozenAnswer::Absent => None,
                    };
                    staged.push(StagedFile {
                        source: if captured.role == RoleName::Bridge {
                            None
                        } else {
                            answer
                        },
                        bytes: None,
                        destination: cwd.join("answer"),
                    });
                    extra.extend([
                        cwd.join("input").into(),
                        cwd.join("output").into(),
                        cwd.join("answer").into(),
                    ]);
                    if captured.spec.profile.value == JudgeProfile::Testlib {
                        extra.extend([cwd.join("report").into(), OsString::from("-appes")]);
                    }
                    if captured.role == RoleName::Checker
                        && frozen
                            .check
                            .run_twice
                            .as_ref()
                            .is_some_and(|r| r.checker_run1)
                    {
                        let run1 =
                            &plan.executions[*solution_runs.get(&(test_index, 1)).expect("pass 1")];
                        staged.push(StagedFile {
                            source: Some(run1.layout.stdout.clone()),
                            destination: cwd.join("run1"),
                            bytes: None,
                        });
                        extra.push(cwd.join("run1").into());
                    }
                    None
                };
                (stdin, extra)
            } else {
                (None, Vec::new())
            };
            let ctx = Context::target_run(
                &role_target,
                dirs(cwd.clone()),
                preflight.command_bindings(),
            )
            .map_err(|e| ReadyError::Judging(e.to_string()))?;
            let prepared = exec::prepare(
                &role_target.run,
                &ctx,
                &inputs.baseline,
                inputs.platform,
                &extra,
            )
            .map_err(|e| ReadyError::Judging(e.to_string()))?;
            let stage = exec::resolve(prepared, inputs.probe, inputs.platform)
                .map_err(|e| ReadyError::Judging(e.to_string()))?;
            if let Resolution::Resolved(stage) = &stage {
                stage
                    .launch_command(inputs.platform)
                    .map_err(|e| ReadyError::Judging(e.to_string()))?;
            }
            runs.push(JudgeRun {
                execution: execution.index,
                stage: Box::new(stage),
                stdin,
                staged,
            });
        }
        // Test jobs plan only per-test judge runs; never resolve an extra stage.
        let template = if stress {
            Some(Box::new(resolve_template(
                &role_target,
                &preflight.command_bindings(),
                registered
                    .dir
                    .join("iterations")
                    .join(format!("0.{}", captured.role.wire_token()))
                    .join("cwd"),
                inputs,
            )?))
        } else {
            None
        };
        let report = super::role_provenance::snapshot(&captured, &capture_check)
            .map_err(|e| ReadyError::Judging(e.to_string()))?;
        let pending_build = match preflight.into_planned(outputs, inputs.build_bytes, inputs.probe)
        {
            PlannedTarget::Build(mut pending) => {
                pending.capture = Some(Box::new(build::cache::Capture {
                    files: captured.files.files().to_vec(),
                    external: false,
                }));
                Some(Box::new(pending))
            }
            PlannedTarget::BuildFree(_) => None,
        };
        roles.push(ReadyRole {
            captured,
            target: role_target,
            capture_check,
            pending_build,
            report,
            build_stage,
            runs,
            template,
        });
    }
    let judge_fingerprint = fingerprint(&frozen.check, &target.compare.value, &roles)
        .map_err(|e| ReadyError::Judging(e.to_string()))?;
    Ok(ReadyJudging {
        check: frozen.check,
        plan,
        roles,
        report_reservation,
        judge_fingerprint,
        fingerprints: None,
    })
}

fn fingerprint(
    check: &crate::config::CheckConfig,
    compare: &crate::config::Comparator,
    roles: &[ReadyRole<'_>],
) -> std::io::Result<Option<[u8; 32]>> {
    use crate::storage::facts::fingerprint::JudgeFingerprintRole;
    let specs: Vec<_> = roles
        .iter()
        .map(|r| JudgeFingerprintRole::from_spec(&r.captured.spec))
        .collect();
    let inputs: Vec<_> = roles
        .iter()
        .zip(&specs)
        .filter(|(r, _)| !matches!(r.captured.role, RoleName::Generator | RoleName::Brute))
        .map(|(r, spec)| {
            (
                r.captured.role,
                r.captured.name.as_deref(),
                spec,
                r.captured.files.files().iter().collect(),
            )
        })
        .collect();
    crate::storage::facts::fingerprint::selected_judge_fingerprint(check, compare, &inputs)
}

/// Frozen run recipe; generated programs remain deferred until their producer succeeds.
pub(super) fn resolve_template(
    target: &TargetPlan,
    bindings: &crate::exec::TargetBindings,
    cwd: PathBuf,
    inputs: &PrepareJobInputs<'_>,
) -> Result<Resolution, ReadyError> {
    let ctx = Context::target_run(
        target,
        InvocationDirs {
            run_cwd: cwd,
            problem: Some(inputs.problem.clone()),
            workspace: Some(inputs.workspace_root.clone()),
        },
        bindings.clone(),
    )
    .map_err(|e| ReadyError::Judging(e.to_string()))?;
    let prepared = exec::prepare(&target.run, &ctx, &inputs.baseline, inputs.platform, &[])
        .map_err(|e| ReadyError::Judging(e.to_string()))?;
    exec::resolve(prepared, inputs.probe, inputs.platform)
        .map_err(|e| ReadyError::Judging(e.to_string()))
}
