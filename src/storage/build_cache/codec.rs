use super::{key::native_bytes, *};
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

// Inspect only the version envelope first. A future schema can legitimately
// contain scalar forms that schema 1 disallows; never evict it for that reason.
#[derive(serde::Deserialize)]
struct VersionPrefix {
    key_version: Option<String>,
}
#[derive(serde::Deserialize)]
struct SchemaPrefix {
    schema: u32,
}

fn require(ok: bool) -> Result<(), Invalid> {
    if ok { Ok(()) } else { Err(Invalid::Malformed) }
}
fn file_digest(bytes: u64, digest: &str) -> bool {
    hex(digest) && (bytes != 0 || digest == sha256(b""))
}
fn newer_key_version(value: &str) -> bool {
    value
        .strip_prefix("cpf-build-cache-v")
        .is_some_and(|version| {
            version
                .parse::<u64>()
                .is_ok_and(|number| number > 1 && version == number.to_string())
        })
}
pub(super) fn hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 32
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}
fn text(value: &Native) -> Result<(), Invalid> {
    require(
        !value.0.as_encoded_bytes().contains(&0) && native_bytes(&value.0).len() <= MANIFEST_LIMIT,
    )
}
pub(super) fn relative(value: &Native, empty: bool) -> Result<(), Invalid> {
    text(value)?;
    let bytes = value.0.as_encoded_bytes();
    if bytes.is_empty() {
        return require(empty);
    }
    require(
        !bytes.starts_with(b"/")
            && !bytes.starts_with(b"\\\\")
            && !(bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
            && (!cfg!(windows) || !bytes.contains(&b'\\'))
            && bytes
                .split(|b| *b == b'/')
                .all(|p| !p.is_empty() && p != b"." && p != b".."),
    )?;
    require(
        Path::new(&value.0)
            .components()
            .all(|c| matches!(c, Component::Normal(_))),
    )
}
pub(super) fn join_relative(base: &Path, value: &Native) -> Result<PathBuf, Invalid> {
    relative(value, true)?;
    let mut result = base.to_path_buf();
    for component in Path::new(&value.0).components() {
        let Component::Normal(name) = component else {
            return Err(Invalid::Malformed);
        };
        result.push(name);
    }
    Ok(result)
}
pub(super) fn collision(path: &Native) -> Vec<Vec<u8>> {
    Path::new(&path.0)
        .components()
        .map(|c| {
            c.as_os_str().to_str().map_or_else(
                || native_bytes(c.as_os_str()),
                |s| crate::names::collision_key(s).into_bytes(),
            )
        })
        .collect()
}
fn unique_paths(paths: &[Native]) -> Result<(), Invalid> {
    let mut seen = BTreeSet::new();
    for path in paths {
        relative(path, false)?;
        require(seen.insert(collision(path)))?;
    }
    Ok(())
}
pub(super) fn declaration(value: &Declaration) -> Result<(), Invalid> {
    match value {
        Declaration::File { name } => relative(name, false),
        Declaration::Dir { required } => {
            require(!required.is_empty())?;
            unique_paths(required)
        }
    }
}
fn mode(mode: u32, directory: bool, windows: bool) -> bool {
    if windows {
        if directory {
            matches!(mode, 0o555 | 0o755)
        } else {
            matches!(mode, 0o444 | 0o644 | 0o555 | 0o755)
        }
    } else {
        mode <= 0o777
    }
}
impl Recipe {
    pub fn validate(&self) -> Result<(), Invalid> {
        if self.key_version != KEY_VERSION {
            return Err(Invalid::Malformed);
        }
        require(matches!(self.os.as_str(), "linux" | "macos" | "windows") && token(&self.arch))?;
        let windows = self.os == "windows";
        let platform = if windows {
            crate::config::Platform::Windows
        } else {
            crate::config::Platform::Linux
        };
        for absolute in [&self.program, &self.cache_root] {
            text(absolute)?;
            require(crate::config::syntax::native_absolute(
                &absolute.0,
                platform,
            ))?;
        }
        require(hex(&self.program_sha256))?;
        let salt = self.salt.0.to_str().ok_or(Invalid::Malformed)?;
        require(salt.len() <= 1024 && !salt.contains('\0'))?;
        require(
            self.cwd == [Part::Cwd]
                && self.argv.len() <= MANIFEST_LIMIT
                && self.env.len() <= MANIFEST_LIMIT,
        )?;
        require(
            self.limits.len() <= 4 && (1000..=86_400_000_000).contains(&self.wall_deadline_us),
        )?;
        for stream in [&self.stdout, &self.stderr] {
            require((1..=1_u64 << 40).contains(&stream.budget))?;
        }
        let mut last = None;
        for limit in &self.limits {
            let kind = limit.kind.token();
            require(
                last.is_none_or(|prev| prev < kind) && limit.configured > 0 && limit.normalised > 0,
            )?;
            last = Some(kind);
            match limit.kind {
                LimitKind::CpuTime => require(
                    limit.configured <= 86400 && limit.configured == limit.normalised && !windows,
                )?,
                LimitKind::CgroupPids => require(
                    self.os == "linux"
                        && limit.configured <= 4_194_304
                        && limit.configured == limit.normalised,
                )?,
                LimitKind::JobCommit => require(windows && limit.normalised >= limit.configured)?,
                LimitKind::CgroupMemory => require(
                    self.os == "linux"
                        && limit.normalised >= limit.configured
                        && limit.normalised < u64::MAX,
                )?,
                LimitKind::SampledMemory => require(
                    self.os == "macos"
                        && limit.normalised >= limit.configured
                        && limit.normalised < u64::MAX,
                )?,
                LimitKind::AddressSpace => require(
                    self.os == "linux"
                        && limit.normalised >= limit.configured
                        && limit.normalised < u64::MAX,
                )?,
            }
        }
        declaration(&self.declaration)?;
        if windows {
            let declaration_paths: Vec<_> = match &self.declaration {
                Declaration::File { name } => vec![name],
                Declaration::Dir { required } => required.iter().collect(),
            };
            require(
                declaration_paths
                    .iter()
                    .all(|p| !p.0.as_encoded_bytes().contains(&b'\\')),
            )?;
        }
        text(&self.language)?;
        require(!self.language.0.is_empty())?;
        if let Some(entry) = &self.entry {
            text(entry)?;
        }
        let paths: Vec<_> = self.inputs.iter().map(|i| i.path.clone()).collect();
        unique_paths(&paths)?;
        require(
            self.inputs
                .windows(2)
                .all(|w| native_bytes(&w[0].path.0) < native_bytes(&w[1].path.0)),
        )?;
        let captured: BTreeSet<_> = paths.iter().cloned().collect();
        let mut listed = BTreeSet::new();
        for list in [
            &self.lists.sources,
            &self.lists.support_files,
            &self.lists.solution_files,
            &self.lists.assets,
        ] {
            unique_paths(list)?;
            for path in list {
                require(captured.contains(path))?;
                listed.insert(path.clone());
            }
        }
        require(!captured.is_empty() && captured == listed)?;
        for input in &self.inputs {
            require(!windows || !input.path.0.as_encoded_bytes().contains(&b'\\'))?;
            require(mode(input.mode, false, windows) && file_digest(input.bytes, &input.sha256))?;
        }
        // In component order, any file/descendant conflict is adjacent. This
        // avoids quadratic ancestor expansion for a long untrusted path.
        let path_keys: BTreeSet<_> = paths.iter().map(collision).collect();
        let mut previous: Option<&Vec<Vec<u8>>> = None;
        for key in &path_keys {
            require(previous.is_none_or(|parent| !key.starts_with(parent)))?;
            previous = Some(key);
        }
        let validate_value = |value: &Value| -> Result<(), Invalid> {
            require(value.len() <= MANIFEST_LIMIT)?;
            let mut literal = false;
            for part in value {
                match part {
                    Part::Literal { value } => {
                        text(value)?;
                        require(!literal && !value.0.is_empty())?;
                        literal = true;
                    }
                    Part::Source { path } => {
                        relative(path, false)?;
                        require(captured.contains(path))?;
                        literal = false;
                    }
                    Part::Output { path } => {
                        relative(path, true)?;
                        require(!windows || !path.0.as_encoded_bytes().contains(&b'\\'))?;
                        literal = false;
                    }
                    Part::Cwd | Part::WorkRoot => literal = false,
                }
            }
            Ok(())
        };
        for arg in &self.argv {
            validate_value(arg)?;
        }
        let mut names = BTreeSet::new();
        let mut previous = None;
        for env in &self.env {
            text(&env.name)?;
            let bytes = native_bytes(&env.name.0);
            require(previous.as_ref().is_none_or(|prev| prev < &bytes))?;
            previous = Some(bytes);
            let name = env.name.0.as_encoded_bytes();
            require(!name.contains(&b'=') && (!windows || !name.is_empty()))?;
            let reserved = env.name.0.to_string_lossy();
            require(if windows {
                !reserved.to_ascii_uppercase().starts_with("CPF_")
            } else {
                !reserved.starts_with("CPF_")
            })?;
            require(names.insert(crate::config::env_name_fold_os(platform, &env.name.0)))?;
            if let Some(value) = &env.value {
                validate_value(value)?;
            }
        }
        for name in super::key::ALLOW {
            require(names.contains(&crate::config::env_name_fold_os(
                platform,
                std::ffi::OsStr::new(name),
            )))?;
        }
        if serde_json::to_vec(self)
            .map_err(|_| Invalid::Malformed)?
            .len()
            > MANIFEST_LIMIT
        {
            return Err(Invalid::TooLarge);
        }
        Ok(())
    }
}
fn host_page_size() -> Result<u64, Invalid> {
    #[cfg(unix)]
    {
        // SAFETY: sysconf reads a scalar host property and takes no pointers.
        u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).map_err(|_| Invalid::Malformed)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
        let mut info = SYSTEM_INFO::default();
        // SAFETY: info is a valid, writable output structure for this call.
        unsafe {
            GetSystemInfo(&mut info);
        }
        Ok(u64::from(info.dwPageSize))
    }
}
fn validate_host_limits(recipe: &Recipe) -> Result<(), Invalid> {
    for limit in &recipe.limits {
        if recipe.os == std::env::consts::OS
            && !matches!(limit.kind, LimitKind::CpuTime | LimitKind::CgroupPids)
        {
            // Host checks belong to the codec boundary, never the pure key.
            let page = host_page_size()?;
            #[cfg(unix)]
            #[allow(clippy::unnecessary_cast)] // rlim_t differs by Unix OS.
            let maximum = if limit.kind == LimitKind::AddressSpace {
                libc::RLIM_INFINITY as u64
            } else {
                u64::MAX
            };
            #[cfg(windows)]
            let maximum = usize::MAX as u64;
            require(
                crate::supervisor::normalise_limit(limit.configured, page, maximum).ok()
                    == Some(limit.normalised),
            )?;
        }
    }
    Ok(())
}

fn timestamp(value: &str) -> bool {
    let b = value.as_bytes();
    if b.len() != 24
        || b.iter().enumerate().any(|(i, b)| match i {
            4 | 7 => *b != b'-',
            10 => *b != b'T',
            13 | 16 => *b != b':',
            19 => *b != b'.',
            23 => *b != b'Z',
            _ => !b.is_ascii_digit(),
        })
    {
        return false;
    }
    let n = |a: usize, b: usize| value[a..b].parse::<u32>().unwrap_or(0);
    let year = n(0, 4);
    let month = n(5, 7);
    let day = n(8, 10);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => 28 + u32::from(year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)),
        _ => 0,
    };
    day > 0 && day <= days && n(11, 13) <= 23 && n(14, 16) <= 59 && n(17, 19) <= 59
}
impl Manifest {
    pub fn new(
        recipe: Recipe,
        source_job: String,
        created_at: String,
        artifact: Artifact,
        tree: Vec<TreeEntry>,
    ) -> Result<Self, Invalid> {
        let value = Self {
            schema: 1,
            document: "build_cache_manifest".into(),
            platform: if recipe.os == "windows" {
                "windows"
            } else {
                "unix"
            }
            .into(),
            key: recipe.key()?,
            key_version: recipe.key_version.clone(),
            os: recipe.os.clone(),
            arch: recipe.arch.clone(),
            source_job,
            created_at,
            recipe_sha256: sha256(&serde_json::to_vec(&recipe).map_err(|_| Invalid::Malformed)?),
            program: recipe.program.clone(),
            program_sha256: recipe.program_sha256.clone(),
            salt_sha256: sha256(&native_bytes(&recipe.salt.0)),
            inputs: recipe.inputs.clone(),
            declaration: recipe.declaration.clone(),
            artifact,
            tree,
            recipe,
        };
        value.validate(&value.key)?;
        Ok(value)
    }
    pub fn encode(&self) -> Result<Vec<u8>, Invalid> {
        self.validate(&self.key)?;
        let bytes = serde_json::to_vec(self).map_err(|_| Invalid::Malformed)?;
        if bytes.len() > MANIFEST_LIMIT {
            return Err(Invalid::TooLarge);
        }
        Ok(bytes)
    }
    pub fn decode(bytes: &[u8], containing_key: &str) -> Result<Self, Invalid> {
        if bytes.len() > MANIFEST_LIMIT {
            return Err(Invalid::TooLarge);
        }
        let schema: SchemaPrefix = serde_json::from_slice(bytes).map_err(|_| Invalid::Malformed)?;
        if schema.schema > 1 {
            return Err(Invalid::Newer);
        }
        let version: VersionPrefix =
            serde_json::from_slice(bytes).map_err(|_| Invalid::Malformed)?;
        if version
            .key_version
            .as_deref()
            .is_some_and(newer_key_version)
        {
            return Err(Invalid::Newer);
        }
        let json = crate::report::wire::read::read_json(bytes).map_err(|_| Invalid::Malformed)?;
        let value: Self = serde_json::from_slice(bytes).map_err(|_| Invalid::Malformed)?;
        // Reject alternate enum representations and any scalar accepted more
        // permissively by serde than the wire schema (not writer key order).
        let expected = serde_json::to_value(&value).map_err(|_| Invalid::Malformed)?;
        require(json == expected)?;
        value.validate(containing_key)?;
        Ok(value)
    }
    fn validate(&self, key: &str) -> Result<(), Invalid> {
        self.recipe.validate()?;
        validate_host_limits(&self.recipe)?;
        require(
            self.schema == 1
                && self.document == "build_cache_manifest"
                && hex(key)
                && self.key == key,
        )?;
        require(
            self.key_version == self.recipe.key_version
                && self.os == self.recipe.os
                && self.arch == self.recipe.arch
                && self.program == self.recipe.program
                && self.program_sha256 == self.recipe.program_sha256
                && self.inputs == self.recipe.inputs
                && self.declaration == self.recipe.declaration,
        )?;
        require(
            self.platform
                == if self.os == "windows" {
                    "windows"
                } else {
                    "unix"
                },
        )?;
        require(
            super::super::job::JobId::parse(&self.source_job).is_ok()
                && timestamp(&self.created_at),
        )?;
        require(
            self.recipe_sha256
                == sha256(&serde_json::to_vec(&self.recipe).map_err(|_| Invalid::Malformed)?)
                && self.salt_sha256 == sha256(&native_bytes(&self.recipe.salt.0))
                && key == self.recipe.key()?,
        )?;
        let windows = self.os == "windows";
        match (&self.declaration, &self.artifact) {
            (
                Declaration::File { .. },
                Artifact::File {
                    mode: m,
                    sha256,
                    bytes,
                },
            ) => require(
                mode(*m, false, windows) && file_digest(*bytes, sha256) && self.tree.is_empty(),
            )?,
            (
                Declaration::Dir { required },
                Artifact::Tree {
                    bytes,
                    sha256: digest,
                },
            ) => {
                require(!self.tree.is_empty() && self.tree.len() <= TREE_LIMIT)?;
                require(
                    matches!(&self.tree[0], TreeEntry::Directory { path, .. } if path.0.is_empty()),
                )?;
                let mut directories = BTreeSet::new();
                let mut paths = BTreeSet::new();
                let mut files = BTreeSet::new();
                let mut sum = 0_u64;
                let mut previous = None;
                for row in &self.tree {
                    relative(row.path(), true)?;
                    require(!windows || !row.path().0.as_encoded_bytes().contains(&b'\\'))?;
                    let raw = native_bytes(&row.path().0);
                    require(previous.as_ref().is_none_or(|prev| prev < &raw))?;
                    previous = Some(raw);
                    require(
                        mode(
                            row.mode(),
                            matches!(row, TreeEntry::Directory { .. }),
                            windows,
                        ) && paths.insert(collision(row.path())),
                    )?;
                    if !row.path().0.is_empty() {
                        let parent = Path::new(&row.path().0)
                            .parent()
                            .ok_or(Invalid::Malformed)?;
                        require(directories.contains(&Native::new(parent)))?;
                    }
                    match row {
                        TreeEntry::Directory { path, .. } => {
                            directories.insert(path.clone());
                        }
                        TreeEntry::File {
                            path,
                            bytes,
                            sha256,
                            ..
                        } => {
                            require(file_digest(*bytes, sha256))?;
                            sum = sum.checked_add(*bytes).ok_or(Invalid::Malformed)?;
                            files.insert(path.clone());
                        }
                    }
                }
                require(
                    required.iter().all(|p| files.contains(p))
                        && sum == *bytes
                        && tree_digest(&self.tree)? == *digest,
                )?;
            }
            _ => return Err(Invalid::Malformed),
        }
        Ok(())
    }
}

impl Usage {
    pub fn new(key: String, last_used_at: String) -> Result<Self, Invalid> {
        let usage = Self {
            schema: 1,
            document: "build_cache_usage".into(),
            platform: if cfg!(windows) { "windows" } else { "unix" }.into(),
            last_used_at,
            key,
        };
        usage.validate(&usage.key)?;
        Ok(usage)
    }
    fn validate(&self, key: &str) -> Result<(), Invalid> {
        require(
            self.schema == 1
                && self.document == "build_cache_usage"
                && self.key == key
                && hex(key)
                && self.platform == if cfg!(windows) { "windows" } else { "unix" }
                && timestamp(&self.last_used_at),
        )
    }
    pub fn encode(&self) -> Result<Vec<u8>, Invalid> {
        self.validate(&self.key)?;
        let bytes = serde_json::to_vec(self).map_err(|_| Invalid::Malformed)?;
        if bytes.len() > 1024 {
            return Err(Invalid::TooLarge);
        }
        Ok(bytes)
    }
    pub fn decode(bytes: &[u8], key: &str) -> Result<Self, Invalid> {
        if bytes.len() > 1024 {
            return Err(Invalid::TooLarge);
        }
        let version: SchemaPrefix =
            serde_json::from_slice(bytes).map_err(|_| Invalid::Malformed)?;
        if version.schema > 1 {
            return Err(Invalid::Newer);
        }
        crate::report::wire::read::read_json(bytes).map_err(|_| Invalid::Malformed)?;
        let usage: Self = serde_json::from_slice(bytes).map_err(|_| Invalid::Malformed)?;
        usage.validate(key)?;
        Ok(usage)
    }
}
