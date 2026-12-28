use super::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};

pub(super) fn native_bytes(value: &OsStr) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        value.as_bytes().to_vec()
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        value.encode_wide().flat_map(u16::to_le_bytes).collect()
    }
}
pub fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Default)]
struct Frame(Sha256);
impl Frame {
    fn number(&mut self, n: u64) {
        self.0.update(n.to_le_bytes());
    }
    fn bytes(&mut self, bytes: &[u8]) {
        self.number(bytes.len() as u64);
        self.0.update(bytes);
    }
    fn text(&mut self, text: &str) {
        self.bytes(text.as_bytes());
    }
    fn native(&mut self, n: &Native) {
        self.bytes(&native_bytes(&n.0));
    }
    fn digest(&mut self, text: &str) -> Result<(), Invalid> {
        if !super::codec::hex(text) {
            return Err(Invalid::Malformed);
        }
        // Validated lowercase hex64, encoded as the content digest's 32 bytes.
        let mut digest = [0; 32];
        for (out, pair) in digest.iter_mut().zip(text.as_bytes().as_chunks::<2>().0) {
            let digit = |b: u8| if b <= b'9' { b - b'0' } else { b - b'a' + 10 };
            *out = digit(pair[0]) * 16 + digit(pair[1]);
        }
        self.bytes(&digest);
        Ok(())
    }
    fn value(&mut self, value: &Value) {
        self.number(value.len() as u64);
        for part in value {
            match part {
                Part::Literal { value } => {
                    self.text("literal");
                    self.native(value);
                }
                Part::Source { path } => {
                    self.text("source");
                    self.native(path);
                }
                Part::Output { path } => {
                    self.text("output");
                    self.native(path);
                }
                Part::Cwd => self.text("cwd"),
                Part::WorkRoot => self.text("work_root"),
            }
        }
    }
    fn declaration(&mut self, declaration: &Declaration) {
        match declaration {
            Declaration::File { name } => {
                self.text("file");
                self.native(name);
            }
            Declaration::Dir { required } => {
                self.text("dir");
                self.paths(required);
            }
        }
    }
    fn paths(&mut self, paths: &[Native]) {
        self.number(paths.len() as u64);
        for path in paths {
            self.native(path);
        }
    }
    fn finish(self) -> String {
        format!("{:x}", self.0.finalize())
    }
}
impl Recipe {
    /// Pure E §2.2 binary-framed key, independent of JSON and rendered paths.
    /// Validation precedes hashing, so malformed recipes cannot name entries.
    pub fn key(&self) -> Result<String, Invalid> {
        self.validate()?;
        let mut f = Frame::default();
        f.text(&self.key_version);
        f.text(&self.os);
        f.text(&self.arch);
        f.native(&self.cache_root);
        f.native(&self.salt);
        f.native(&self.program);
        f.digest(&self.program_sha256)?;
        f.number(self.argv.len() as u64);
        for value in &self.argv {
            f.value(value);
        }
        f.value(&self.cwd);
        f.number(self.env.len() as u64);
        for env in &self.env {
            f.native(&env.name);
            match &env.value {
                None => f.text("none"),
                Some(value) => {
                    f.text("some");
                    f.value(value);
                }
            }
        }
        f.text("null");
        for stream in [&self.stdout, &self.stderr] {
            f.text("file");
            f.number(stream.budget);
            f.text(match stream.on_exceed {
                Exceed::Kill => "kill",
                Exceed::Discard => "discard",
            });
            f.0.update([u8::from(stream.events)]);
        }
        f.number(self.wall_deadline_us);
        f.number(self.limits.len() as u64);
        for limit in &self.limits {
            f.text(limit.kind.token());
            f.number(limit.configured);
            f.number(limit.normalised);
        }
        f.declaration(&self.declaration);
        f.native(&self.language);
        f.text(self.profile.as_deref().unwrap_or(""));
        match &self.entry {
            None => f.text("none"),
            Some(entry) => {
                f.text("some");
                f.native(entry);
            }
        }
        f.number(self.inputs.len() as u64);
        for input in &self.inputs {
            f.native(&input.path);
            f.number(u64::from(input.mode));
            f.digest(&input.sha256)?;
        }
        for list in [
            &self.lists.sources,
            &self.lists.support_files,
            &self.lists.solution_files,
            &self.lists.assets,
        ] {
            f.paths(list);
        }
        Ok(f.finish())
    }

    /// Render one typed string only after the key is known. Path components
    /// are joined individually; literal text is never searched or rewritten.
    pub fn render(&self, value: &[Part]) -> Result<OsString, Invalid> {
        let key = self.key()?;
        let root = std::path::PathBuf::from(&self.cache_root.0)
            .join("builds")
            .join(key)
            .join("build");
        let mut output = OsString::new();
        for part in value {
            match part {
                Part::Literal { value } => output.push(&value.0),
                Part::Source { path } => {
                    if !self.inputs.iter().any(|input| input.path == *path) {
                        return Err(Invalid::Malformed);
                    }
                    output.push(super::codec::join_relative(&root.join("inputs"), path)?)
                }
                Part::Output { path } => {
                    output.push(super::codec::join_relative(&root.join("output"), path)?)
                }
                Part::Cwd => output.push(root.join("cwd")),
                Part::WorkRoot => output.push(&root),
            }
        }
        Ok(output)
    }
}

pub fn tree_digest(tree: &[TreeEntry]) -> Result<String, Invalid> {
    if tree.len() > TREE_LIMIT {
        return Err(Invalid::TooLarge);
    }
    let mut f = Frame::default();
    f.text("cpf-artifact-tree-v1");
    f.number(tree.len() as u64);
    for row in tree {
        f.text(match row {
            TreeEntry::Directory { .. } => "directory",
            TreeEntry::File { .. } => "file",
        });
        f.native(row.path());
        f.number(u64::from(row.mode()));
        if let TreeEntry::File { bytes, sha256, .. } = row {
            f.number(*bytes);
            f.digest(sha256)?;
        }
    }
    Ok(f.finish())
}

pub(super) const ALLOW: &[&str] = &[
    "PATH",
    "LANG",
    "LANGUAGE",
    "TZ",
    "SOURCE_DATE_EPOCH",
    "CC",
    "CXX",
    "CFLAGS",
    "CXXFLAGS",
    "CPPFLAGS",
    "LDFLAGS",
    "CPATH",
    "C_INCLUDE_PATH",
    "CPLUS_INCLUDE_PATH",
    "LIBRARY_PATH",
    "LD_LIBRARY_PATH",
    "DYLD_LIBRARY_PATH",
    "DYLD_FALLBACK_LIBRARY_PATH",
    "SDKROOT",
    "MACOSX_DEPLOYMENT_TARGET",
    "DEVELOPER_DIR",
    "COMPILER_PATH",
    "GCC_EXEC_PREFIX",
    "JAVA_HOME",
    "CLASSPATH",
    "JAVA_TOOL_OPTIONS",
    "_JAVA_OPTIONS",
    "JDK_JAVA_OPTIONS",
    "RUSTFLAGS",
    "RUSTC",
    "RUSTUP_TOOLCHAIN",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "GOPATH",
    "GOROOT",
    "GOFLAGS",
    "PYTHONPATH",
    "PYTHONHOME",
];

/// Select final values from the composed environment. Fixed names are included
/// even when absent. Prefix families include every observed/effective name.
/// `edited_names` includes both sets and removals, including tombstones.
/// Config §5.1 never expands placeholders in env values; retain them literally,
/// including strings resembling managed paths or placeholders.
pub fn keyed_environment(
    final_environment: &[(OsString, OsString)],
    edited_names: &[OsString],
    cache_env: &[String],
) -> Vec<EnvEntry> {
    let platform = crate::config::Platform::host();
    let fold = |name: &OsStr| crate::config::env_name_fold_os(platform, name);
    let final_values: BTreeMap<_, _> = final_environment
        .iter()
        .map(|(n, v)| (fold(n), v))
        .collect();
    let mut names: BTreeMap<_, OsString> = ALLOW
        .iter()
        .map(|n| (fold(OsStr::new(n)), OsString::from(n)))
        .collect();
    for (name, _) in final_environment {
        let text = name.to_string_lossy();
        let family = if cfg!(windows) {
            text.to_ascii_uppercase()
        } else {
            text.into_owned()
        };
        if names.contains_key(&fold(name))
            || family.starts_with("LC_")
            || family.starts_with("GCC_")
        {
            names.insert(fold(name), name.clone());
        }
    }
    for name in edited_names
        .iter()
        .cloned()
        .chain(cache_env.iter().map(OsString::from))
    {
        names.insert(fold(&name), name);
    }
    let mut result: Vec<_> = names
        .into_iter()
        .filter_map(|(folded, name)| {
            let text = name.to_string_lossy();
            let reserved = if cfg!(windows) {
                text.to_ascii_uppercase().starts_with("CPF_")
            } else {
                text.starts_with("CPF_")
            };
            if reserved {
                return None;
            }
            Some(EnvEntry {
                name: Native(name),
                value: final_values.get(&folded).map(|value| {
                    if value.is_empty() {
                        Vec::new()
                    } else {
                        vec![Part::Literal {
                            value: Native((*value).clone()),
                        }]
                    }
                }),
            })
        })
        .collect();
    result.sort_by_key(|e| native_bytes(&e.name.0));
    result
}

/// Phase-3 inputs that cannot be recovered from a declarative stage. Typed
/// argv expansion is supplied by the planner; it must preserve placeholder
/// slots, and include no program argument. Limits are already normalised.
#[derive(Clone, Debug)]
pub struct ResolvedRecipeInputs {
    pub cache_root: Native,
    pub salt: String,
    pub program: Native,
    pub program_sha256: String,
    pub argv: Vec<Value>,
    pub final_environment: Vec<(OsString, OsString)>,
    pub cache_env: Vec<String>,
    pub limits: Vec<Limit>,
    pub output_events: bool,
    pub declaration: Declaration,
    pub language: Native,
    pub profile: Option<String>,
    pub entry: Option<Native>,
    pub lists: InputLists,
    pub inputs: Vec<Input>,
}
impl Recipe {
    /// Build from a validated, composed argv stage and frozen capture. No
    /// filesystem reads, environment access or executable resolution occur.
    pub fn from_stage(
        stage: &crate::config::StagePlan,
        resolved: ResolvedRecipeInputs,
    ) -> Result<Self, Invalid> {
        use crate::config::{CapPolicy, Cwd, EnvEdit, StageCommand, StageKind};
        if stage.kind != StageKind::Build
            || !matches!(stage.command, StageCommand::Argv(_))
            || !matches!(stage.cwd.value, Cwd::Run)
        {
            return Err(Invalid::Malformed);
        }
        let configured_limits = [
            (LimitKind::AddressSpace, stage.limits.address_space.as_ref()),
            (LimitKind::JobCommit, stage.limits.job_commit.as_ref()),
            (LimitKind::CgroupMemory, stage.limits.cgroup_memory.as_ref()),
            (
                LimitKind::SampledMemory,
                stage.limits.sampled_memory.as_ref(),
            ),
            (LimitKind::CgroupPids, stage.limits.cgroup_pids.as_ref()),
            (LimitKind::CpuTime, stage.limits.cpu_time.as_ref()),
        ];
        if resolved.limits.len()
            != configured_limits
                .iter()
                .filter(|(_, limit)| limit.is_some())
                .count()
            || configured_limits.iter().any(|(kind, value)| {
                value.is_some_and(|v| {
                    !resolved
                        .limits
                        .iter()
                        .any(|l| l.kind == *kind && l.configured == v.value)
                })
            })
        {
            return Err(Invalid::Malformed);
        }
        let names: Vec<_> = stage
            .environment
            .iter()
            .map(|edit| match edit {
                EnvEdit::Remove(name) | EnvEdit::Unset(name) | EnvEdit::Set { name, .. } => {
                    OsString::from(&name.value)
                }
            })
            .collect();
        let stream = |cap: &crate::config::StreamCap| Stream {
            sink: Sink::File,
            budget: cap.bytes.value,
            on_exceed: match cap.policy {
                CapPolicy::Kill => Exceed::Kill,
                CapPolicy::Discard => Exceed::Discard,
            },
            events: resolved.output_events,
        };
        let mut recipe = Self {
            key_version: KEY_VERSION.into(),
            os: std::env::consts::OS.into(),
            arch: std::env::consts::ARCH.into(),
            cache_root: resolved.cache_root,
            salt: Native::new(resolved.salt),
            program: resolved.program,
            program_sha256: resolved.program_sha256,
            argv: resolved.argv,
            cwd: vec![Part::Cwd],
            env: keyed_environment(&resolved.final_environment, &names, &resolved.cache_env),
            stdin: Stdin::Null,
            stdout: stream(&stage.stdout),
            stderr: stream(&stage.stderr),
            wall_deadline_us: stage
                .deadline
                .milliseconds
                .value
                .checked_mul(1000)
                .ok_or(Invalid::Malformed)?,
            limits: resolved.limits,
            declaration: resolved.declaration,
            language: resolved.language,
            profile: resolved.profile,
            entry: resolved.entry,
            lists: resolved.lists,
            inputs: resolved.inputs,
        };
        recipe.inputs.sort_by_key(|i| native_bytes(&i.path.0));
        recipe.inputs.dedup();
        recipe.limits.sort_by_key(|l| l.kind.token());
        recipe.validate()?;
        Ok(recipe)
    }
}
