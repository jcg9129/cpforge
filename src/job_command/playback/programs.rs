//! Preserve only verified solution files; retained command text is never executed.
use super::*;
use crate::config::Artifacts;
use crate::storage::build_cache as cache;
use sha2::{Digest, Sha256};

struct File {
    name: PathBuf,
    bytes: Vec<u8>,
    executable: bool,
}
pub(super) struct Preserved {
    files: Vec<File>,
    directories: Vec<PathBuf>,
}
fn workspace(error: impl std::fmt::Display) -> Error {
    Error::Workspace(error.to_string())
}
fn joined(root: &Path, name: &str) -> PathBuf {
    name.split('/').fold(root.to_owned(), |p, c| p.join(c))
}
impl Preserved {
    pub fn load(
        root: &Path,
        selected: &Selected,
        config: &LoadedConfig,
        target: &TargetPlan,
        origin: &Origin,
    ) -> Result<Self, Error> {
        if !matches!(target.run.cwd.value, crate::config::Cwd::Run) {
            return Err(Error::Config(
                "preserved solution run cwd must select the private run directory".into(),
            ));
        }
        let limit_errors = exec::limit_errors(&target.run.limits);
        if !limit_errors.is_empty() {
            return Err(Error::Config(limit_errors.join("\n")));
        }
        let cap = config.retention().map_err(workspace)?.build_bytes.value;
        let mut directories = Vec::new();
        let files = match origin {
            Origin::Failure { failure, .. } => {
                let (directory, failure) = crate::storage::stress_failures::load(
                    &selected.dir,
                    &selected.identity.to_string(),
                    failure,
                )
                .map_err(workspace)?;
                if failure.os != std::env::consts::OS || failure.arch != std::env::consts::ARCH {
                    return Err(Error::Config(
                        "saved solution OS/architecture does not match this host".into(),
                    ));
                }
                let mut files = Vec::new();
                for file in failure
                    .files
                    .iter()
                    .filter(|f| f.path.starts_with("bin/candidate/"))
                {
                    if file.bytes > cap {
                        return Err(Error::Config(
                            "preserved solution exceeds current build byte bound".into(),
                        ));
                    }
                    let bytes = failure
                        .copy_verified(&directory, &file.path, |reader| {
                            let mut bytes = Vec::new();
                            reader.take(cap.saturating_add(1)).read_to_end(&mut bytes)?;
                            Ok(bytes)
                        })
                        .map_err(program_io)?;
                    let name = &file.path["bin/candidate/".len()..];
                    let executable = native(&bytes)
                        || bytes.starts_with(b"#!")
                        || matches!(&target.artifacts, Some(Artifacts::File { name: artifact }) if artifact.value == name);
                    files.push(File {
                        name: name.split('/').collect(),
                        bytes,
                        executable,
                    });
                }
                files
            }
            Origin::Job { job, run, .. } => {
                let directory = root.join(".cpforge").join("runs").join(job);
                let report = wire::read::read_job_report(&directory.join("report.json"))
                    .map_err(workspace)?;
                let files = if target.build.is_none() {
                    let mut files = Vec::new();
                    for source in target.captured_files() {
                        let name: PathBuf = source.value.components().iter().collect();
                        let path = crate::storage::checked_path(
                            &directory.join("inputs").join("src"),
                            &name,
                            false,
                        )
                        .map_err(workspace)?;
                        let file = read_file(&path, name, cap)?;
                        files.push(file);
                    }
                    let expected = report["fingerprints"]["source"].as_str().ok_or_else(|| {
                        Error::Config("source has no retained captured-solution fingerprint".into())
                    })?;
                    let snapshot: Vec<_> = files
                        .iter()
                        .map(|file| (file.name.clone(), file.bytes.as_slice()))
                        .collect();
                    let digest = crate::storage::facts::fingerprint::source_fingerprint_bytes(
                        &snapshot, target,
                    )
                    .map_err(workspace)?;
                    let mut actual = String::with_capacity(64);
                    for byte in digest {
                        use std::fmt::Write;
                        write!(actual, "{byte:02x}").expect("string write");
                    }
                    if expected != actual {
                        return Err(Error::Workspace(
                            "captured solution fingerprint mismatch".into(),
                        ));
                    }
                    for file in &files {
                        if native(&file.bytes) {
                            check_native_host(&file.bytes)?;
                        }
                    }
                    files
                } else {
                    if report["build"]["result"]["kind"] != "succeeded" {
                        return Err(Error::Config(
                            "source has no retained validated solution artifact".into(),
                        ));
                    }
                    let name = report["build"]["output_root"].as_str().ok_or_else(|| {
                        Error::Config("source has no retained solution artifact directory".into())
                    })?;
                    let relative = Path::new(name);
                    // Report build roots are relative to the source job.
                    let directory = crate::storage::checked_path(&directory, relative, false)
                        .map_err(workspace)?;
                    let declaration = match &target.artifacts {
                        Some(Artifacts::File { name }) => cache::Declaration::File {
                            name: cache::Native::new(&name.value),
                        },
                        Some(Artifacts::Dir { required }) => cache::Declaration::Dir {
                            required: required
                                .iter()
                                .map(|p| cache::Native::new(&p.value))
                                .collect(),
                        },
                        None => {
                            return Err(Error::Config("source has no artifact declaration".into()));
                        }
                    };
                    let required = match &declaration {
                        cache::Declaration::File { name } => std::slice::from_ref(name),
                        cache::Declaration::Dir { required } => required.as_slice(),
                    };
                    for name in required {
                        let path =
                            crate::storage::checked_path(&directory, Path::new(&name.0), false)
                                .map_err(workspace)?;
                        crate::storage::stress_failures::open_regular(&path).map_err(program_io)?;
                    }
                    let (artifact, tree) = cache::describe_artifact(
                        &directory,
                        &declaration,
                        &[],
                        cap,
                        &crate::supervisor::CancelToken::new(),
                    )
                    .map_err(|error| match error {
                        cache::StoreError::Io(error) => program_io(error),
                        error => workspace(error),
                    })?;
                    let digest = crate::report::ArtifactDigest::from(&artifact);
                    if report["build"]["artifact_digest"]["kind"] != digest.kind
                        || report["build"]["artifact_digest"]["sha256"] != digest.sha256
                        || wire::read::read_u64(&report["build"]["artifact_digest"]["bytes"])
                            .map_err(workspace)?
                            != digest.bytes
                    {
                        return Err(Error::Workspace(
                            "preserved solution artifact digest mismatch".into(),
                        ));
                    }
                    match declaration {
                        cache::Declaration::File { name } => {
                            let name = PathBuf::from(name.0);
                            let path = crate::storage::checked_path(&directory, &name, false)
                                .map_err(workspace)?;
                            let file = read_file(&path, name, cap)?;
                            verify_bytes(&file, digest.bytes, &digest.sha256)?;
                            if native(&file.bytes) {
                                check_native_host(&file.bytes)?;
                            }
                            vec![file]
                        }
                        cache::Declaration::Dir { .. } => {
                            let mut files = Vec::new();
                            for entry in tree {
                                if let cache::TreeEntry::Directory { path, .. } = &entry {
                                    directories.push(PathBuf::from(&path.0));
                                }
                                if let cache::TreeEntry::File {
                                    path,
                                    bytes,
                                    sha256,
                                    ..
                                } = entry
                                {
                                    let name = PathBuf::from(path.0);
                                    let path =
                                        crate::storage::checked_path(&directory, &name, false)
                                            .map_err(workspace)?;
                                    let file = read_file(&path, name, cap)?;
                                    verify_bytes(&file, bytes, &sha256)?;
                                    if native(&file.bytes) {
                                        check_native_host(&file.bytes)?;
                                    }
                                    files.push(file);
                                }
                            }
                            files
                        }
                    }
                };
                verify_host_spec(
                    &directory,
                    &report,
                    run,
                    files.iter().any(|file| native(&file.bytes)),
                )?;
                files
            }
        };
        if files.is_empty() {
            return Err(Error::Config(
                "no preserved solution program (absent or omitted)".into(),
            ));
        }
        let required: Vec<PathBuf> = if target.build.is_none() {
            target
                .sources
                .iter()
                .map(|s| s.value.components().iter().collect())
                .collect()
        } else {
            match &target.artifacts {
                Some(Artifacts::File { name }) => vec![name.value.split('/').collect()],
                Some(Artifacts::Dir { required }) => required
                    .iter()
                    .map(|p| p.value.split('/').collect())
                    .collect(),
                None => Vec::new(),
            }
        };
        if required
            .iter()
            .any(|name| !files.iter().any(|file| &file.name == name))
        {
            return Err(Error::Config(
                "missing required preserved solution program file".into(),
            ));
        }
        if files
            .iter()
            .try_fold(0_u64, |total, file| {
                total.checked_add(file.bytes.len() as u64)
            })
            .is_none_or(|total| total > cap)
        {
            return Err(Error::Config(
                "preserved solution exceeds current build byte bound".into(),
            ));
        }
        Ok(Self { files, directories })
    }
    pub fn freeze(&self, job: &crate::storage::admission::RegisteredJob) -> Result<(), Error> {
        for directory in &self.directories {
            let relative = directory
                .components()
                .fold(Path::new("inputs").join("bin").join("solution"), |p, c| {
                    p.join(c)
                });
            let path =
                crate::storage::checked_path(&job.dir, &relative, false).map_err(workspace)?;
            std::fs::create_dir_all(path).map_err(workspace)?;
        }
        for file in &self.files {
            let relative = file
                .name
                .components()
                .fold(Path::new("bin").join("solution"), |p, c| p.join(c));
            let copy = job
                .inputs()
                .copy_exact(
                    &relative,
                    &mut file.bytes.as_slice(),
                    file.bytes.len() as u64,
                )
                .map_err(workspace)?;
            if copy.sha256 != <[u8; 32]>::from(Sha256::digest(&file.bytes)) {
                return Err(Error::Workspace(
                    "preserved solution copy digest mismatch".into(),
                ));
            }
            #[cfg(unix)]
            if file.executable {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(copy.path, std::fs::Permissions::from_mode(0o700))
                    .map_err(workspace)?;
            }
            #[cfg(not(unix))]
            let _ = file.executable;
        }
        Ok(())
    }
    pub fn recipe(
        &self,
        ready: &crate::jobs::ReadyExecutionJob<'_>,
        baseline: &Baseline,
    ) -> Result<Recipe, Error> {
        let target = ready.target.as_ref().expect("playback target");
        let directory = ready.dir.join("inputs").join("bin").join("solution");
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
            artifact_dir: target.build.as_ref().map(|_| directory),
            entry: target.entry.as_ref().map(|e| e.value.clone()),
        };
        let ctx = Context::target_run(
            target,
            InvocationDirs {
                run_cwd: ready.dir.join("run").join("cwd"),
                problem: ready.problem.clone(),
                workspace: Some(ready.workspace.clone()),
            },
            bindings,
        )
        .map_err(workspace)?;
        let prepared = exec::prepare(&target.run, &ctx, baseline, ready.platform, &[])
            .map_err(|e| Error::Config(e.to_string()))?;
        crate::jobs::guard::check_capture(
            &target.run,
            &crate::build::ExpandedArguments::from_command(&prepared.command),
            &prepared.cwd,
            &ready.workspace,
            &ready.dir,
            ready.platform,
        )
        .map_err(|e| Error::Config(e.to_string()))?;
        let stage = match exec::resolve(prepared, &NativeProbe, ready.platform)
            .map_err(|e| Error::Config(e.to_string()))?
        {
            Resolution::Resolved(stage) => stage,
            Resolution::AwaitingProducer(stage) => stage
                .complete(&NativeProbe)
                .map_err(|e| Error::Config(e.to_string()))?,
        };
        Ok(Recipe::Resolved(Box::new(stage)))
    }
}
fn verify_host_spec(
    directory: &Path,
    report: &serde_json::Value,
    run: &str,
    native_evidence: bool,
) -> Result<(), Error> {
    let execution = report["executions"]
        .as_array()
        .and_then(|executions| executions.iter().find(|execution| execution["run"] == run))
        .ok_or_else(|| workspace("missing selected solution execution"))?;
    let expected_path = format!("{run}/spec.json");
    if execution["role"]["kind"] != "test" || execution["spec"]["path"] != expected_path {
        return Err(workspace(
            "spec does not belong to the selected solution run",
        ));
    }
    let path = crate::storage::checked_path(directory, &Path::new(run).join("spec.json"), false)
        .map_err(workspace)?;
    let mut bytes = Vec::new();
    crate::storage::stress_failures::open_regular(&path)
        .map_err(workspace)?
        .take(256 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(workspace)?;
    if bytes.len() > 256 * 1024 {
        return Err(workspace("source solution spec exceeds 256 KiB"));
    }
    let spec = wire::read::read_json(&bytes).map_err(workspace)?;
    // Verify integrity before trusting any member as host evidence.
    let actual = wire::read::spec_digest(&spec).map_err(workspace)?;
    let mut digest = String::with_capacity(64);
    for byte in actual {
        use std::fmt::Write;
        write!(digest, "{byte:02x}").expect("string write");
    }
    if execution["spec"]["digest"] != digest {
        return Err(workspace("source solution spec digest mismatch"));
    }
    match (spec.get("os"), spec.get("arch")) {
        (None, None) if !native_evidence => {
            return Err(Error::Config("source job predates OS/architecture recording; retained solution has no OS/architecture evidence for preserved playback".into()));
        }
        (None, None) => {} // Legacy native programs still have their checked headers.
        (Some(os), Some(arch)) => {
            let os = os
                .as_str()
                .ok_or_else(|| workspace("invalid source spec os"))?;
            let arch = arch
                .as_str()
                .ok_or_else(|| workspace("invalid source spec arch"))?;
            if os != std::env::consts::OS || arch != std::env::consts::ARCH {
                return Err(Error::Config(
                    "retained solution OS/architecture does not match this host".into(),
                ));
            }
        }
        _ => return Err(workspace("incomplete source spec OS/architecture evidence")),
    }
    Ok(())
}
fn program_io(error: io::Error) -> Error {
    if error.kind() == io::ErrorKind::NotFound {
        Error::Config("preserved solution program is no longer retained".into())
    } else {
        workspace(error)
    }
}
fn read_file(path: &Path, name: PathBuf, cap: u64) -> Result<File, Error> {
    let reader = crate::storage::stress_failures::open_regular(path).map_err(program_io)?;
    let metadata = reader.metadata().map_err(workspace)?;
    let mut bytes = Vec::new();
    reader
        .take(cap.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(workspace)?;
    if bytes.len() as u64 > cap {
        return Err(Error::Config(
            "preserved program exceeds current build byte bound".into(),
        ));
    }
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    };
    #[cfg(not(unix))]
    let executable = {
        let _ = metadata;
        false
    };
    Ok(File {
        name,
        bytes,
        executable,
    })
}
fn verify_bytes(file: &File, bytes: u64, hash: &str) -> Result<(), Error> {
    if file.bytes.len() as u64 != bytes || format!("{:x}", Sha256::digest(&file.bytes)) != hash {
        return Err(Error::Workspace(
            "preserved solution changed while being verified".into(),
        ));
    }
    Ok(())
}
fn native(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x7fELF")
        || bytes.starts_with(&[0xcf, 0xfa, 0xed, 0xfe])
        || fat_cpus(bytes).is_some()
        || bytes.starts_with(b"MZ")
}
fn check_native_host(bytes: &[u8]) -> Result<(), Error> {
    let matches = if bytes.starts_with(b"\x7fELF") && bytes.len() >= 20 && bytes[5] == 1 {
        let machine = u16::from_le_bytes([bytes[18], bytes[19]]);
        cfg!(target_os = "linux")
            && match std::env::consts::ARCH {
                "x86_64" => machine == 62,
                "aarch64" => machine == 183,
                _ => false,
            }
    } else if bytes.starts_with(&[0xcf, 0xfa, 0xed, 0xfe]) && bytes.len() >= 8 {
        let cpu = u32::from_le_bytes(bytes[4..8].try_into().expect("four bytes"));
        cfg!(target_os = "macos")
            && match std::env::consts::ARCH {
                "x86_64" => cpu == 0x0100_0007,
                "aarch64" => cpu == 0x0100_000c,
                _ => false,
            }
    } else if let Some(cpus) = fat_cpus(bytes) {
        cfg!(target_os = "macos")
            && cpus.into_iter().any(|cpu| match std::env::consts::ARCH {
                "x86_64" => cpu == 0x0100_0007,
                "aarch64" => cpu == 0x0100_000c,
                _ => false,
            })
    } else {
        false
    };
    if matches {
        Ok(())
    } else {
        Err(Error::Config(
            "preserved solution has no matching OS/architecture evidence".into(),
        ))
    }
}

// Java class files share the fat Mach-O magic; only a bounded, complete
// architecture table is evidence of a universal native executable.
fn fat_cpus(bytes: &[u8]) -> Option<Vec<u32>> {
    if !bytes.starts_with(&[0xca, 0xfe, 0xba, 0xbe]) || bytes.len() < 8 {
        return None;
    }
    let count = u32::from_be_bytes(bytes[4..8].try_into().ok()?) as usize;
    if count == 0 || count > 32 || bytes.len() < 8 + count * 20 {
        return None;
    }
    let mut cpus = Vec::with_capacity(count);
    for entry in bytes[8..8 + count * 20].as_chunks::<20>().0 {
        let offset = u32::from_be_bytes(entry[8..12].try_into().ok()?) as u64;
        let size = u32::from_be_bytes(entry[12..16].try_into().ok()?) as u64;
        if size == 0
            || offset < (8 + count * 20) as u64
            || offset.checked_add(size)? > bytes.len() as u64
        {
            return None;
        }
        cpus.push(u32::from_be_bytes(entry[..4].try_into().ok()?));
    }
    Some(cpus)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn java_class_magic_is_not_evidence_of_a_universal_macos_executable() {
        let class = [0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 61, 0, 1];
        assert!(!native(&class));
        assert!(fat_cpus(&class).is_none());
        let invalid = [0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 1];
        assert!(fat_cpus(&invalid).is_none());
    }
}
