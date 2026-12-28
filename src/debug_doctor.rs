//! Short toolchain smoke probe through the effective C++ debug stages.
use crate::{config, exec, supervisor};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn check(request: &config::ConfigRequest, effective: &config::LoadedConfig) -> String {
    // The supervisor cannot create runs on this platform yet; never probe unsupervised.
    if cfg!(not(any(target_os = "linux", target_os = "macos"))) {
        return "cpp debug: skipped (supervised runs are not available on this platform)\n".into();
    }
    match probe(request, effective) {
        Ok(()) => "cpp debug: OK (built and ran effective debug profile)\n".into(),
        Err(reason) => format!(
            "cpp debug: failed ({})\n",
            reason.replace(['\n', '\r'], " ")
        ),
    }
}
fn probe(request: &config::ConfigRequest, effective: &config::LoadedConfig) -> Result<(), String> {
    probe_with_budget(request, effective, Duration::from_secs(10))
}

fn probe_with_budget(
    request: &config::ConfigRequest,
    effective: &config::LoadedConfig,
    budget: Duration,
) -> Result<(), String> {
    let mut request = request.clone();
    request.language = Some("cpp".into());
    request.profile = Some("debug".into());
    request.problem_file = None;
    request.prospective_problem = None;
    request.operation = config::Operation::Other;
    let loaded = config::load_config(&request);
    let mut target = loaded.target().map_err(|e| e.to_string())?;
    // Inspection retains the selected site's language/profile rows without
    // borrowing the selected solution's language or problem-stage overrides.
    for stage in effective.inspection_stages().map_err(|e| e.to_string())? {
        match stage.name.as_str() {
            "languages.cpp.profiles.debug.build" => target.build = Some(stage.stage),
            "languages.cpp.profiles.debug.run" => target.run = stage.stage,
            _ => {}
        }
    }
    let parent = request
        .workspace_root
        .as_ref()
        .unwrap_or(&request.current_dir);
    let scratch = Scratch(parent.join(format!(
        ".cpf-doctor-debug-{}",
        crate::build::BuildId::generate().map_err(|e| e.to_string())?
    )));
    fs::create_dir(&scratch.0).map_err(|e| e.to_string())?;
    let root =
        crate::storage::paths::plain(&fs::canonicalize(&scratch.0).map_err(|e| e.to_string())?);
    let source = root.join("main.cpp");
    fs::write(
        &source,
        "#include <vector>\nint main() { std::vector<int> v{1}; return v[0] - 1; }\n",
    )
    .map_err(|e| e.to_string())?;
    let output = root.join(if cfg!(windows) { "probe.exe" } else { "probe" });
    let dirs = exec::InvocationDirs {
        run_cwd: root.clone(),
        problem: Some(exec::ProblemBinding {
            dir: root.clone(),
            id: "local:doctor-debug".into(),
        }),
        workspace: request.workspace_root.clone(),
    };
    let bindings = exec::TargetBindings {
        sources: vec![source],
        artifact: Some(output),
        artifact_dir: Some(root.clone()),
        entry: target.entry.as_ref().map(|e| e.value.clone()),
    };
    let baseline = exec::Baseline::capture();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    // A sanitizer build alone can take several seconds on a cold or busy machine.
    let deadline = Instant::now() + budget;
    for build in [true, false] {
        let ctx = if build {
            exec::Context::target_build(&target, dirs.clone(), bindings.clone())
        } else {
            exec::Context::target_run(&target, dirs.clone(), bindings.clone())
        }
        .map_err(|e| e.to_string())?;
        let stage = if build {
            target
                .build
                .as_ref()
                .ok_or("cpp debug has no build stage")?
        } else {
            &target.run
        };
        let prepared = exec::prepare(stage, &ctx, &baseline, request.platform, &[])
            .map_err(|e| e.to_string())?;
        let resolved = match exec::resolve(prepared, &exec::NativeProbe, request.platform)
            .map_err(|e| e.to_string())?
        {
            exec::Resolution::Resolved(stage) => stage,
            exec::Resolution::AwaitingProducer(stage) => stage
                .complete(&exec::NativeProbe)
                .map_err(|e| e.to_string())?,
        };
        let launch = resolved
            .launch_command(request.platform)
            .map_err(|e| e.to_string())?;
        let name = if build { "build" } else { "run" };
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(format!("{name}: {}", deadline_reason(budget)));
        }
        let result = runtime.block_on(supervisor::doctor_probe(
            supervisor::ProgramSpec {
                program: launch.program,
                args: launch.args,
                cwd: resolved.cwd,
                env: resolved.environment,
                stdin: supervisor::StdinSpec::Null,
                stdout: supervisor::OutputSpec::Capture(supervisor::StreamPolicy {
                    sink: supervisor::Sink::Memory,
                    budget: supervisor::DOCTOR_OUTPUT_BUDGET,
                    on_exceed: supervisor::Exceed::Kill,
                    events: false,
                }),
                stderr: supervisor::OutputSpec::Null,
                limits: Vec::new(),
                measure: Vec::new(),
            },
            remaining,
            &supervisor::CancelToken::new(),
        ));
        let outcome = result.map_err(|e| format!("{name}: {e:?}"))?;
        stage_result(name, &outcome, budget)?;
    }
    Ok(())
}

fn deadline_reason(budget: Duration) -> String {
    format!("{} s probe deadline reached", budget.as_secs_f64())
}

fn stage_result(
    name: &str,
    outcome: &supervisor::RootOutcome,
    budget: Duration,
) -> Result<(), String> {
    use supervisor::{Cleanup, Note, StopTrigger, Termination};
    let capture = outcome.stdout.as_ref();
    let reason = match outcome.stop_trigger {
        Some(StopTrigger::WallDeadline) => Some(deadline_reason(budget)),
        Some(StopTrigger::OutputBudget(_)) => Some("64 KiB probe output cap reached".into()),
        Some(trigger) => Some(format!("probe stopped: {trigger:?}")),
        None if outcome.status != (Termination::Exited { code: 0 }) => {
            Some(format!("{:?}", outcome.status))
        }
        None => None,
    };
    let reason = reason.or_else(|| {
        if !outcome.errors.is_empty()
            || outcome.notes.contains(&Note::Transferred)
            || matches!(
                outcome.termination.cleanup,
                Cleanup::Incomplete { .. } | Cleanup::Released
            )
            || capture.is_none_or(|capture| !capture.complete())
        {
            Some(format!(
                "probe supervision failed: cleanup {:?}, errors {:?}, capture losses {:?}",
                outcome.termination.cleanup,
                outcome.errors,
                capture.map(|capture| &capture.losses),
            ))
        } else {
            None
        }
    });
    if let Some(reason) = reason {
        let bytes = capture.map_or(&[][..], |capture| {
            &capture.retained[..capture.retained.len().min(4096)]
        });
        return Err(format!(
            "{name} {reason}: {}",
            String::from_utf8_lossy(bytes)
        ));
    }
    Ok(())
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;

    struct Workspace(Scratch);
    impl Workspace {
        fn new() -> Self {
            let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join(format!(
                    "doctor-{}",
                    crate::build::BuildId::generate().unwrap()
                ));
            fs::create_dir_all(&path).unwrap();
            Self(Scratch(fs::canonicalize(path).unwrap()))
        }

        fn config(&self, build: &[&str], run: &[&str]) -> config::ConfigRequest {
            let argv = |steps: &[&str]| {
                let mut args = vec![
                    cpf_fixture::harness::fixture_path()
                        .to_string_lossy()
                        .into_owned(),
                ];
                args.extend(steps.iter().map(|s| (*s).to_owned()));
                serde_json::to_string(&args).unwrap()
            };
            fs::write(
                self.0.0.join("cpforge.toml"),
                format!(
                    "schema=1\n[languages.cpp.profiles.debug.build]\nargv={}\n[languages.cpp.profiles.debug.run]\nargv={}\n",
                    argv(build), argv(run)
                ),
            ).unwrap();
            config::ConfigRequest {
                current_dir: self.0.0.clone(),
                workspace_root: Some(self.0.0.clone()),
                config_path: Some(self.0.0.join("cpforge.toml")),
                ..config::ConfigRequest::default()
            }
        }

        fn probe(&self, build: &[&str], run: &[&str], budget: Duration) -> Result<(), String> {
            let request = self.config(build, run);
            let loaded = config::load_config(&request);
            probe_with_budget(&request, &loaded, budget)
        }
    }

    #[test]
    fn supervised_stages_report_success_diagnostics_shared_deadline_and_missing_compiler() {
        supervisor::init_process().unwrap();
        assert_eq!(
            deadline_reason(Duration::from_secs(10)),
            "10 s probe deadline reached"
        );
        let workspace = Workspace::new();
        let budget = Duration::from_secs(2);
        let request = workspace.config(&["exit:0"], &["exit:0"]);
        assert_eq!(
            check(&request, &config::load_config(&request)),
            "cpp debug: OK (built and ran effective debug profile)\n"
        );
        for (build, run, stage) in [
            (
                vec![
                    "write:stdout:2048:A",
                    "write:stderr:2048:B",
                    "write:stdout:100:C",
                    "exit:7",
                ],
                vec!["exit:0"],
                "build",
            ),
            (
                vec!["exit:0"],
                vec![
                    "write:stdout:2048:A",
                    "write:stderr:2048:B",
                    "write:stdout:100:C",
                    "exit:7",
                ],
                "run",
            ),
        ] {
            let error = workspace.probe(&build, &run, budget).unwrap_err();
            assert!(error.starts_with(stage), "{error}");
            assert!(error.contains("code: 7"), "{error}");
            assert!(error.ends_with(&format!("{}{}", "A".repeat(2048), "B".repeat(2048))));
        }
        let error = workspace
            .probe(
                &["sleep:100", "exit:0"],
                &["write:stderr:5:D", "sleep:350", "exit:0"],
                Duration::from_millis(400),
            )
            .unwrap_err();
        assert!(error.starts_with("run "), "{error}");
        assert!(error.contains("0.4 s probe deadline reached"), "{error}");
        assert!(error.ends_with("DDDDD"), "{error}");

        let request = workspace.config(&["exit:0"], &["exit:0"]);
        let path = workspace.0.0.join("cpforge.toml");
        let text = fs::read_to_string(&path).unwrap();
        let fixture =
            serde_json::to_string(&cpf_fixture::harness::fixture_path().to_string_lossy()).unwrap();
        fs::write(
            &path,
            text.replacen(&fixture, "\"cpf-no-such-debug-compiler\"", 1),
        )
        .unwrap();
        let line = check(&request, &config::load_config(&request));
        assert!(line.starts_with("cpp debug: failed ("), "{line}");
        assert!(line.contains("cpf-no-such-debug-compiler"), "{line}");
        assert!(!fs::read_dir(&workspace.0.0).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".cpf-doctor-debug-")
        }));
    }
}
