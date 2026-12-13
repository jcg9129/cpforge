//! Read-only artifact-test planning; D is named before phase 3 and admission.
use std::path::PathBuf;

use crate::build::{self, PlanInputs};
use crate::config::{Cwd, LoadedConfig, Platform, SubmitPlan, TargetPlan};
use crate::error::Error;
use crate::exec::{Baseline, InvocationDirs, NativeProbe, ProblemBinding};
use crate::jobs::{CaptureCheck, plan};
use crate::selection::Selected;
use crate::tests_store::{Answer, TestId, TestStore};

#[derive(Debug)]
#[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
pub(crate) struct Plan {
    pub external: super::external::Directory,
    pub tests: Vec<TestId>,
    pub check: CaptureCheck,
}

impl Plan {
    pub fn new(
        loaded: &LoadedConfig,
        target: &TargetPlan,
        selected: &Selected,
        submit: &SubmitPlan,
    ) -> Result<Self, Error> {
        let base = loaded
            .submit_settings()
            .map_err(super::super::config_error)?
            .test_dir
            .map_or_else(default_base, |p| p.value);
        let base = super::super::test_base(&base, &selected.root)?;
        let external = super::external::Directory::choose(base)?;
        for stage in target.build.iter().chain(std::iter::once(&target.run)) {
            if stage.cwd.value != Cwd::Run {
                return Err(Error::Config(
                    "the artifact test needs the run's own working directory".into(),
                ));
            }
            let errors = crate::exec::limit_errors(&stage.limits);
            if !errors.is_empty() {
                return Err(Error::Config(errors.join("\n")));
            }
        }
        let catalog = TestStore::new(selected.dir.clone())
            .catalog()
            .map_err(Error::Workspace)?;
        let entries: Vec<_> = catalog.entries.iter().filter(|t| t.enabled).collect();
        let tests: Vec<_> = entries.iter().map(|t| t.id.clone()).collect();
        let judging = loaded
            .judging()
            .map_err(super::super::config_error)?
            .map(|check| check.selected(&tests));
        let io = loaded.file_io().map_err(super::super::config_error)?;
        let bounds = plan::validate_test_plan(
            target,
            judging.as_ref(),
            entries.len(),
            0,
            io.as_ref().is_some_and(|io| io.value.output.is_some()),
        )
        .map_err(super::super::config_error)?;
        let prefix = 1 + usize::from(submit.version.is_some());
        let count = bounds
            .planned
            .checked_add(prefix)
            .filter(|n| *n <= 10_000)
            .ok_or_else(|| Error::Config(plan::PlanError::ExecutionCap.to_string()))?;
        crate::report::wire::report_reservation(count, entries.len(), 0, Some(bounds.shape))
            .and_then(|bytes| {
                let bytes = bytes + 2 * crate::report::wire::SUBMIT_HEADER_ALLOWANCE as u64;
                if bytes > crate::report::wire::REPORT_RESERVATION_CAP {
                    Err(crate::report::wire::Error(
                        "report reservation exceeds plan cap",
                    ))
                } else {
                    Ok(bytes)
                }
            })
            .map_err(super::super::config_error)?;
        if let Some(check) = judging.as_ref() {
            plan::validate_answer_presence(
                check,
                entries
                    .iter()
                    .filter(|t| match check.effective_override(t.id.as_str()) {
                        Some(crate::config::CheckOverride::Compare(_)) => false,
                        Some(crate::config::CheckOverride::Checker(_)) => true,
                        None => check.kind.value != crate::report::CheckMode::Compare,
                    })
                    .map(|t| (t.id.to_string(), !matches!(t.answer, Answer::Absent))),
            )
            .map_err(Error::Config)?;
        }
        let job = selected
            .root
            .join(".cpforge")
            .join("runs")
            .join(".cpf-submit-plan");
        let baseline = Baseline::capture();
        let retention = loaded.retention().map_err(super::super::config_error)?;
        let problem = ProblemBinding {
            dir: selected.dir.clone(),
            id: selected.identity.to_string(),
        };
        let prepared = build::preflight_target(
            target,
            PlanInputs {
                sources: target
                    .sources
                    .iter()
                    .map(|f| {
                        f.value
                            .components()
                            .iter()
                            .fold(external.path.clone(), |p, c| p.join(c))
                    })
                    .collect(),
                dirs: InvocationDirs {
                    run_cwd: job.join("run").join("cwd"),
                    problem: Some(problem.clone()),
                    workspace: Some(selected.root.clone()),
                },
                baseline: baseline.clone(),
                platform: Platform::host(),
                build_bytes: retention.build_bytes.value,
                probe: &NativeProbe,
            },
            target
                .build
                .as_ref()
                .map(|_| job.join("builds").join(format!("r{prefix:05}")))
                .as_deref(),
        )
        .map_err(super::super::config_error)?;
        let (stage, arguments) = prepared.source_stage();
        let check = crate::jobs::guard::check_artifact_capture(
            target.build.as_ref().unwrap_or(&target.run),
            arguments,
            &stage.cwd,
            &selected.root,
            &job,
            Platform::host(),
        )
        .map_err(super::super::config_error)?;
        if let Some(judging) = judging.as_ref() {
            for (_, spec) in crate::storage::inputs::roles::declarations(judging) {
                crate::storage::inputs::sources::validate_declarations(
                    &crate::storage::inputs::roles::files(spec),
                    &selected.dir,
                )
                .map_err(super::super::config_error)?;
                let role = Box::new(TargetPlan::for_role(spec));
                for stage in role.build.iter().chain(std::iter::once(&role.run)) {
                    let errors = crate::exec::limit_errors(&stage.limits);
                    if !errors.is_empty() {
                        return Err(Error::Config(errors.join("\n")));
                    }
                }
                crate::job_command::preflight(
                    selected,
                    &role,
                    &baseline,
                    &problem,
                    retention.build_bytes.value,
                    None,
                )?;
            }
        }
        Ok(Self {
            external,
            tests,
            check,
        })
    }
}

fn default_base() -> PathBuf {
    std::env::var_os("TMPDIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && !p.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}
