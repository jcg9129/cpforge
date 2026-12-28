//! Short toolchain smoke probe through the effective C++ debug stages.
use crate::{config, exec};
use std::{
    fs,
    io::Read,
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn check(request: &config::ConfigRequest, effective: &config::LoadedConfig) -> String {
    match probe(request, effective) {
        Ok(()) => "cpp debug: OK (built and ran effective debug profile)\n".into(),
        Err(reason) => format!(
            "cpp debug: failed ({})\n",
            reason.replace(['\n', '\r'], " ")
        ),
    }
}
fn probe(request: &config::ConfigRequest, effective: &config::LoadedConfig) -> Result<(), String> {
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
    // A sanitizer build alone can take several seconds on a cold or busy machine.
    let deadline = Instant::now() + Duration::from_secs(10);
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
        let log = root.join(if build { "build.log" } else { "run.log" });
        let file = fs::File::create(&log).map_err(|e| e.to_string())?;
        let mut command = Command::new(launch.program);
        command
            .args(launch.args)
            .current_dir(resolved.cwd)
            .env_clear()
            .envs(resolved.environment)
            .stdin(Stdio::null())
            .stdout(file.try_clone().map_err(|e| e.to_string())?)
            .stderr(file);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = command.spawn().map_err(|e| e.to_string())?;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Err(error) => break Err(error.to_string()),
                Ok(None) => {}
            }
            if Instant::now() >= deadline || fs::metadata(&log).map_or(0, |m| m.len()) > 64 * 1024 {
                break Err("2 s probe safety deadline or output cap reached".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        if status.is_err() {
            #[cfg(unix)]
            {
                // SAFETY: the timed-out child has not been reaped; its group id is reserved.
                unsafe {
                    libc::killpg(child.id() as libc::pid_t, libc::SIGKILL);
                }
            }
            let _ = child.kill();
        }
        let _ = child.wait();
        let status = status?;
        if !status.success() {
            let mut bytes = Vec::new();
            fs::File::open(log)
                .map_err(|e| e.to_string())?
                .take(4096)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            return Err(format!(
                "{} {status}: {}",
                if build { "build" } else { "run" },
                String::from_utf8_lossy(&bytes)
            ));
        }
    }
    Ok(())
}
