//! Bounded, no-follow submitted file capture shared by judging and submission.
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest, Sha256};

use crate::config::TargetPlan;
use crate::error::Error;
use crate::names::{Identifier, collision_key};
use crate::report::{OutputFile, SubmittedOutput};
use crate::storage::budget::JobBudget;
use crate::tests_store::Catalog;

#[derive(Clone, Debug)]
pub struct Output {
    pub test: Identifier,
    pub path: String,
    pub budget: u64,
    pub state: SubmittedOutput,
}
impl Output {
    pub fn report(&self) -> OutputFile {
        OutputFile::Submitted {
            state: Box::new(self.state.clone()),
            budget: self.budget,
        }
    }
}

pub(crate) fn mapping(
    target: &TargetPlan,
    catalog: &Catalog,
) -> Result<Vec<(Identifier, String)>, Error> {
    let pattern = target.output_only.as_deref().expect("file target");
    crate::config::output_only::validate_pattern(pattern).map_err(|e| Error::Config(e.into()))?;
    let mut seen = std::collections::BTreeMap::new();
    let mut outputs = Vec::new();
    for test in catalog.entries.iter().filter(|e| e.enabled) {
        let path = pattern.replace("{test}", test.id.as_str());
        if path.len() > 1024 {
            return Err(Error::Config(format!(
                "test {}: expanded output path exceeds 1024 bytes",
                test.id
            )));
        }
        if crate::config::output_only::reserved(&path)
            || path
                .split('/')
                .any(|part| crate::names::PortableComponent::new(part).is_err())
        {
            return Err(Error::Config(format!(
                "test {}: expanded output path is not portable: {path}",
                test.id
            )));
        }
        if let Some((first, origin)) = seen.insert(
            collision_key(&path),
            (test.id.to_string(), test.origin_location.to_string()),
        ) {
            return Err(Error::Config(format!(
                "output paths collide for test {first} at {origin} and test {} at {}: {path}",
                test.id, test.origin_location
            )));
        }
        outputs.push((test.id.clone(), path));
    }
    Ok(outputs)
}

pub(crate) fn relative(root: &Path, path: &str) -> PathBuf {
    path.split('/')
        .fold(root.to_owned(), |dir, part| dir.join(part))
}

/// Check the entire enabled mapping, even for a selected subset. Ordinary I/O
/// errors are observed by capture instead of being misclassified as refusal.
pub(crate) fn preflight(
    root: &Path,
    mapping: &[(Identifier, String)],
    catalog: &Catalog,
    cap: u64,
) -> Result<(), Error> {
    if cap == u64::MAX {
        return Err(Error::Config(
            "output capture cap must be at most u64::MAX - 1".into(),
        ));
    }
    let mut seen = BTreeMap::new();
    for (test, path) in mapping {
        let mut current = root.to_owned();
        let components: Vec<_> = path.split('/').collect();
        for (index, part) in components.iter().enumerate() {
            current.push(part);
            match fs::symlink_metadata(&current) {
                Ok(meta) => {
                    if super::is_link(&meta)
                        || if index + 1 == components.len() {
                            !meta.is_file()
                        } else {
                            !meta.is_dir()
                        }
                    {
                        return Err(Error::Config(format!(
                            "test {test}: submitted output is not a no-follow regular file: {}",
                            current.display()
                        )));
                    }
                }
                Err(_) => break,
            }
        }
        if let Ok(file) = open(root, path) {
            if let Ok(identity) = super::sys::identity(&file) {
                if let Some(first) = seen.get(&identity) {
                    let origin = |id: &Identifier| {
                        catalog
                            .entries
                            .iter()
                            .find(|entry| &entry.id == id)
                            .expect("mapped catalog test")
                            .origin_location
                            .to_string()
                    };
                    return Err(Error::Config(format!(
                        "submitted outputs alias for test {first} at {} and test {test} at {}: {path}",
                        origin(first),
                        origin(test)
                    )));
                }
                seen.insert(identity, test.clone());
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn open(root: &Path, path: &str) -> io::Result<File> {
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(root)?;
    let parts: Vec<_> = path.split('/').collect();
    for (index, part) in parts.iter().enumerate() {
        let name = std::ffi::CString::new(*part)?;
        let flags = libc::O_RDONLY
            | libc::O_NOFOLLOW
            | libc::O_CLOEXEC
            | libc::O_NONBLOCK
            | if index + 1 < parts.len() {
                libc::O_DIRECTORY
            } else {
                0
            };
        // SAFETY: the pinned directory and terminated component live across openat.
        let fd = unsafe { libc::openat(file.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: successful openat transfers a new owned descriptor.
        file = unsafe { File::from_raw_fd(fd) };
    }
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("submitted output is not regular"));
    }
    Ok(file)
}

#[cfg(not(unix))]
fn open(root: &Path, path: &str) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
    // Deny rename/delete of every ancestor while opening the child by path.
    let mut pinned = vec![super::sys::open_pinned_dir(root)?];
    let mut current = root.to_owned();
    let parts: Vec<_> = path.split('/').collect();
    for part in &parts[..parts.len() - 1] {
        current.push(part);
        pinned.push(super::sys::open_pinned_dir(&current)?);
    }
    current.push(parts.last().expect("validated output path"));
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&current)?;
    let meta = file.metadata()?;
    if !meta.is_file() || super::is_link(&meta) {
        return Err(io::Error::other("submitted output is not regular"));
    }
    Ok(file)
}

/// Destinations are exclusive and budgeted independently of all later copies.
/// With no destination this computes the same observation for status.
pub(crate) fn capture(
    root: &Path,
    mapping: &[(Identifier, String)],
    cap: u64,
    destination: Option<&Path>,
    budget: Option<&Arc<JobBudget>>,
) -> Vec<Output> {
    let mut stopped = false;
    let mut identities = BTreeSet::new();
    mapping
        .iter()
        .map(|(test, path)| {
            let state = if stopped {
                SubmittedOutput::IoError { os_error: None }
            } else {
                match capture_one(root, path, test, cap, destination, budget, &mut identities) {
                    Ok(state) => state,
                    Err(error) => {
                        stopped = true;
                        SubmittedOutput::IoError {
                            os_error: error.raw_os_error(),
                        }
                    }
                }
            };
            Output {
                test: test.clone(),
                path: path.clone(),
                budget: cap,
                state,
            }
        })
        .collect()
}

fn capture_one(
    root: &Path,
    path: &str,
    test: &Identifier,
    cap: u64,
    destination: Option<&Path>,
    budget: Option<&Arc<JobBudget>>,
    identities: &mut BTreeSet<super::sys::Identity>,
) -> io::Result<SubmittedOutput> {
    #[cfg(feature = "storage-test-hooks")]
    super::crash::judge_fault("submitted_permission")?;
    let input = match open(root, path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(SubmittedOutput::Missing),
        Err(e) => return Err(e),
    };
    let identity = super::sys::identity(&input)?;
    if !identities.insert(identity) {
        return Err(io::Error::other(
            "submitted outputs became aliases during capture",
        ));
    }
    capture_opened(input, root, path, test, cap, destination, budget)
}

fn capture_opened(
    mut input: File,
    root: &Path,
    path: &str,
    test: &Identifier,
    cap: u64,
    destination: Option<&Path>,
    budget: Option<&Arc<JobBudget>>,
) -> io::Result<SubmittedOutput> {
    let probe_limit = cap
        .checked_add(1)
        .ok_or_else(|| io::Error::other("output capture cap cannot overflow its probe"))?;
    let identity = super::sys::identity(&input)?;
    let output_path = destination.map(|dir| dir.join(format!("{test}.out")));
    let mut output = output_path
        .as_ref()
        .map(|path| {
            fs::create_dir_all(path.parent().expect("output parent"))?;
            OpenOptions::new().write(true).create_new(true).open(path)
        })
        .transpose()?;
    let mut written = 0_u64;
    let result = (|| {
        let mut hash = Sha256::new();
        let mut bytes = 0_u64;
        let mut buffer = vec![0; 64 * 1024];
        loop {
            let remaining = (probe_limit - bytes).min(buffer.len() as u64) as usize;
            #[cfg(feature = "storage-test-hooks")]
            super::crash::judge_fault("submitted_read")?;
            let count = match input.read(&mut buffer[..remaining]) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                value => value?,
            };
            if count == 0 {
                break;
            }
            bytes += count as u64;
            if bytes > cap {
                return Ok(SubmittedOutput::TooLarge { bytes });
            }
            if let Some(file) = &mut output {
                #[cfg(feature = "storage-test-hooks")]
                super::crash::judge_fault("submitted_reserve")?;
                let reservation = budget
                    .map(|b| b.reserve(count as u64))
                    .transpose()
                    .map_err(|e| io::Error::other(e.to_string()))?;
                let mut offset = 0;
                let write = (|| {
                    while offset < count {
                        let n = match file.write(&buffer[offset..count]) {
                            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                            value => value?,
                        };
                        if n == 0 {
                            return Err(io::Error::new(
                                io::ErrorKind::WriteZero,
                                "output copy made no progress",
                            ));
                        }
                        offset += n;
                    }
                    Ok(())
                })();
                written += offset as u64;
                if let Some(mut reservation) = reservation {
                    reservation.commit(offset as u64).expect("reserved chunk");
                }
                write?;
                #[cfg(feature = "storage-test-hooks")]
                super::crash::judge_fault("submitted_write")?;
            }
            hash.update(&buffer[..count]);
        }
        Ok(SubmittedOutput::Captured {
            bytes,
            sha256: hash.finalize().into(),
            path: format!("inputs/outputs/{test}.out"),
        })
    })();
    let result = result.and_then(|state| {
        let current = open(root, path)?;
        if super::sys::identity(&current)? != identity {
            return Err(io::Error::other(
                "submitted output identity changed during capture",
            ));
        }
        Ok(state)
    });
    drop(output);
    if !matches!(result, Ok(SubmittedOutput::Captured { .. })) {
        if let Some(path) = output_path {
            fs::remove_file(path)?;
            if let Some(budget) = budget {
                budget
                    .release_retained(written)
                    .map_err(|e| io::Error::other(e.to_string()))?;
            }
        }
    }
    result
}

pub(crate) fn fingerprint(pattern: &str, cap: u64, outputs: &[Output]) -> Option<[u8; 32]> {
    fn framed(hash: &mut Sha256, bytes: &[u8]) {
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    let mut hash = Sha256::new();
    framed(&mut hash, b"cpf-fp-output-only-v1");
    framed(&mut hash, pattern.as_bytes());
    hash.update(cap.to_le_bytes());
    hash.update((outputs.len() as u64).to_le_bytes());
    for output in outputs {
        framed(&mut hash, output.test.as_str().as_bytes());
        // Workspace framing joins components with `/` and uses WTF-8 on
        // Windows. Portable UTF-8 mapping paths already have that encoding.
        framed(&mut hash, output.path.as_bytes());
        match &output.state {
            SubmittedOutput::Missing => hash.update([0]),
            SubmittedOutput::Captured { bytes, sha256, .. } => {
                hash.update([1]);
                hash.update(bytes.to_le_bytes());
                hash.update(sha256);
            }
            SubmittedOutput::TooLarge { bytes } => {
                hash.update([2]);
                hash.update(bytes.to_le_bytes());
            }
            SubmittedOutput::IoError { .. } => return None,
        }
    }
    Some(hash.finalize().into())
}

/// Submission captures obey the file-set cap and the independent artifact caps.
pub(crate) fn submission(
    root: &Path,
    target: &TargetPlan,
    destination: &Path,
    budget: Option<&Arc<JobBudget>>,
) -> Result<Vec<Output>, Error> {
    let catalog = crate::tests_store::TestStore::new(root.to_owned())
        .catalog()
        .map_err(Error::Workspace)?;
    let mapping = mapping(target, &catalog)?;
    if mapping.len() > 256 {
        return Err(Error::Config(
            "submission has more than 256 output files".into(),
        ));
    }
    preflight(root, &mapping, &catalog, target.run.stdout.bytes.value)?;
    let mut outputs = Vec::with_capacity(mapping.len());
    let mut total = 0;
    let mut identities = BTreeSet::new();
    for (test, path) in &mapping {
        // Include the total artifact cap in the streaming probe as well. A
        // rejected submission never fingerprints this smaller probe limit.
        let cap = target
            .run
            .stdout
            .bytes
            .value
            .min(64 * 1024 * 1024)
            .min(256 * 1024 * 1024 - total);
        let state = capture_one(
            root,
            path,
            test,
            cap,
            Some(destination),
            budget,
            &mut identities,
        )
        .map_err(|error| Error::Infrastructure(error.to_string()))?;
        let output = Output {
            test: test.clone(),
            path: path.clone(),
            state,
            budget: target.run.stdout.bytes.value,
        };
        if let SubmittedOutput::Captured { bytes, .. } = output.state {
            total += bytes;
        }
        let failed = !matches!(output.state, SubmittedOutput::Captured { .. });
        outputs.push(output);
        if failed {
            break;
        }
    }
    let rejected: Vec<_> = outputs
        .iter()
        .filter(|o| !matches!(o.state, SubmittedOutput::Captured { .. }))
        .map(|o| o.test.to_string())
        .collect();
    if !rejected.is_empty() {
        return Err(Error::Config(format!(
            "missing or oversized submitted output: {}",
            rejected.join(", ")
        )));
    }
    Ok(outputs)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Directory(PathBuf);
    impl Directory {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "cpf-output-capture-{}",
                crate::build::BuildId::generate().unwrap()
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn mapping() -> Vec<(Identifier, String)> {
        vec![(Identifier::new("a").unwrap(), "a.out".into())]
    }

    #[test]
    fn mapping_checks_all_enabled_tests_and_expanded_length() {
        let root = Directory::new();
        fs::write(root.0.join("cpforge.toml"), "schema=1\n").unwrap();
        fs::write(root.0.join("user.toml"), "schema=1\n").unwrap();
        let problem = root.0.join("problem");
        fs::create_dir(&problem).unwrap();
        fs::write(
            problem.join("problem.toml"),
            "schema=1\n[problem]\nid='local:p'\nkind='output_only'\n",
        )
        .unwrap();
        fs::write(problem.join("tests.toml"), "schema=1\n[[test]]\nid='a'\ninput='tests/a.in'\norigin='custom'\nenabled=true\n[[test]]\nid='b'\ninput='tests/b.in'\norigin='custom'\nenabled=true\n").unwrap();
        let mut target = crate::config::load_config(&crate::config::ConfigRequest {
            environment: crate::config::Environment::default(),
            current_dir: root.0.clone(),
            workspace_root: Some(root.0.clone()),
            problem_file: Some(problem.join("problem.toml")),
            config_path: Some(root.0.join("user.toml")),
            ..Default::default()
        })
        .target()
        .unwrap();
        let mut catalog = crate::tests_store::TestStore::new(problem)
            .catalog()
            .unwrap();
        // Exercise the mapping's own injectivity guard independently of the
        // catalog reader's identifier collision guard.
        catalog.entries[1].id = Identifier::new("A").unwrap();
        let error = super::mapping(&target, &catalog).unwrap_err().to_string();
        assert!(
            error.contains("test a at") && error.contains("test A at"),
            "{error}"
        );
        catalog.entries[1].enabled = false;
        assert_eq!(super::mapping(&target, &catalog).unwrap().len(), 1);
        catalog.entries[0].id = Identifier::new("a".repeat(64)).unwrap();
        let component = "x".repeat(240);
        let pattern = format!("{component}/{component}/{component}/{component}/{{test}}");
        assert!(crate::config::output_only::validate_pattern(&pattern).is_ok());
        target.output_only = Some(pattern);
        assert!(
            super::mapping(&target, &catalog)
                .unwrap_err()
                .to_string()
                .contains("expanded output path")
        );
    }

    #[test]
    fn capture_streams_at_the_cap_and_discards_the_oversize_probe() {
        for bytes in [3, 4, 5, 128 * 1024] {
            let root = Directory::new();
            let destination = root.0.join("frozen");
            fs::write(root.0.join("a.out"), vec![b'x'; bytes]).unwrap();
            let budget = Arc::new(JobBudget::new(8));
            let outputs = capture(&root.0, &mapping(), 4, Some(&destination), Some(&budget));
            match &outputs[0].state {
                SubmittedOutput::Captured {
                    bytes: count,
                    sha256,
                    ..
                } => {
                    assert!(bytes <= 4);
                    assert_eq!(*count, bytes as u64);
                    assert_eq!(*sha256, <[u8; 32]>::from(Sha256::digest(vec![b'x'; bytes])));
                    assert_eq!(
                        fs::read(destination.join("a.out")).unwrap(),
                        vec![b'x'; bytes]
                    );
                    assert_eq!(budget.usage().retained, bytes as u64);
                }
                SubmittedOutput::TooLarge { bytes } => {
                    assert_eq!(*bytes, 5);
                    assert!(!destination.join("a.out").exists());
                    assert_eq!(budget.usage().retained, 0);
                }
                other => panic!("unexpected capture {other:?}"),
            }
            assert_eq!(budget.usage().reserved, 0);
        }
    }

    #[test]
    fn ten_thousand_outputs_keep_mapping_order_and_reject_a_late_alias() {
        let root = Directory::new();
        let mapping: Vec<_> = (0..10_000)
            .map(|index| {
                let test = Identifier::new(format!("t{index}")).unwrap();
                let path = format!("{test}.out");
                fs::write(root.0.join(&path), b"ok").unwrap();
                (test, path)
            })
            .collect();
        let outputs = capture(&root.0, &mapping, 4, None, None);
        assert_eq!(outputs.len(), mapping.len());
        for (output, (test, path)) in outputs.iter().zip(&mapping) {
            assert_eq!(&output.test, test);
            assert_eq!(&output.path, path);
            assert!(matches!(
                output.state,
                SubmittedOutput::Captured { bytes: 2, .. }
            ));
        }
        let last = root.0.join(&mapping[9_999].1);
        fs::remove_file(&last).unwrap();
        fs::hard_link(root.0.join(&mapping[0].1), last).unwrap();
        let outputs = capture(&root.0, &mapping, 4, None, None);
        assert!(
            outputs[..9_999]
                .iter()
                .all(|output| matches!(output.state, SubmittedOutput::Captured { .. }))
        );
        assert!(matches!(
            outputs[9_999].state,
            SubmittedOutput::IoError { .. }
        ));
        assert!(fingerprint("{test}.out", 4, &outputs).is_none());
    }

    #[test]
    fn unchecked_capture_cap_fails_without_a_partial_copy() {
        let root = Directory::new();
        fs::write(root.0.join("a.out"), b"ok").unwrap();
        let destination = root.0.join("frozen");
        let outputs = capture(&root.0, &mapping(), u64::MAX, Some(&destination), None);
        assert!(matches!(outputs[0].state, SubmittedOutput::IoError { .. }));
        assert!(!destination.join("a.out").exists());
        assert!(fingerprint("{test}.out", u64::MAX, &outputs).is_none());
    }

    #[test]
    fn absent_ancestors_are_missing_and_reservation_or_write_failure_is_io() {
        let root = Directory::new();
        let absent = vec![(Identifier::new("a").unwrap(), "absent/a.out".into())];
        assert!(matches!(
            capture(&root.0, &absent, 4, None, None)[0].state,
            SubmittedOutput::Missing
        ));
        fs::write(root.0.join("a.out"), b"ok").unwrap();
        let destination = root.0.join("frozen");
        let budget = Arc::new(JobBudget::new(0));
        let outputs = capture(&root.0, &mapping(), 4, Some(&destination), Some(&budget));
        assert!(matches!(outputs[0].state, SubmittedOutput::IoError { .. }));
        assert!(fingerprint("{test}.out", 4, &outputs).is_none());
        assert!(!destination.join("a.out").exists());
        fs::write(destination.join("a.out"), b"existing").unwrap();
        let outputs = capture(&root.0, &mapping(), 4, Some(&destination), None);
        assert!(matches!(outputs[0].state, SubmittedOutput::IoError { .. }));
        assert_eq!(fs::read(destination.join("a.out")).unwrap(), b"existing");
    }

    #[test]
    fn opened_handle_growth_cannot_bypass_the_capture_limit() {
        let root = Directory::new();
        fs::write(root.0.join("a.out"), b"ok").unwrap();
        let input = open(&root.0, "a.out").unwrap();
        assert_eq!(input.metadata().unwrap().len(), 2);
        fs::write(root.0.join("a.out"), b"longer than four").unwrap();
        let state = capture_opened(
            input,
            &root.0,
            "a.out",
            &Identifier::new("a").unwrap(),
            4,
            None,
            None,
        )
        .unwrap();
        assert_eq!(state, SubmittedOutput::TooLarge { bytes: 5 });
    }

    #[cfg(unix)]
    #[test]
    fn replacing_an_opened_output_is_infrastructure_and_never_judged() {
        let root = Directory::new();
        fs::write(root.0.join("a.out"), b"old").unwrap();
        let input = open(&root.0, "a.out").unwrap();
        fs::rename(root.0.join("a.out"), root.0.join("old")).unwrap();
        fs::write(root.0.join("a.out"), b"new").unwrap();
        let destination = root.0.join("frozen");
        assert!(
            capture_opened(
                input,
                &root.0,
                "a.out",
                &Identifier::new("a").unwrap(),
                4,
                Some(&destination),
                None
            )
            .is_err()
        );
        assert!(!destination.join("a.out").exists());
    }

    #[test]
    fn files_becoming_aliases_during_capture_are_infrastructure() {
        let root = Directory::new();
        fs::write(root.0.join("a.out"), b"ok").unwrap();
        let mut identities = BTreeSet::new();
        assert!(matches!(
            capture_one(
                &root.0,
                "a.out",
                &Identifier::new("a").unwrap(),
                4,
                None,
                None,
                &mut identities
            )
            .unwrap(),
            SubmittedOutput::Captured { .. }
        ));
        fs::hard_link(root.0.join("a.out"), root.0.join("b.out")).unwrap();
        assert!(
            capture_one(
                &root.0,
                "b.out",
                &Identifier::new("b").unwrap(),
                4,
                None,
                None,
                &mut identities
            )
            .is_err()
        );
    }

    #[test]
    fn read_failure_discards_the_copy_and_has_no_fingerprint() {
        let root = Directory::new();
        fs::write(root.0.join("a.out"), b"ok").unwrap();
        let input = OpenOptions::new()
            .write(true)
            .open(root.0.join("a.out"))
            .unwrap();
        let destination = root.0.join("frozen");
        let budget = Arc::new(JobBudget::new(8));
        assert!(
            capture_opened(
                input,
                &root.0,
                "a.out",
                &Identifier::new("a").unwrap(),
                4,
                Some(&destination),
                Some(&budget)
            )
            .is_err()
        );
        assert!(!destination.join("a.out").exists());
        assert_eq!(budget.usage().retained, 0);
        assert_eq!(budget.usage().reserved, 0);
    }

    #[test]
    fn native_fingerprints_match_independent_vectors() {
        let vectors: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../report/wire/fixtures/output_only_fingerprints.json"
        ))
        .unwrap();
        for vector in vectors
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["windows"] == cfg!(windows))
        {
            let cap = vector["cap"].as_u64().unwrap();
            let outputs: Vec<_> = vector["rows"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| {
                    let contents = row["contents"].as_str().unwrap().as_bytes();
                    Output {
                        test: Identifier::new(row["test"].as_str().unwrap()).unwrap(),
                        path: row["path"].as_str().unwrap().into(),
                        budget: cap,
                        state: match row["kind"].as_str().unwrap() {
                            "missing" => SubmittedOutput::Missing,
                            "captured" => SubmittedOutput::Captured {
                                bytes: contents.len() as u64,
                                sha256: Sha256::digest(contents).into(),
                                path: "inputs/outputs/a.out".into(),
                            },
                            "too_large" => SubmittedOutput::TooLarge { bytes: cap + 1 },
                            _ => panic!("invalid vector kind"),
                        },
                    }
                })
                .collect();
            let digest = fingerprint(vector["pattern"].as_str().unwrap(), cap, &outputs).unwrap();
            let expected = vector["sha256"].as_str().unwrap();
            for (index, byte) in digest.into_iter().enumerate() {
                assert_eq!(
                    byte,
                    u8::from_str_radix(&expected[index * 2..index * 2 + 2], 16).unwrap()
                );
            }
        }
    }

    #[test]
    fn fingerprint_commits_to_mapping_cap_missing_marker_and_frozen_bytes() {
        let root = Directory::new();
        let missing = capture(&root.0, &mapping(), 4, None, None);
        let before = fingerprint("{test}.out", 4, &missing).unwrap();
        fs::write(root.0.join("a.out"), b"").unwrap();
        let captured = capture(&root.0, &mapping(), 4, Some(&root.0.join("frozen")), None);
        let after = fingerprint("{test}.out", 4, &captured).unwrap();
        assert_ne!(before, after);
        assert_ne!(after, fingerprint("else/{test}.out", 4, &captured).unwrap());
        assert_ne!(after, fingerprint("{test}.out", 5, &captured).unwrap());
        fs::write(root.0.join("a.out"), b"edit").unwrap();
        assert_eq!(after, fingerprint("{test}.out", 4, &captured).unwrap());
        let changed = capture(&root.0, &mapping(), 4, None, None);
        assert_ne!(after, fingerprint("{test}.out", 4, &changed).unwrap());
        assert_eq!(fs::read(root.0.join("frozen").join("a.out")).unwrap(), b"");
    }
}
