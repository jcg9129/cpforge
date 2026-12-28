//! Build-cache execution adapter. Consumers always retain job-local bindings.
use super::*;
use crate::storage::budget::{JobBudget, Reservation};
use crate::storage::build_cache as c;
use crate::storage::inputs::{CapturedSourceCopy, SourceRole};
use crate::supervisor::CancelToken;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub(crate) struct Capture {
    pub files: Vec<CapturedSourceCopy>,
    pub external: bool,
}

/// Owned read-only snapshot for the creation worker; it grants no consumer
/// capability and contains no borrowed planning probe.
#[derive(Clone, Debug)]
pub(crate) struct Plan {
    recipe: RunRecipe,
    build: ResolvedStage,
    run: Resolution,
    consumers: Vec<exec::DeferredStage>,
    root: PathBuf,
    required: Vec<PathBuf>,
    build_bytes: u64,
    capture: Option<Box<Capture>>,
}
impl From<&PendingBuild<'_>> for Plan {
    fn from(pending: &PendingBuild<'_>) -> Self {
        Self {
            recipe: pending.recipe.clone(),
            build: pending.build.clone(),
            run: pending.run.clone(),
            consumers: Vec::new(),
            root: pending.output_root().to_owned(),
            required: pending.required.clone(),
            build_bytes: pending.build_bytes,
            capture: pending.capture.clone(),
        }
    }
}
impl Plan {
    pub(crate) fn with_consumers(mut self, consumers: Vec<exec::DeferredStage>) -> Self {
        self.consumers = consumers;
        self
    }
    fn validated_stage(&self) -> Option<ResolvedStage> {
        let stage = match self.run.clone() {
            Resolution::Resolved(stage) => stage,
            Resolution::AwaitingProducer(stage) => stage.complete(&exec::NativeProbe).ok()?,
        };
        for consumer in &self.consumers {
            consumer.clone().complete(&exec::NativeProbe).ok()?;
        }
        Some(stage)
    }
    fn output_root(&self) -> &Path {
        &self.root
    }
}

#[derive(Debug)]
pub(crate) struct Attempt {
    pub guard: c::KeyGuard,
    pub recipe: c::Recipe,
    reservation: std::sync::Mutex<Reservation>,
}

#[derive(Debug)]
pub(crate) enum Decision {
    Skip(Option<&'static str>),
    Hit(Box<Attempt>, Box<c::VerifiedCopy>, Box<ResolvedStage>),
    Miss(Box<Attempt>, c::MissReason),
}

fn native(path: &Path) -> c::Native {
    let mut text = OsString::new();
    for component in path.components() {
        if !text.is_empty() {
            text.push("/");
        }
        text.push(component.as_os_str());
    }
    c::Native(text)
}
fn relative(file: &CapturedSourceCopy) -> c::Native {
    native(&file.problem_path.components().iter().collect::<PathBuf>())
}
fn join(root: &Path, path: &c::Native) -> PathBuf {
    Path::new(&path.0)
        .components()
        .fold(root.to_path_buf(), |p, c| p.join(c))
}
fn error() -> c::StoreError {
    c::Invalid::Malformed.into()
}

pub(crate) fn declaration(pending: &PendingBuild<'_>) -> Result<c::Declaration, c::StoreError> {
    plan_declaration(&Plan::from(pending))
}

fn plan_declaration(pending: &Plan) -> Result<c::Declaration, c::StoreError> {
    match &pending.recipe.target.artifacts {
        Some(Artifacts::File { .. }) => Ok(c::Declaration::File {
            name: native(
                pending
                    .recipe
                    .bindings
                    .artifact
                    .as_ref()
                    .ok_or_else(error)?
                    .strip_prefix(pending.output_root())
                    .map_err(|_| error())?,
            ),
        }),
        Some(Artifacts::Dir { .. }) => Ok(c::Declaration::Dir {
            required: pending
                .required
                .iter()
                .map(|path| {
                    path.strip_prefix(pending.output_root())
                        .map(native)
                        .map_err(|_| error())
                })
                .collect::<Result<_, _>>()?,
        }),
        None => Err(error()),
    }
}

/// Hash via the frozen absolute program selection, without another PATH search.
pub(crate) fn program_digest(stage: &ResolvedStage) -> Result<String, c::StoreError> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let exec::ResolvedCommand::Argv { program, .. } = &stage.command else {
        return Err(error());
    };
    let mut file = fs::File::open(&program.path)?;
    if !file.metadata()?.is_file() {
        return Err(error());
    }
    let mut hash = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn limits(stage: &ResolvedStage) -> Result<Vec<c::Limit>, c::StoreError> {
    use c::LimitKind as K;
    let mut result = Vec::new();
    for (kind, value) in [
        (K::AddressSpace, &stage.limits.address_space),
        (K::CgroupMemory, &stage.limits.cgroup_memory),
        (K::CgroupPids, &stage.limits.cgroup_pids),
        (K::CpuTime, &stage.limits.cpu_time),
        (K::JobCommit, &stage.limits.job_commit),
        (K::SampledMemory, &stage.limits.sampled_memory),
    ] {
        let Some(value) = value else {
            continue;
        };
        #[allow(unused_mut)] // Unix rounds byte limits to native pages.
        let mut normalised = value.value;
        #[cfg(unix)]
        if !matches!(kind, K::CpuTime | K::CgroupPids) {
            // SAFETY: sysconf reads the native page size and takes no pointers.
            let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
            normalised = crate::supervisor::normalise_limit(
                value.value,
                u64::try_from(page).map_err(|_| error())?,
                u64::MAX,
            )
            .map_err(|_| error())?;
        }
        result.push(c::Limit {
            kind,
            configured: value.value,
            normalised,
        });
    }
    result.sort_by_key(|limit| limit.kind.token());
    Ok(result)
}

fn recipe(
    pending: &Plan,
    store: &c::Store,
    policy: &crate::config::cache::Policy,
    output_events: bool,
    cancel: &CancelToken,
) -> Result<c::Recipe, c::StoreError> {
    let capture = pending.capture.as_ref().ok_or_else(error)?;
    let mut inputs = Vec::new();
    for file in &capture.files {
        let path = relative(file);
        if inputs.iter().any(|input: &c::Input| input.path == path) {
            continue;
        }
        let mut opened = fs::File::open(&file.copy_path)?;
        inputs.push(c::captured_input(
            path,
            &mut opened,
            false,
            file.len,
            cancel,
        )?);
    }
    inputs.sort_by_key(|input| crate::report::wire::native_bytes(&input.path.0));
    let source_paths: Vec<_> = pending
        .recipe
        .bindings
        .sources
        .iter()
        .map(|path| {
            capture
                .files
                .iter()
                .find(|file| &file.copy_path == path)
                .map(relative)
                .ok_or_else(error)
        })
        .collect::<Result<_, _>>()?;
    let declaration = plan_declaration(pending)?;
    let file = match &declaration {
        c::Declaration::File { name } => Some(name),
        _ => None,
    };
    let context = Context::target_build(
        &pending.recipe.target,
        pending.recipe.dirs.clone(),
        pending.recipe.bindings.clone(),
    )
    .map_err(|_| error())?;
    let argv = context.cache_arguments(&source_paths, file, pending.recipe.platform)?;
    let list = |files: &[crate::config::Sourced<crate::config::ProblemPath>]| {
        files
            .iter()
            .map(|file| native(&file.value.components().iter().collect::<PathBuf>()))
            .collect()
    };
    let lists = c::InputLists {
        sources: list(&pending.recipe.target.sources),
        support_files: list(&pending.recipe.target.support_files),
        solution_files: list(&pending.recipe.target.solution_files),
        assets: capture
            .files
            .iter()
            .filter(|file| file.role == SourceRole::Asset)
            .map(relative)
            .collect(),
    };
    let exec::ResolvedCommand::Argv { program, .. } = &pending.build.command else {
        return Err(error());
    };
    Ok(c::Recipe::from_stage(
        &pending.build.plan,
        c::ResolvedRecipeInputs {
            cache_root: c::Native(store.cache_root().as_os_str().to_owned()),
            salt: policy.salt.clone(),
            program: c::Native(program.path.as_os_str().to_owned()),
            program_sha256: program_digest(&pending.build)?,
            argv,
            final_environment: pending.build.environment.clone(),
            cache_env: policy.environment.clone(),
            limits: limits(&pending.build)?,
            output_events,
            declaration,
            language: c::Native(pending.recipe.target.language.value.clone().into()),
            profile: pending
                .recipe
                .target
                .profile
                .as_ref()
                .map(|p| p.value.clone()),
            entry: pending
                .recipe
                .target
                .entry
                .as_ref()
                .map(|entry| c::Native(entry.value.clone().into())),
            lists,
            inputs,
        },
    )?)
}

pub(crate) fn begin(
    pending: &Plan,
    workspace: &Path,
    policy: &crate::config::cache::Policy,
    budget: &Arc<JobBudget>,
    output_events: bool,
    cancel: &CancelToken,
) -> Result<Decision, c::StoreError> {
    if !policy.enabled {
        return Ok(Decision::Skip(None));
    }
    let eligibility = crate::config::cache::build_eligibility(
        pending.recipe.target.build.as_ref(),
        pending
            .capture
            .as_ref()
            .is_some_and(|capture| !capture.files.is_empty()),
        pending.recipe.target.artifacts.is_some(),
        pending
            .capture
            .as_ref()
            .is_some_and(|capture| capture.external),
    );
    if let Err(reason) = eligibility {
        return Ok(Decision::Skip(Some(reason)));
    }
    let store = c::Store::new(workspace, policy.bytes)?;
    let mut recipe = recipe(pending, &store, policy, output_events, cancel)?;
    for _ in 0..3 {
        let key = recipe.key()?;
        let guard = store.acquire(&key, Duration::from_secs(5), cancel)?;
        let current = program_digest(&pending.build)?;
        if current != recipe.program_sha256 {
            recipe.program_sha256 = current;
            continue;
        }
        // A miss copies nothing. Promise only the verified hit's actual bytes,
        // before lookup creates any destination files.
        let mut reservation = budget.reserve(0).expect("zero-byte reservation");
        remove_empty_output(pending.output_root())?;
        let lookup = guard.lookup(
            &recipe,
            pending.output_root(),
            pending.build_bytes,
            |bytes| {
                reservation = budget
                    .reserve(bytes)
                    .map_err(|error| c::StoreError::Destination(io::Error::other(error)))?;
                Ok(())
            },
        );
        let lookup = match lookup {
            Ok(c::Lookup::Hit(copy)) => {
                let current = match program_digest(&pending.build) {
                    Ok(current) => current,
                    Err(error) => {
                        restore_empty(pending, &mut reservation)?;
                        return Err(error);
                    }
                };
                if current != recipe.program_sha256 {
                    restore_empty(pending, &mut reservation)?;
                    recipe.program_sha256 = current;
                    continue;
                }
                if let Some(stage) = pending.validated_stage() {
                    return Ok(Decision::Hit(
                        Box::new(Attempt {
                            guard,
                            recipe,
                            reservation: std::sync::Mutex::new(reservation),
                        }),
                        copy,
                        Box::new(stage),
                    ));
                }
                // A verified artefact does not bypass today's generated-program
                // checks. Rebuild afresh so a failed check has actual producer
                // evidence, and can never be represented as a failed cache hit.
                Ok(c::Lookup::Miss(c::MissReason::Absent))
            }
            other => other,
        };
        restore_empty(pending, &mut reservation)?;
        return match lookup? {
            c::Lookup::Miss(reason) => Ok(Decision::Miss(
                Box::new(Attempt {
                    guard,
                    recipe,
                    reservation: std::sync::Mutex::new(reservation),
                }),
                reason,
            )),
            c::Lookup::Hit(_) => unreachable!(),
        };
    }
    Err(c::StoreError::Io(io::Error::other(
        "build executable keeps changing",
    )))
}

fn remove_empty_output(root: &Path) -> Result<(), c::StoreError> {
    match fs::remove_dir(root) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(c::StoreError::Destination(error)),
    }
}

/// Every fallback starts with an empty job output, including failures observed
/// after a successful copy. Keep the copy's reservation if removal fails.
fn restore_empty(pending: &Plan, reservation: &mut Reservation) -> Result<(), c::StoreError> {
    let root = pending.output_root();
    match fs::symlink_metadata(root) {
        Ok(_) => {
            let parent = root.parent().ok_or_else(error)?;
            if let Err(error) = storage::remove_owned_tree(parent, root) {
                let bytes = storage::measure_owned_tree(parent, root)
                    .map_or(reservation.bytes(), |measurement| measurement.bytes)
                    .min(reservation.bytes());
                let _ = reservation.commit(bytes);
                return Err(c::StoreError::Destination(io::Error::other(error)));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            let bytes = reservation.bytes();
            let _ = reservation.commit(bytes);
            return Err(c::StoreError::Destination(error));
        }
    }
    reservation.commit(0).expect("removed copy charge");
    fs::create_dir(root).map_err(c::StoreError::Destination)
}

/// Observe the original stable output before refusing an oversized copy. This
/// preserves missing-output and generated-program precedence over size failure.
pub(crate) fn overflow_post(pending: &PendingBuild<'_>, stable: &Path, bytes: u64) -> PostBuild {
    let mut post = PostBuild {
        output_too_large: Some((bytes, pending.build_bytes)),
        ..PostBuild::default()
    };
    for required in &pending.required {
        let relative = required
            .strip_prefix(pending.output_root())
            .expect("declared output");
        let path = relative
            .components()
            .fold(stable.to_path_buf(), |p, c| p.join(c));
        if let Err(kind) = inspect_output(stable.parent().expect("stable build root"), &path) {
            let observed = PostBuild::from_failure_kind(&kind, stable);
            post.missing_outputs.extend(observed.missing_outputs);
            post.invariant = post.invariant.or(observed.invariant);
        }
    }
    if let Resolution::AwaitingProducer(stage) = &pending.run {
        let probe = OutputProbe {
            job: pending.output_root(),
            stable,
        };
        if let Err(error) = stage.clone().complete(&probe) {
            let observed = PostBuild::from_failure_kind(
                &BuildFailureKind::GeneratedProgramNotLaunchable(error),
                pending.output_root(),
            );
            post.generated_program_invalid = observed.generated_program_invalid;
            post.invariant = post.invariant.or(observed.invariant);
        }
    }
    post
}
#[derive(Debug)]
struct OutputProbe<'a> {
    job: &'a Path,
    stable: &'a Path,
}
impl Probe for OutputProbe<'_> {
    fn probe(&self, path: &Path) -> io::Result<exec::ProbeResult> {
        match path.strip_prefix(self.job) {
            Ok(relative) => {
                let path = relative
                    .components()
                    .fold(self.stable.to_path_buf(), |p, c| p.join(c));
                exec::NativeProbe.probe(&path)
            }
            Err(_) => exec::NativeProbe.probe(path),
        }
    }
}

impl Attempt {
    pub(crate) fn copy_bytes(&self) -> u64 {
        self.reservation
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .bytes()
    }
    pub(crate) fn commit_copy(&self, bytes: u64) {
        self.reservation
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .commit(bytes)
            .expect("copy stays within reservation");
    }

    pub(crate) fn prepare(
        &self,
        pending: &mut PendingBuild<'_>,
        work: &c::WorkTree<'_>,
        budget: &Arc<JobBudget>,
        cancel: &CancelToken,
    ) -> Result<Reservation, c::StoreError> {
        let bytes = self
            .recipe
            .inputs
            .iter()
            .try_fold(0_u64, |sum, input| sum.checked_add(input.bytes))
            .ok_or_else(error)?;
        let mut reservation = budget
            .reserve(bytes)
            .map_err(|e| c::StoreError::Io(io::Error::other(e)))?;
        let prepared = self.prepare_stage(pending, work, cancel);
        let stage = match prepared {
            Ok(stage) => stage,
            Err(error) => {
                if storage::remove_owned_tree(
                    work.root().parent().ok_or_else(self::error)?,
                    work.root(),
                )
                .is_err()
                {
                    let _ = reservation.commit(bytes);
                }
                return Err(error);
            }
        };
        pending.producer = Some(Box::new(stage));
        Ok(reservation)
    }
    fn prepare_stage(
        &self,
        pending: &PendingBuild<'_>,
        work: &c::WorkTree<'_>,
        cancel: &CancelToken,
    ) -> Result<ResolvedStage, c::StoreError> {
        let capture = pending.capture.as_ref().ok_or_else(error)?;
        for input in &self.recipe.inputs {
            if cancel.is_cancelled() {
                return Err(c::StoreError::Cancelled);
            }
            let source = capture
                .files
                .iter()
                .find(|file| relative(file) == input.path)
                .ok_or_else(error)?;
            let destination = join(&work.inputs(), &input.path);
            copy_file(&source.copy_path, &destination, input.bytes, cancel)?;
            let mut opened = fs::File::open(&destination)?;
            if c::captured_input(input.path.clone(), &mut opened, false, input.bytes, cancel)?
                != *input
            {
                return Err(error());
            }
        }
        let mut stage = pending.build.clone();
        stage.set_cwd(work.cwd(), pending.recipe.platform);
        let exec::ResolvedCommand::Argv { args, .. } = &mut stage.command else {
            return Err(error());
        };
        *args = self
            .recipe
            .argv
            .iter()
            .map(|value| self.recipe.render(value))
            .collect::<Result<_, _>>()?;
        stage.shared_cwd = true;
        let arguments = ExpandedArguments::Argv(
            std::iter::once(PathBuf::from(&self.recipe.program.0).into_os_string())
                .chain(args.iter().cloned())
                .collect(),
        );
        crate::jobs::guard::check_cache_capture(
            &stage.plan,
            &arguments,
            &stage.cwd,
            pending.recipe.dirs.workspace.as_deref().ok_or_else(error)?,
            pending.outputs.area.parent().ok_or_else(error)?,
            work.root(),
            pending.recipe.platform,
        )
        .map_err(|_| error())?;
        Ok(stage)
    }
    pub(crate) fn unchanged(&self, pending: &PendingBuild<'_>) -> Result<bool, c::StoreError> {
        Ok(program_digest(&pending.build)? == self.recipe.program_sha256)
    }
    pub(crate) fn copy_output(
        &self,
        source: &Path,
        pending: &PendingBuild<'_>,
        budget: &Arc<JobBudget>,
        cancel: &CancelToken,
    ) -> Result<u64, c::StoreError> {
        let size = storage::measure_owned_tree(source.parent().ok_or_else(error)?, source)
            .map_err(|error| c::StoreError::Destination(io::Error::other(error)))?
            .bytes;
        if size > pending.build_bytes {
            return Err(error());
        }
        *self
            .reservation
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = budget
            .reserve(size)
            .map_err(|error| c::StoreError::Destination(io::Error::other(error)))?;
        let mut bytes = 0;
        copy_tree(source, pending.output_root(), size, &mut bytes, cancel)?;
        Ok(bytes)
    }
}
fn copy_file(
    source: &Path,
    destination: &Path,
    expected: u64,
    cancel: &CancelToken,
) -> Result<u64, c::StoreError> {
    use std::io::{Read, Write};
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut source = fs::File::open(source)?;
    let metadata = source.metadata()?;
    if !metadata.is_file() || metadata.len() != expected {
        return Err(io::Error::other("build copy source changed").into());
    }
    let mut destination = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)?;
    let bytes = copy_chunks(&mut (&mut source).take(expected), &mut destination, cancel)?;
    let mut extra = [0];
    if bytes != expected || source.read(&mut extra)? != 0 {
        return Err(io::Error::other("build copy source changed").into());
    }
    destination.flush()?;
    destination.set_permissions(metadata.permissions())?;
    Ok(bytes)
}
/// Keep cancellation responsive even while copying a single large file.
fn copy_chunks(
    source: &mut impl io::Read,
    destination: &mut impl io::Write,
    cancel: &CancelToken,
) -> Result<u64, c::StoreError> {
    let mut buffer = vec![0; 1024 * 1024];
    let mut bytes = 0;
    loop {
        if cancel.is_cancelled() {
            return Err(c::StoreError::Cancelled);
        }
        let read = source.read(&mut buffer)?;
        if read == 0 {
            return Ok(bytes);
        }
        destination.write_all(&buffer[..read])?;
        bytes += read as u64;
    }
}

fn copy_tree(
    source: &Path,
    destination: &Path,
    bound: u64,
    bytes: &mut u64,
    cancel: &CancelToken,
) -> Result<(), c::StoreError> {
    for entry in fs::read_dir(source)? {
        if cancel.is_cancelled() {
            return Err(c::StoreError::Cancelled);
        }
        let entry = entry?;
        let metadata = fs::symlink_metadata(entry.path())?;
        let destination = destination.join(entry.file_name());
        if storage::is_link(&metadata) || (!metadata.is_dir() && !metadata.is_file()) {
            // Such entries cannot enter a manifest. Preserve the ordinary
            // build's complete output without opening a special file or
            // following a link; digesting below will report it uncacheable.
            fs::rename(entry.path(), &destination).map_err(c::StoreError::Destination)?;
        } else if metadata.is_dir() {
            fs::create_dir(&destination).map_err(c::StoreError::Destination)?;
            copy_tree(&entry.path(), &destination, bound, bytes, cancel)?;
            fs::set_permissions(&destination, metadata.permissions())
                .map_err(c::StoreError::Destination)?;
        } else if metadata.is_file() {
            *bytes = bytes
                .checked_add(metadata.len())
                .filter(|bytes| *bytes <= bound)
                .ok_or_else(error)?;
            copy_file(&entry.path(), &destination, metadata.len(), cancel).map_err(|error| {
                match error {
                    c::StoreError::Io(error) => c::StoreError::Destination(error),
                    other => other,
                }
            })?;
        }
    }
    fs::set_permissions(destination, fs::metadata(source)?.permissions())
        .map_err(c::StoreError::Destination)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_output_can_be_absent_or_empty_but_never_replace_a_file() {
        let root = std::env::current_dir()
            .unwrap()
            .join(format!(".lookup-output-{}", BuildId::generate().unwrap()));
        remove_empty_output(&root).unwrap();
        fs::create_dir(&root).unwrap();
        remove_empty_output(&root).unwrap();
        assert!(!root.exists());
        fs::write(&root, b"keep").unwrap();
        assert!(matches!(
            remove_empty_output(&root),
            Err(c::StoreError::Destination(_))
        ));
        assert_eq!(fs::read(&root).unwrap(), b"keep");
        fs::remove_file(root).unwrap();
    }

    #[test]
    fn large_file_copy_checks_cancellation_between_bounded_chunks() {
        struct CancellingWriter {
            cancel: CancelToken,
            bytes: usize,
        }
        impl io::Write for CancellingWriter {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.bytes += bytes.len();
                self.cancel.cancel();
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let cancel = CancelToken::new();
        let mut destination = CancellingWriter {
            cancel: cancel.clone(),
            bytes: 0,
        };
        let mut source = io::Read::take(io::repeat(7), 4 * 1024 * 1024);
        assert!(matches!(
            copy_chunks(&mut source, &mut destination, &cancel),
            Err(c::StoreError::Cancelled)
        ));
        assert_eq!(destination.bytes, 1024 * 1024);
        // Cancellation before the first chunk writes no bytes.
        destination.bytes = 0;
        assert!(matches!(
            copy_chunks(&mut source, &mut destination, &cancel),
            Err(c::StoreError::Cancelled)
        ));
        assert_eq!(destination.bytes, 0);
    }

    #[test]
    fn copy_chunks_preserves_short_final_chunk() {
        let source = vec![7; 1024 * 1024 + 19];
        let mut destination = Vec::new();
        assert_eq!(
            copy_chunks(
                &mut source.as_slice(),
                &mut destination,
                &CancelToken::new()
            )
            .unwrap(),
            source.len() as u64
        );
        assert_eq!(source, destination);
    }
}
