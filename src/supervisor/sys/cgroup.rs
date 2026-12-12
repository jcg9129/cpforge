//! Delegated cgroup v2 ownership. No kernel-version assumptions or spawn-then-move.
use crate::storage::budget::Reservation;
use crate::storage::job::{JobOwner, ProbeOutcome};
use crate::supervisor::{
    Cleanup, Completeness, InstalledLimit, LocalLimit, MemoryEvidence, MetricKind, NotStarted,
    RootOutcome, SpawnOptions, SwapLimit, UnverifiedReason,
};
use std::ffi::{CString, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

const MARKER: &str = "cgroup-owner.json";
const MAX_WALK: usize = 65_536;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Base {
    mount_id: u64,
    mount_root: PathBuf,
    own: PathBuf,
    hierarchy: PathBuf,
}

#[derive(Debug)]
struct Owner {
    base: Base,
    directory: File,
    // The marker's job lease outlives all leaves and the resident supervisor.
    _lease: JobOwner,
    next: u64,
    migrated: bool,
    memory_enabled: bool,
    memory_reason: Option<&'static str>,
}

#[derive(Debug, Default)]
struct State {
    attempted: bool,
    base: Option<Base>,
    owner: Option<Owner>,
    failure: Option<&'static str>,
    lease: Option<JobOwner>,
    marker_owned: bool,
    marker_bytes: u64,
    marker_reservation: Option<Reservation>,
    created_owner: bool,
    unopened_leaves: Vec<String>,
    leaves: Vec<Arc<RunCgroup>>,
}
static STATE: Mutex<State> = Mutex::new(State {
    attempted: false,
    base: None,
    owner: None,
    failure: None,
    lease: None,
    marker_owned: false,
    marker_bytes: 0,
    marker_reservation: None,
    created_owner: false,
    unopened_leaves: Vec::new(),
    leaves: Vec::new(),
});

// Subprocess-only injection, matching the storage hooks' opt-in feature boundary.
pub(in crate::supervisor) fn fault(name: &str) -> bool {
    #[cfg(feature = "storage-test-hooks")]
    {
        std::env::var("CPF_STORAGE_CGROUP_FAULT")
            .is_ok_and(|value| value.split(',').any(|part| part == name))
    }
    #[cfg(not(feature = "storage-test-hooks"))]
    {
        let _ = name;
        false
    }
}

static SIGNALS: Mutex<Vec<Weak<RunCgroup>>> = Mutex::new(Vec::new());

fn invalid() -> io::Error {
    io::Error::from_raw_os_error(libc::EINVAL)
}
fn missing() -> io::Error {
    io::Error::from_raw_os_error(libc::ENOENT)
}
fn path_bytes(input: &[u8]) -> io::Result<PathBuf> {
    let mut bytes = Vec::new();
    let mut index = 0;
    while index < input.len() {
        if input[index] == b'\\' {
            let octal = input.get(index + 1..index + 4).ok_or_else(invalid)?;
            if !octal.iter().all(|byte| matches!(byte, b'0'..=b'7')) {
                return Err(invalid());
            }
            let byte = u16::from(octal[0] - b'0') * 64
                + u16::from(octal[1] - b'0') * 8
                + u16::from(octal[2] - b'0');
            bytes.push(u8::try_from(byte).map_err(|_| invalid())?);
            index += 4;
        } else {
            bytes.push(input[index]);
            index += 1;
        }
    }
    if bytes.contains(&0) {
        return Err(invalid());
    }
    let path = PathBuf::from(OsString::from_vec(bytes));
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
    {
        return Err(invalid());
    }
    Ok(path)
}
fn hierarchy_path(cgroup: &[u8]) -> io::Result<PathBuf> {
    let mut paths = cgroup
        .split(|byte| *byte == b'\n')
        .filter_map(|line| line.strip_prefix(b"0::"));
    let value = paths.next().ok_or_else(missing)?;
    if paths.next().is_some() || value.contains(&0) {
        return Err(invalid());
    }
    // cgroup paths are literal native bytes; only mountinfo uses octal escapes.
    let path = PathBuf::from(OsString::from_vec(value.to_vec()));
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(invalid());
    }
    Ok(path)
}
fn parse_base(cgroup: &[u8], mountinfo: &[u8]) -> io::Result<Base> {
    let hierarchy = hierarchy_path(cgroup)?;
    let mut candidates = Vec::new();
    for line in mountinfo.split(|byte| *byte == b'\n') {
        let fields: Vec<_> = line
            .split(|byte| byte.is_ascii_whitespace())
            .filter(|field| !field.is_empty())
            .collect();
        let Some(separator) = fields.iter().position(|field| *field == b"-") else {
            continue;
        };
        if fields.get(separator + 1).copied() != Some(b"cgroup2".as_slice()) {
            continue;
        }
        if separator < 6 {
            return Err(invalid());
        }
        let mount_root = path_bytes(fields[3])?;
        let mount = path_bytes(fields[4])?;
        let Ok(relative) = hierarchy.strip_prefix(&mount_root) else {
            continue;
        };
        let mut own = mount;
        for component in relative.components() {
            own.push(component);
        }
        candidates.push(Base {
            mount_id: number(std::str::from_utf8(fields[0]).map_err(|_| invalid())?)?,
            mount_root,
            own,
            hierarchy: hierarchy.clone(),
        });
    }
    // Prefer the most specific visible mount; never guess /sys/fs/cgroup.
    candidates
        .into_iter()
        .max_by_key(|base| base.mount_root.components().count())
        .ok_or_else(missing)
}
fn resolve() -> io::Result<Base> {
    parse_base(
        &fs::read("/proc/self/cgroup")?,
        &fs::read("/proc/self/mountinfo")?,
    )
}
fn directory(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
}
fn child(dir: &File, name: &str) -> PathBuf {
    PathBuf::from("/proc")
        .join("self")
        .join("fd")
        .join(dir.as_raw_fd().to_string())
        .join(name)
}
fn read(dir: &File, name: &str) -> io::Result<String> {
    let mut value = String::new();
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(child(dir, name))?
        .take(1024 * 1024)
        .read_to_string(&mut value)?;
    Ok(value)
}
fn writable(dir: &File, name: &str) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(child(dir, name))
}
fn write(dir: &File, name: &str, value: &[u8]) -> io::Result<()> {
    // cgroup control writes are transactions; never turn a short write into a second command.
    let mut file = writable(dir, name)?;
    loop {
        match file.write(value) {
            Ok(count) if count == value.len() => return Ok(()),
            Ok(_) => return Err(io::Error::from_raw_os_error(libc::EIO)),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
}
fn number(value: &str) -> io::Result<u64> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid());
    }
    value.parse().map_err(|_| invalid())
}
fn wire_number(value: &str) -> io::Result<u64> {
    let number = number(value)?;
    if number.to_string() != value {
        return Err(invalid());
    }
    Ok(number)
}
fn boot_uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(i, byte)| {
            if [8, 13, 18, 23].contains(&i) {
                byte == b'-'
            } else {
                byte.is_ascii_digit() || matches!(byte, b'a'..=b'f')
            }
        })
}
fn counter(value: &str, key: &str) -> io::Result<u64> {
    let mut result = None;
    for line in value.lines() {
        let mut fields = line.split_whitespace();
        if fields.next() == Some(key) {
            let number = number(fields.next().ok_or_else(invalid)?)?;
            if fields.next().is_some() || result.replace(number).is_some() {
                return Err(invalid());
            }
        }
    }
    result.ok_or_else(invalid)
}
fn populated(dir: &File) -> io::Result<bool> {
    match counter(&read(dir, "cgroup.events")?, "populated")? {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(invalid()),
    }
}
fn reason(error: &io::Error) -> &'static str {
    if error.kind() == io::ErrorKind::NotFound {
        "interface_unavailable"
    } else {
        "accounting_failed"
    }
}
fn delegation(base: &Base, initialized: bool, controller: &str) -> io::Result<File> {
    let own = ownership_delegation(base, initialized)?;
    if !read(&own, "cgroup.controllers")?
        .split_whitespace()
        .any(|c| c == controller)
    {
        return Err(io::Error::from_raw_os_error(libc::EACCES));
    }
    Ok(own)
}
fn ownership_delegation(base: &Base, initialized: bool) -> io::Result<File> {
    let own = directory(&base.own)?;
    // Opening delegation files for writing probes permission without changing them.
    drop(writable(&own, "cgroup.subtree_control")?);
    drop(writable(&own, "cgroup.procs")?);
    if !initialized {
        let pids = read(&own, "cgroup.procs")?;
        let pids: Vec<u32> = pids
            .split_whitespace()
            .map(str::parse)
            .collect::<Result<_, _>>()
            .map_err(|_| invalid())?;
        if pids != [std::process::id()] {
            return Err(io::Error::from_raw_os_error(libc::EBUSY));
        }
    }
    // Directory write/search access is required to create our owner node.
    let path = CString::new(base.own.as_os_str().as_bytes()).map_err(|_| invalid())?;
    // SAFETY: the path is NUL terminated; faccessat only checks effective access.
    if unsafe {
        libc::faccessat(
            libc::AT_FDCWD,
            path.as_ptr(),
            libc::W_OK | libc::X_OK,
            libc::AT_EACCESS,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(own)
}

fn probe_failure(memory: bool) -> Option<(&'static str, i32)> {
    if fault("probe_no_v2")
        || fault("probe_shared")
        || fault("probe_read_only")
        || (memory && fault("probe_missing_memory"))
    {
        Some(("not_delegated", libc::EACCES))
    } else if memory && fault("probe_missing_events") {
        Some(("interface_unavailable", libc::ENOENT))
    } else {
        None
    }
}
fn interfaces(controls: &File, peak: bool) -> io::Result<()> {
    // The manager retains ownership of controller settings at the delegation
    // root. Only require their availability here; our children own settings.
    read(controls, "memory.max")?;
    read(controls, "memory.oom.group")?;
    let events = read(controls, "memory.events.local")?;
    counter(&events, "oom")?;
    counter(&events, "oom_kill")?;
    if peak {
        number(read(controls, "memory.peak")?.trim())?;
    }
    Ok(())
}

fn owned_interfaces(controls: &File, peak: bool) -> io::Result<()> {
    interfaces(controls, peak)?;
    drop(writable(controls, "memory.max")?);
    drop(writable(controls, "memory.oom.group")?);
    Ok(())
}

/// Read-only planning and doctor probe, always against the original delegation.
pub(in crate::supervisor) fn probe(peak: bool) -> Result<(), String> {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(failure) = state.failure {
        return Err(failure.into());
    }
    let base = match &state.base {
        Some(base) => base.clone(),
        None => resolve().map_err(|_| "not_delegated".to_string())?,
    };
    if let Some((reason, _)) = probe_failure(true) {
        return Err(reason.into());
    }
    if peak && fault("missing_peak") {
        return Err("interface_unavailable".into());
    }
    let own = delegation(&base, state.owner.is_some(), "memory")
        .map_err(|_| "not_delegated".to_string())?;
    let check = (|| -> io::Result<()> {
        interfaces(&own, peak)?;
        if let Some(owner) = &state.owner {
            drop(writable(&owner.directory, "cgroup.procs")?);
            drop(writable(&owner.directory, "cgroup.subtree_control")?);
            owned_interfaces(&owner.directory, peak)?;
        }
        Ok(())
    })();
    state.base = Some(base);
    check.map_err(|error| reason(&error).into())
}

fn pids_events(dir: &File) -> io::Result<(u64, crate::supervisor::PidsScope)> {
    use crate::supervisor::PidsScope;
    // Only absence permits fallback. Existing-but-unreadable local counters
    // must never be replaced by a different accounting scope.
    match read(dir, "pids.events.local") {
        Ok(value) => Ok((counter(&value, "max")?, PidsScope::Local)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok((
            counter(&read(dir, "pids.events")?, "max")?,
            PidsScope::Hierarchical,
        )),
        Err(error) => Err(error),
    }
}
fn pids_interfaces(dir: &File, owned: bool) -> io::Result<()> {
    let max = read(dir, "pids.max")?;
    if max.trim() != "max" {
        number(max.trim())?;
    }
    pids_events(dir)?;
    if owned {
        drop(writable(dir, "pids.max")?);
    }
    Ok(())
}

pub(in crate::supervisor) fn probe_pids() -> Result<(), String> {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(failure) = state.failure {
        return Err(failure.into());
    }
    if fault("probe_missing_pids")
        || fault("probe_no_v2")
        || fault("probe_shared")
        || fault("probe_read_only")
    {
        return Err("not_delegated".into());
    }
    let base = state
        .base
        .clone()
        .map_or_else(resolve, Ok)
        .map_err(|_| "not_delegated".to_string())?;
    let own = delegation(&base, state.owner.is_some(), "pids")
        .map_err(|_| "not_delegated".to_string())?;
    pids_interfaces(&own, false).map_err(|e| reason(&e).to_string())?;
    if let Some(owner) = &state.owner {
        drop(
            writable(&owner.directory, "cgroup.subtree_control")
                .map_err(|_| "not_delegated".to_string())?,
        );
    }
    state.base = Some(base);
    Ok(())
}

fn enable_controller(own: &File, owner: &File, controller: &str) -> io::Result<()> {
    if fault("enable")
        || fault(if controller == "memory" {
            "enable_memory"
        } else {
            "enable_pids"
        })
    {
        return Err(io::Error::from_raw_os_error(libc::EPERM));
    }
    let command = format!("+{controller}");
    write(own, "cgroup.subtree_control", command.as_bytes())?;
    if controller == "memory" {
        owned_interfaces(owner, false)?;
    } else {
        pids_interfaces(owner, true)?;
    }
    write(owner, "cgroup.subtree_control", command.as_bytes())
}

fn enable_both(own: &File, owner: &File) -> io::Result<()> {
    if fault("enable") || fault("enable_memory") || fault("enable_pids") {
        return Err(io::Error::from_raw_os_error(libc::EPERM));
    }
    // Required memory+pids requests enable both in the same transaction at
    // each empty internal node. Neither controller is enabled on run leaves.
    write(own, "cgroup.subtree_control", b"+memory +pids")?;
    owned_interfaces(owner, false)?;
    pids_interfaces(owner, true)?;
    write(owner, "cgroup.subtree_control", b"+memory +pids")
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Marker {
    version: u32,
    uid: u32,
    pid: u32,
    start_time_ticks: String,
    boot_id: String,
    mount_id: String,
    mount_root: NativePath,
    owner_path: NativePath,
}
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum NativePath {
    Utf8 { utf8: String },
    Bytes { bytes_b64: String },
}
impl NativePath {
    fn new(path: &Path) -> Self {
        match path
            .to_str()
            .filter(|s| !s.chars().any(|c| c <= '\u{1f}' || c == '\u{7f}'))
        {
            Some(value) => Self::Utf8 { utf8: value.into() },
            None => Self::Bytes {
                bytes_b64: crate::report::wire::base64(path.as_os_str().as_bytes()),
            },
        }
    }
    fn path(&self) -> io::Result<PathBuf> {
        let bytes = serde_json::to_vec(self).map_err(io::Error::other)?;
        crate::report::wire::decode_native(&bytes)
            .map(PathBuf::from)
            .map_err(|_| invalid())
    }
}
fn start(pid: u32) -> io::Result<u64> {
    let stat = fs::read(PathBuf::from("/proc").join(pid.to_string()).join("stat"))?;
    let end = stat
        .iter()
        .rposition(|byte| *byte == b')')
        .ok_or_else(invalid)?;
    let value = stat[end + 1..]
        .split(|byte| byte.is_ascii_whitespace())
        .filter(|field| !field.is_empty())
        .nth(19)
        .ok_or_else(invalid)?;
    number(std::str::from_utf8(value).map_err(|_| invalid())?)
}
fn boot() -> io::Result<String> {
    let value = fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
    let value = value.trim();
    if !boot_uuid(value) {
        return Err(invalid());
    }
    Ok(value.into())
}
fn make_marker(
    base: &Base,
    path: &Path,
    lease: &JobOwner,
    owned: &mut bool,
    reservation: &mut Option<Reservation>,
    retained: &mut u64,
) -> io::Result<()> {
    let marker = Marker {
        version: 1,
        // SAFETY: geteuid takes no pointers and has no failure return.
        uid: unsafe { libc::geteuid() },
        pid: std::process::id(),
        start_time_ticks: start(std::process::id())?.to_string(),
        boot_id: boot()?,
        mount_id: base.mount_id.to_string(),
        mount_root: NativePath::new(&base.mount_root),
        owner_path: NativePath::new(path),
    };
    let bytes = serde_json::to_vec(&marker).map_err(io::Error::other)?;
    if bytes.len() > 4096 {
        return Err(io::Error::from_raw_os_error(libc::E2BIG));
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(lease.directory().join(MARKER))?;
    *owned = true;
    let result = file.write_all(&bytes).and_then(|()| file.sync_all());
    *retained = file.metadata()?.len();
    if let Some(reservation) = reservation {
        reservation
            .commit(*retained)
            .map_err(|_| io::Error::from_raw_os_error(libc::EOVERFLOW))?;
    }
    result
}
fn subdirectories(dir: &File) -> io::Result<Vec<(OsString, File)>> {
    let mut result = Vec::new();
    for (index, entry) in fs::read_dir(child(dir, "."))?.enumerate() {
        if index == MAX_WALK {
            return Err(io::Error::from_raw_os_error(libc::E2BIG));
        }
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            result.push((entry.file_name(), directory(&entry.path())?));
        }
    }
    Ok(result)
}
fn remove_empty(dir: &File, budget: &mut usize) -> io::Result<()> {
    let mut pending = vec![(dir.try_clone()?, false)];
    while let Some((node, visited)) = pending.pop() {
        if visited {
            for (name, _) in subdirectories(&node)? {
                fs::remove_dir(child(&node, ".").join(name))?;
            }
            continue;
        }
        *budget = budget.checked_sub(1).ok_or_else(invalid)?;
        if populated(&node)? {
            return Err(io::Error::from_raw_os_error(libc::EBUSY));
        }
        let children = subdirectories(&node)?;
        pending.push((node, true));
        for (_, child) in children {
            pending.push((child, false));
        }
    }
    Ok(())
}

fn recover(base: &Base, lease: &JobOwner) -> io::Result<()> {
    let Some(jobs) = lease.directory().parent() else {
        return Ok(());
    };
    let boot = boot()?;
    for entry in fs::read_dir(jobs)?.take(MAX_WALK) {
        let entry = entry?;
        if !entry.file_type()?.is_dir() || entry.path() == lease.directory() {
            continue;
        }
        let ProbeOutcome::Acquired(_lock) = crate::storage::job::probe(entry.path()) else {
            continue;
        };
        let marker_path = entry.path().join(MARKER);
        let attempt = (|| -> io::Result<()> {
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
                .open(&marker_path)?;
            let metadata = file.metadata()?;
            // SAFETY: geteuid has no pointer arguments.
            if !metadata.is_file()
                || metadata.uid() != unsafe { libc::geteuid() }
                || metadata.len() > 4096
            {
                return Err(invalid());
            }
            let marker: Marker =
                serde_json::from_reader(file.take(4097)).map_err(io::Error::other)?;
            let path = marker.owner_path.path()?;
            if marker.version != 1
                || marker.uid != metadata.uid()
                || marker.mount_id != base.mount_id.to_string()
                || marker.mount_root.path()? != base.mount_root
                || path.parent() != Some(base.own.as_path())
                || path.file_name() != Some(std::ffi::OsStr::new(&format!("cpf-{}", marker.pid)))
                || marker.pid == 0
                || !boot_uuid(&marker.boot_id)
                || wire_number(&marker.start_time_ticks).is_err()
            {
                return Err(invalid());
            }
            if marker.boot_id == boot {
                // Even a reused live pid is conservatively left alone.
                match start(marker.pid) {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                    _ => return Err(io::Error::from_raw_os_error(libc::EBUSY)),
                }
            }
            let dir = directory(&path)?;
            if dir.metadata()?.uid() != marker.uid {
                return Err(invalid());
            }
            let mut budget = MAX_WALK;
            remove_empty(&dir, &mut budget)?;
            fs::remove_dir(&path)?;
            fs::remove_file(&marker_path)
        })();
        // Foreign, busy, malformed and uncertain trees are never adopted or killed.
        let _ = attempt;
    }
    Ok(())
}

fn initialize(
    state: &mut State,
    lease: &JobOwner,
    reservation: Option<Reservation>,
    memory_required: bool,
    pids_required: bool,
) -> io::Result<()> {
    if let Some((reason, errno)) = probe_failure(memory_required) {
        state.failure = Some(reason);
        return Err(io::Error::from_raw_os_error(errno));
    }
    let base = state.base.clone().map_or_else(resolve, Ok)?;
    let own = if pids_required {
        delegation(&base, false, "pids")?
    } else if memory_required {
        delegation(&base, false, "memory")?
    } else {
        ownership_delegation(&base, false)?
    };
    if pids_required {
        pids_interfaces(&own, false)?;
    }
    let mut memory_reason = None;
    let memory_probe = if fault("probe_missing_memory") {
        memory_reason = Some("not_delegated");
        Err(io::Error::from_raw_os_error(libc::EACCES))
    } else if fault("probe_missing_events") {
        Err(missing())
    } else {
        match delegation(&base, false, "memory") {
            Ok(dir) => interfaces(&dir, false),
            Err(error) => {
                memory_reason = Some("not_delegated");
                Err(error)
            }
        }
    };
    if memory_required {
        if let Err(error) = &memory_probe {
            state.failure = Some(memory_reason.unwrap_or_else(|| reason(error)));
            return Err(io::Error::from_raw_os_error(
                error.raw_os_error().unwrap_or(libc::EIO),
            ));
        }
    }
    state.failure = Some("accounting_failed");
    let name = format!("cpf-{}", std::process::id());
    let path = base.own.join(&name);
    if lease.budget().is_some() && reservation.is_none() {
        return Err(io::Error::from_raw_os_error(libc::ENOSPC));
    }
    state.marker_reservation = reservation;
    make_marker(
        &base,
        &path,
        lease,
        &mut state.marker_owned,
        &mut state.marker_reservation,
        &mut state.marker_bytes,
    )?;
    // Retain the lease before the first mutation, including every failure path.
    state.base = Some(base.clone());
    recover(&base, lease)?;
    let dir_path = child(&own, &name);
    if let Err(error) = fs::create_dir(&dir_path) {
        // Nothing under this name was created by us; retire only our marker.
        if fs::remove_file(lease.directory().join(MARKER)).is_ok() {
            state.marker_owned = false;
            if let Some(budget) = lease.budget() {
                let _ = budget.release_retained(state.marker_bytes);
            }
            state.marker_bytes = 0;
        }
        return Err(error);
    }
    state.created_owner = true;
    if fault("owner_open") {
        return Err(io::Error::from_raw_os_error(libc::EPERM));
    }
    let dir = directory(&dir_path)?;
    state.owner = Some(Owner {
        base,
        directory: dir,
        _lease: lease.clone(),
        next: 0,
        migrated: false,
        memory_enabled: false,
        memory_reason: None,
    });
    let owner = state.owner.as_mut().unwrap();
    fs::create_dir(child(&owner.directory, "supervisor"))?;
    let supervisor = directory(&child(&owner.directory, "supervisor"))?;
    if fault("migrate") {
        return Err(io::Error::from_raw_os_error(libc::EPERM));
    }
    write(&supervisor, "cgroup.procs", b"0")?;
    owner.migrated = true;
    if memory_required && pids_required {
        enable_both(&own, &owner.directory)?;
        owner.memory_enabled = true;
        return Ok(());
    }
    if pids_required {
        enable_controller(&own, &owner.directory, "pids")?;
    }
    match memory_probe.and_then(|()| enable_controller(&own, &owner.directory, "memory")) {
        Ok(()) => owner.memory_enabled = true,
        Err(error) if !memory_required => {
            // Memory availability must not poison ownership or a later pids request.
            owner.memory_reason = Some(memory_reason.unwrap_or_else(|| reason(&error)))
        }
        Err(error) => return Err(error),
    }
    Ok(())
}

#[derive(Debug)]
pub(in crate::supervisor) struct RunCgroup {
    directory: File,
    parent: File,
    name: String,
    hierarchy: PathBuf,
    no_kill: bool,
    walk: Mutex<Option<KillWalk>>,
    kill_requested: AtomicBool,
    finished: AtomicBool,
    kill_error: Mutex<Option<i32>>,
    memory_enabled: AtomicBool,
    pids_enabled: bool,
}
#[derive(Debug)]
struct KillWalk {
    stack: Vec<WalkNode>,
    remaining: usize,
}
#[derive(Debug)]
struct WalkNode {
    _directory: File,
    children: fs::ReadDir,
    pids: Vec<i32>,
}
impl WalkNode {
    fn open(directory: File) -> io::Result<Self> {
        let pids = read(&directory, "cgroup.procs")?
            .split_whitespace()
            .map(|pid| {
                pid.parse::<i32>()
                    .ok()
                    .filter(|pid| *pid > 0)
                    .ok_or_else(invalid)
            })
            .collect::<io::Result<Vec<_>>>()?;
        let children = fs::read_dir(child(&directory, "."))?;
        Ok(Self {
            _directory: directory,
            children,
            pids,
        })
    }
}
impl RunCgroup {
    pub(in crate::supervisor) fn placement(&self) -> io::Result<File> {
        writable(&self.directory, "cgroup.procs")
    }
    pub(in crate::supervisor) fn pids_note(&self) -> Option<crate::supervisor::Note> {
        if !self.pids_enabled {
            return None;
        }
        let (count, scope) = pids_events(&self.directory).ok()?;
        (count > 0).then(|| crate::supervisor::Note::PidsLimitHit {
            count,
            scope,
            provisional: !matches!(populated(&self.directory), Ok(false)),
        })
    }
    pub(in crate::supervisor) fn evidence(&self) -> MemoryEvidence {
        if !self.memory_enabled.load(Ordering::Acquire) {
            return MemoryEvidence::NoCgroup;
        }
        if fault("events_kill_only") {
            return MemoryEvidence::LocalEvents {
                oom: 0,
                oom_kill: 1,
            };
        }
        if fault("events_oom_only") {
            return MemoryEvidence::LocalEvents {
                oom: 1,
                oom_kill: 0,
            };
        }
        if fault("events_zero") {
            return MemoryEvidence::LocalEvents {
                oom: 0,
                oom_kill: 0,
            };
        }
        if fault("missing_events") {
            return MemoryEvidence::EventsUnavailable;
        }
        if fault("unreadable_events") {
            return MemoryEvidence::EventsUnreadable;
        }
        match read(&self.directory, "memory.events.local") {
            Ok(value) => match (counter(&value, "oom"), counter(&value, "oom_kill")) {
                (Ok(oom), Ok(oom_kill)) => MemoryEvidence::LocalEvents { oom, oom_kill },
                _ => MemoryEvidence::EventsUnreadable,
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                MemoryEvidence::EventsUnavailable
            }
            Err(_) => MemoryEvidence::EventsUnreadable,
        }
    }
    pub(in crate::supervisor) fn method(&self) -> &'static str {
        if self.no_kill
            || fault("no_kill")
            || fs::symlink_metadata(child(&self.directory, "cgroup.kill"))
                .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
        {
            "cgroup_recursive_kill"
        } else {
            "cgroup_kill"
        }
    }
    /// Force exit performs only the constant-time interface write.
    pub(in crate::supervisor) fn force_kill(&self) {
        let _ = write(&self.directory, "cgroup.kill", b"1");
    }
    pub(in crate::supervisor) fn kill(&self) -> io::Result<()> {
        self.kill_requested.store(true, Ordering::Release);
        let result = if fault("no_kill_effect") {
            Ok(())
        } else if self.method() == "cgroup_kill" {
            write(&self.directory, "cgroup.kill", b"1")
        } else {
            self.recursive_kill(Instant::now() + std::time::Duration::from_millis(10))
        };
        if let Err(error) = &result {
            self.kill_error
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_or_insert(error.raw_os_error().unwrap_or(libc::EIO));
        }
        result
    }
    fn recursive_kill(&self, deadline: Instant) -> io::Result<()> {
        let mut walk = self.walk.lock().unwrap_or_else(|e| e.into_inner());
        if walk.is_none() {
            *walk = Some(KillWalk {
                stack: vec![WalkNode::open(self.directory.try_clone()?)?],
                remaining: MAX_WALK - 1,
            });
        }
        let current = walk.as_mut().unwrap();
        while Instant::now() < deadline {
            let Some(node) = current.stack.last_mut() else {
                *walk = None;
                return Ok(());
            };
            if let Some(pid) = node.pids.pop() {
                self.kill_member(pid)?;
                continue;
            }
            match node.children.next() {
                Some(Ok(entry)) => {
                    match entry.file_type() {
                        Ok(kind) if kind.is_dir() => (),
                        Ok(_) => continue,
                        Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                        Err(error) => return Err(error),
                    }
                    current.remaining = current.remaining.checked_sub(1).ok_or_else(invalid)?;
                    let next = directory(&entry.path()).and_then(WalkNode::open);
                    match next {
                        Ok(next) => current.stack.push(next),
                        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                        Err(error) => return Err(error),
                    }
                }
                Some(Err(error)) if error.kind() == io::ErrorKind::NotFound => (),
                Some(Err(error)) => return Err(error),
                None => {
                    current.stack.pop();
                }
            }
        }
        // Resume this walk at the next cleanup poll, then start a fresh walk.
        Ok(())
    }
    fn kill_member(&self, pid: i32) -> io::Result<()> {
        // SAFETY: pidfd_open pins an identity without consuming child state.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        if fd == -1 {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(libc::ESRCH) {
                Ok(())
            } else {
                Err(error)
            };
        }
        // SAFETY: successful pidfd_open returned a new owned fd.
        let fd = unsafe { File::from_raw_fd(fd as i32) };
        // fdinfo expresses the pinned identity in this procfs instance's PID
        // namespace, which need not be the namespace used by cgroup.procs.
        let info = fs::read_to_string(
            PathBuf::from("/proc")
                .join("self")
                .join("fdinfo")
                .join(fd.as_raw_fd().to_string()),
        )?;
        let proc_pid = info
            .lines()
            .find_map(|line| line.strip_prefix("Pid:"))
            .ok_or_else(invalid)?
            .trim()
            .parse::<i32>()
            .map_err(|_| invalid())?;
        if proc_pid == -1 {
            return Ok(()); // Pinned process has already gone.
        }
        if proc_pid <= 0 {
            return Err(invalid());
        }
        // Re-read membership while pinned; a departed process is never signalled.
        let group = match fs::read(
            PathBuf::from("/proc")
                .join(proc_pid.to_string())
                .join("cgroup"),
        ) {
            Ok(group) => group,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        if !hierarchy_path(&group)?.starts_with(&self.hierarchy) {
            return Ok(());
        }
        // SAFETY: fd pins the observed member; null siginfo requests SIGKILL.
        if unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                fd.as_raw_fd(),
                libc::SIGKILL,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        } == -1
        {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::ESRCH) {
                return Err(error);
            }
        }
        Ok(())
    }
    pub(in crate::supervisor) fn poll(&self, deadline: Instant) -> Option<Cleanup> {
        match populated(&self.directory) {
            Ok(false) => Some(Cleanup::Confirmed),
            Ok(true) if Instant::now() >= deadline => Some(Cleanup::Incomplete { survivors: 1 }),
            Ok(true) => {
                if self.method() == "cgroup_recursive_kill" {
                    let _ = self.kill();
                }
                None
            }
            Err(error) => Some(Cleanup::Unverified {
                reason: if error.raw_os_error() == Some(libc::EINVAL) {
                    UnverifiedReason::Malformed
                } else {
                    UnverifiedReason::Io
                },
            }),
        }
    }
    fn peak(&self, confirmed: bool) -> io::Result<u64> {
        if fault("partial_peak") && !confirmed {
            // Make a stale partial read distinguishable after transfer.
            return Ok(1);
        }
        if fault("missing_peak") {
            return Err(missing());
        }
        if fault("unreadable_peak") {
            return Err(io::Error::from_raw_os_error(libc::EIO));
        }
        number(read(&self.directory, "memory.peak")?.trim())
    }
    pub(in crate::supervisor) fn finish(&self, outcome: &mut RootOutcome) {
        if self.finished.load(Ordering::Acquire) {
            if outcome.termination.cleanup != Cleanup::Confirmed {
                if let Some(metric) = outcome
                    .measurements
                    .iter_mut()
                    .find(|m| m.kind == MetricKind::PeakMemory && m.value.is_some())
                {
                    metric.completeness = Completeness::Partial;
                    metric.reason = Some("cleanup_not_confirmed".into());
                }
            }
            return;
        }
        let kill_error = *self.kill_error.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(errno) = kill_error {
            let error = crate::supervisor::SupervisorError::Kill(errno);
            if outcome.errors.len() < 16 && !outcome.errors.contains(&error) {
                outcome.errors.push(error);
            }
        }
        if let Some(attempt) = outcome
            .termination
            .attempts
            .iter_mut()
            .find(|a| a.method == "cgroup_recursive_kill")
        {
            attempt.result = match (kill_error, outcome.termination.cleanup) {
                (Some(errno), _) => Err(errno),
                (None, Cleanup::Confirmed) => Ok(()),
                _ => Err(libc::ETIMEDOUT),
            };
        }
        if !self.memory_enabled.load(Ordering::Acquire) {
            return;
        }
        let confirmed = outcome.termination.cleanup == Cleanup::Confirmed;
        let value = self.peak(confirmed);
        if let Some(metric) = outcome
            .measurements
            .iter_mut()
            .find(|m| m.kind == MetricKind::PeakMemory)
        {
            match value {
                Ok(value) => {
                    metric.value = Some(value);
                    metric.completeness = if confirmed {
                        Completeness::Final
                    } else {
                        Completeness::Partial
                    };
                    metric.reason = (!confirmed).then(|| "cleanup_not_confirmed".into());
                }
                Err(error) => {
                    metric.value = None;
                    metric.completeness = Completeness::Partial;
                    metric.reason = Some(reason(&error).into());
                }
            }
        }
        // Partial reads belong to the published logical snapshot. The service
        // must refresh its own outcome after confirming the entire leaf empty.
        if confirmed {
            self.finished.store(true, Ordering::Release);
        }
    }
}

/// Called only after admission, on the creation thread. Failed leaves stay owned.
#[derive(Debug)]
pub(in crate::supervisor) struct PreparedCgroup {
    pub group: Option<Arc<RunCgroup>>,
    pub placement: Option<File>,
    pub fallback: Option<&'static str>,
}
pub(in crate::supervisor) fn prepare(
    options: &SpawnOptions,
    limits: &mut [InstalledLimit],
    reservation: Option<Reservation>,
) -> Result<PreparedCgroup, NotStarted> {
    if options.cgroup_exempt {
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        if !state.attempted {
            state.attempted = true;
            state.failure = Some("not_delegated");
        }
        return Ok(PreparedCgroup {
            group: None,
            placement: None,
            fallback: Some("not_delegated"),
        });
    }
    let memory_required = limits
        .iter()
        .any(|limit| matches!(limit.configured, LocalLimit::CgroupMemory { .. }));
    let pids_required = limits
        .iter()
        .any(|l| matches!(l.configured, LocalLimit::CgroupPids { .. }));
    let required = memory_required || pids_required;
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let mut fallback_reason = None;
    let result = (|| -> io::Result<(Arc<RunCgroup>, File)> {
        if !state.attempted {
            state.attempted = true;
            state.failure = Some("not_delegated");
            let lease = options
                .cgroup_owner
                .as_ref()
                .ok_or_else(|| io::Error::from_raw_os_error(libc::EACCES))?;
            // Keep the lease even if marker publication or mkdir fails.
            state.failure = Some("not_delegated");
            state.lease = Some(lease.clone());
            initialize(
                &mut state,
                lease,
                reservation,
                memory_required,
                pids_required,
            )?;
            state.failure = None;
        }
        if let Some(failure) = state.failure {
            return Err(if failure == "not_delegated" {
                io::Error::from_raw_os_error(libc::EACCES)
            } else {
                invalid()
            });
        }
        #[cfg(feature = "storage-test-hooks")]
        if let Some(errno) = options.cgroup_setup_error {
            return Err(io::Error::from_raw_os_error(errno));
        }
        let owner = state.owner.as_mut().ok_or_else(missing)?;
        // Recheck against the saved base, never the migrated supervisor path.
        if let Some((reason, errno)) = probe_failure(memory_required) {
            fallback_reason = Some(reason);
            return Err(io::Error::from_raw_os_error(errno));
        }
        if !required && !owner.memory_enabled {
            // Optional runs fall back, retaining the migrated owner for later pids runs.
            fallback_reason = owner.memory_reason;
            return Err(missing());
        }
        if let Err(error) = delegation(
            &owner.base,
            true,
            if pids_required { "pids" } else { "memory" },
        ) {
            fallback_reason = Some("not_delegated");
            return Err(error);
        }
        let own = directory(&owner.base.own)?;
        if memory_required && pids_required {
            enable_both(&own, &owner.directory)?;
            owner.memory_enabled = true;
            owner.memory_reason = None;
        } else if pids_required {
            enable_controller(&own, &owner.directory, "pids")?;
        }
        if memory_required && !owner.memory_enabled {
            enable_controller(&own, &owner.directory, "memory")?;
            owner.memory_enabled = true;
            owner.memory_reason = None;
        }
        let memory_enabled = owner.memory_enabled;
        fallback_reason = owner.memory_reason;
        owner.next = owner
            .next
            .checked_add(1)
            .ok_or_else(|| io::Error::from_raw_os_error(libc::EOVERFLOW))?;
        let name = format!("run-{}", owner.next);
        if fault("leaf") {
            return Err(io::Error::from_raw_os_error(libc::EPERM));
        }
        let parent = owner.directory.try_clone()?;
        let hierarchy = owner
            .base
            .hierarchy
            .join(format!("cpf-{}", std::process::id()))
            .join(&name);
        fs::create_dir(child(&parent, &name))?;
        // Even an open failure (for example descriptor exhaustion) transfers
        // the exclusively created name to the existing cleanup service.
        state.unopened_leaves.push(name.clone());
        if fault("leaf_open") {
            return Err(io::Error::from_raw_os_error(libc::EPERM));
        }
        let dir = directory(&child(&parent, &name))?;
        let group = Arc::new(RunCgroup {
            directory: dir,
            parent,
            name,
            hierarchy,
            #[cfg(feature = "storage-test-hooks")]
            no_kill: options.cgroup_no_kill,
            #[cfg(not(feature = "storage-test-hooks"))]
            no_kill: false,
            walk: Mutex::new(None),
            kill_requested: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            kill_error: Mutex::new(None),
            memory_enabled: AtomicBool::new(memory_enabled),
            pids_enabled: pids_required,
        });
        state.unopened_leaves.pop();
        state.leaves.push(group.clone());
        {
            let mut signals = SIGNALS.lock().unwrap_or_else(|e| e.into_inner());
            signals.retain(|group| group.strong_count() > 0);
            signals.push(Arc::downgrade(&group));
        }
        let memory_setup = if memory_enabled {
            (|| -> io::Result<()> {
                if fault("oom_group_write") {
                    return Err(io::Error::from_raw_os_error(libc::EPERM));
                }
                write(&group.directory, "memory.oom.group", b"1")?;
                if fault("readback") || read(&group.directory, "memory.oom.group")?.trim() != "1" {
                    return Err(io::Error::from_raw_os_error(libc::EIO));
                }
                if fault("install_missing_events") {
                    return Err(missing());
                }
                let events = read(&group.directory, "memory.events.local")?;
                counter(&events, "oom")?;
                counter(&events, "oom_kill")?;
                Ok(())
            })()
        } else {
            // Preserve the controller/delegation reason from optional setup.
            // This leaf must not read any memory interface after that failure.
            Ok(())
        };
        if let Err(error) = memory_setup {
            if memory_required || !pids_required {
                return Err(error);
            }
            group.memory_enabled.store(false, Ordering::Release);
            fallback_reason = Some(reason(&error));
        }
        for limit in limits {
            if matches!(limit.configured, LocalLimit::CgroupPids { .. }) {
                pids_interfaces(&group.directory, true)?;
                if fault("pids_max_write") {
                    return Err(io::Error::from_raw_os_error(libc::EPERM));
                }
                write(
                    &group.directory,
                    "pids.max",
                    limit.normalised.to_string().as_bytes(),
                )?;
                let installed = number(read(&group.directory, "pids.max")?.trim())?;
                if fault("pids_readback") || installed != limit.normalised {
                    return Err(io::Error::from_raw_os_error(libc::EIO));
                }
                limit.installed = Some(installed);
                continue;
            }
            if !matches!(limit.configured, LocalLimit::CgroupMemory { .. }) {
                continue;
            }
            write(
                &group.directory,
                "memory.max",
                limit.normalised.to_string().as_bytes(),
            )?;
            let installed = number(read(&group.directory, "memory.max")?.trim())?;
            if installed != limit.normalised {
                return Err(io::Error::from_raw_os_error(libc::EIO));
            }
            limit.installed = Some(installed);
            let swap = if fault("swap_absent") {
                Err(missing())
            } else if fault("swap_fail") {
                Err(io::Error::from_raw_os_error(libc::EPERM))
            } else {
                writable(&group.directory, "memory.swap.max")
            };
            limit.swap = match swap {
                Ok(file) => {
                    drop(file);
                    write(&group.directory, "memory.swap.max", b"0")?;
                    if read(&group.directory, "memory.swap.max")?.trim() != "0" {
                        return Err(io::Error::from_raw_os_error(libc::EIO));
                    }
                    Some(SwapLimit::Zero)
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    Some(SwapLimit::NotLimited)
                }
                Err(error) => return Err(error),
            };
        }
        let placement = group.placement()?;
        Ok((group, placement))
    })();
    match result {
        Ok((group, placement)) => Ok(PreparedCgroup {
            group: Some(group),
            placement: Some(placement),
            fallback: fallback_reason,
        }),
        Err(error) => {
            let why = state
                .failure
                .or(fallback_reason)
                .unwrap_or_else(|| reason(&error));
            if required {
                Err(NotStarted::Limit(error.raw_os_error().unwrap_or(libc::EIO)))
            } else {
                Ok(PreparedCgroup {
                    group: None,
                    placement: None,
                    fallback: Some(why),
                })
            }
        }
    }
}

/// The existing cleanup poller retains failed setup and finalized leaf handles.
pub(in crate::supervisor) fn poll_cleanup() {
    let Ok(mut state) = STATE.try_lock() else {
        return;
    };
    let unopened_parent = if state.unopened_leaves.is_empty() {
        None
    } else {
        state
            .owner
            .as_ref()
            .and_then(|owner| owner.directory.try_clone().ok())
    };
    if let Some(parent) = unopened_parent {
        state.unopened_leaves.retain(|name| {
            let dir = match directory(&child(&parent, name)) {
                Ok(dir) => dir,
                Err(error) => return error.kind() != io::ErrorKind::NotFound,
            };
            if !matches!(populated(&dir), Ok(false)) {
                return true;
            }
            let mut budget = MAX_WALK;
            let _ =
                remove_empty(&dir, &mut budget).and_then(|()| fs::remove_dir(child(&parent, name)));
            false // The leased marker retains any failed empty removal.
        });
    }
    state.leaves.retain(|group| {
        if Arc::strong_count(group) > 1 {
            // A pre-exit recursive teardown must keep making progress even
            // while the root observer is waiting on an uninterruptible root.
            if group.kill_requested.load(Ordering::Acquire)
                && group.method() == "cgroup_recursive_kill"
                && matches!(populated(&group.directory), Ok(true))
            {
                let _ = group.kill();
            }
            return true;
        }
        if !matches!(populated(&group.directory), Ok(false)) {
            let _ = group.kill();
            return true;
        }
        if !group.finished.load(Ordering::Acquire) {
            // Failed setup or an unverified outcome can leave no live reader.
            // Even then, attempt final accounting after populated 0, before rmdir.
            if group.memory_enabled.load(Ordering::Acquire) {
                let _ = group.peak(true);
            }
            group.finished.store(true, Ordering::Release);
        }
        if !fault("remove_leaf") {
            let mut budget = MAX_WALK;
            let _ = remove_empty(&group.directory, &mut budget)
                .and_then(|()| fs::remove_dir(child(&group.parent, &group.name)));
        }
        // Verified-empty handles may close even if rmdir failed. The leased
        // owner marker still names the entire tree for conservative recovery.
        false
    });
    if state.failure.is_some() && state.leaves.is_empty() && state.unopened_leaves.is_empty() {
        if state.owner.is_none() && state.created_owner {
            // mkdir may have succeeded before its directory open failed.
            let removed = state.base.as_ref().is_some_and(|base| {
                let path = base.own.join(format!("cpf-{}", std::process::id()));
                let dir = match directory(&path) {
                    Ok(dir) => dir,
                    Err(error) => return error.kind() == io::ErrorKind::NotFound,
                };
                let mut budget = MAX_WALK;
                remove_empty(&dir, &mut budget)
                    .and_then(|()| fs::remove_dir(path))
                    .is_ok()
            });
            if removed {
                state.created_owner = false;
            }
        }
        let removable = state.owner.as_ref().is_some_and(|owner| {
            if owner.migrated {
                return false;
            }
            let mut budget = MAX_WALK;
            remove_empty(&owner.directory, &mut budget)
                .and_then(|()| {
                    fs::remove_dir(owner.base.own.join(format!("cpf-{}", std::process::id())))
                })
                .is_ok()
        });
        if removable {
            state.owner = None;
            state.created_owner = false;
        }
        if state.owner.is_none() && !state.created_owner {
            if state.marker_owned {
                if let Some(lease) = &state.lease {
                    if fs::remove_file(lease.directory().join(MARKER)).is_ok() {
                        if let Some(budget) = lease.budget() {
                            let _ = budget.release_retained(state.marker_bytes);
                        }
                        state.marker_owned = false;
                        state.marker_bytes = 0;
                    }
                }
            }
            if !state.marker_owned {
                state.marker_reservation = None;
                state.lease = None;
            }
        }
    }
}
pub(in crate::supervisor) fn force_kill_active() {
    let mut signals = SIGNALS.lock().unwrap_or_else(|e| e.into_inner());
    signals.retain(|weak| {
        if let Some(group) = weak.upgrade() {
            group.force_kill();
            true
        } else {
            false
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    struct CounterFixture(PathBuf);
    impl CounterFixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "cpf-pids-{}",
                crate::build::BuildId::generate().unwrap()
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn group(&self) -> RunCgroup {
            RunCgroup {
                directory: directory(&self.0).unwrap(),
                parent: directory(&self.0).unwrap(),
                name: "counters".into(),
                hierarchy: self.0.clone(),
                no_kill: false,
                walk: Mutex::new(None),
                kill_requested: AtomicBool::new(false),
                finished: AtomicBool::new(false),
                kill_error: Mutex::new(None),
                memory_enabled: AtomicBool::new(false),
                pids_enabled: true,
            }
        }
    }
    impl Drop for CounterFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn pids_local_fallback_scope_provisional_and_failed_reads() {
        use crate::supervisor::{Note, PidsScope};
        let fixture = CounterFixture::new();
        let group = fixture.group();
        fs::write(fixture.0.join("pids.events"), "max 9\n").unwrap();
        for (local, scope, count) in [
            (true, PidsScope::Local, 2),
            (false, PidsScope::Hierarchical, 9),
        ] {
            if local {
                fs::write(fixture.0.join("pids.events.local"), "max 2\n").unwrap();
            } else {
                fs::remove_file(fixture.0.join("pids.events.local")).unwrap();
            }
            for (populated, provisional) in [
                ("populated 0", false),
                ("populated 1", true),
                ("populated 2", true),
                ("bad", true),
            ] {
                fs::write(fixture.0.join("cgroup.events"), populated).unwrap();
                assert_eq!(
                    group.pids_note(),
                    Some(Note::PidsLimitHit {
                        count,
                        scope,
                        provisional
                    })
                );
            }
            fs::remove_file(fixture.0.join("cgroup.events")).unwrap();
            assert_eq!(
                group.pids_note(),
                Some(Note::PidsLimitHit {
                    count,
                    scope,
                    provisional: true
                })
            );
        }
        for bad in [
            "max 0",
            "max -1",
            "max 1\nmax 2",
            "max 18446744073709551616",
            "bad",
        ] {
            fs::write(fixture.0.join("pids.events.local"), bad).unwrap();
            assert_eq!(group.pids_note(), None, "{bad}");
        }
        fs::remove_file(fixture.0.join("pids.events.local")).unwrap();
        fs::create_dir(fixture.0.join("pids.events.local")).unwrap();
        assert!(pids_events(&group.directory).is_err());
        assert_eq!(group.pids_note(), None);
    }

    #[test]
    fn resolves_actual_mount_roots_and_native_escapes() {
        let base = parse_base(
            b"3:cpu:/ignored\n0::/tenant/a\\literal/\xff\n",
            b"10 1 0:1 / /sys/fs/cgroup rw - cgroup2 cgroup rw\n11 1 0:1 /tenant /delegated\\040memory rw - cgroup2 cgroup rw\n",
        ).unwrap();
        assert_eq!(base.mount_id, 11);
        assert_eq!(base.mount_root, Path::new("/tenant"));
        assert_eq!(
            base.own.as_os_str().as_bytes(),
            b"/delegated memory/a\\literal/\xff"
        );
        assert_eq!(
            path_bytes(b"/tab\\011line\\012slash\\134")
                .unwrap()
                .as_os_str()
                .as_bytes(),
            b"/tab\tline\nslash\\"
        );
        assert!(
            parse_base(
                b"0::/tenant-other\n",
                b"11 1 0:1 /tenant /cg rw - cgroup2 cgroup rw\n"
            )
            .is_err()
        );
        assert!(parse_base(b"0::/a\n0::/b\n", b"").is_err());
        assert!(parse_base(b"0::/../a\n", b"").is_err());
        for invalid in [
            b"/bad\\4".as_slice(),
            b"/bad\\999",
            b"/bad\\000",
            b"relative",
            b"/a/../b",
        ] {
            assert!(path_bytes(invalid).is_err());
        }
    }

    #[test]
    fn validates_unsigned_local_counters_and_wire_identity() {
        assert_eq!(counter("oom 2\noom_kill 3\n", "oom").unwrap(), 2);
        for text in [
            "oom -1",
            "oom +1",
            "oom 18446744073709551616",
            "oom",
            "oom 1 extra",
            "oom 1\noom 2",
            "oom_kill 1",
        ] {
            assert!(counter(text, "oom").is_err(), "{text}");
        }
        assert_eq!(wire_number("18446744073709551615").unwrap(), u64::MAX);
        assert!(wire_number("01").is_err());
        assert!(boot_uuid("01234567-89ab-cdef-0123-456789abcdef"));
        assert!(!boot_uuid("01234567-89ab-cdef-0123-456789abcdeg"));
    }

    #[test]
    fn marker_native_paths_keep_canonical_forms() {
        for bytes in [
            b"/ordinary/path".as_slice(),
            b"/native/\xff",
            b"/control/\n",
        ] {
            let path = PathBuf::from(OsString::from_vec(bytes.to_vec()));
            let encoded = serde_json::to_vec(&NativePath::new(&path)).unwrap();
            let decoded: NativePath = serde_json::from_slice(&encoded).unwrap();
            assert_eq!(decoded.path().unwrap(), path);
        }
        assert!(
            serde_json::from_str::<NativePath>(r#"{"utf8":"/path","bytes_b64":"L3BhdGg="}"#)
                .is_err()
        );
        let noncanonical: NativePath = serde_json::from_str(r#"{"bytes_b64":"L3BhdGg="}"#).unwrap();
        assert!(noncanonical.path().is_err());
    }
}
