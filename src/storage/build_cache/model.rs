use crate::report::wire;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::ffi::{OsStr, OsString};

pub const KEY_VERSION: &str = "cpf-build-cache-v2";
pub const MANIFEST_LIMIT: usize = 1_048_576;
pub const TREE_LIMIT: usize = 4096;

/// Lossless report `ns`, with strict canonical representation on read.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Native(pub OsString);
impl Native {
    pub fn new(value: impl AsRef<OsStr>) -> Self {
        Self(value.as_ref().to_owned())
    }
}
impl Serialize for Native {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let value: serde_json::Value = serde_json::from_slice(&wire::encode_native(&self.0))
            .map_err(<S::Error as serde::ser::Error>::custom)?;
        value.serialize(s)
    }
}
impl<'de> Deserialize<'de> for Native {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(d)?;
        if value.as_object().is_none_or(|o| o.len() != 1) {
            return Err(serde::de::Error::custom("native member count"));
        }
        let bytes = serde_json::to_vec(&value).map_err(<D::Error as serde::de::Error>::custom)?;
        wire::decode_native(&bytes)
            .map(Self)
            .map_err(<D::Error as serde::de::Error>::custom)
    }
}

pub(super) mod decimal {
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(n: &u64, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&n.to_string())
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
        let text = String::deserialize(d)?;
        let n: u64 = text
            .parse()
            .map_err(<D::Error as serde::de::Error>::custom)?;
        if text != n.to_string() {
            return Err(serde::de::Error::custom("noncanonical decimal"));
        }
        Ok(n)
    }
}
fn required_option<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    Option::<T>::deserialize(d)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub path: Native,
    pub mode: u32,
    #[serde(with = "decimal")]
    pub bytes: u64,
    pub sha256: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Declaration {
    File { name: Native },
    Dir { required: Vec<Native> },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Artifact {
    File {
        mode: u32,
        #[serde(with = "decimal")]
        bytes: u64,
        sha256: String,
    },
    Tree {
        #[serde(with = "decimal")]
        bytes: u64,
        sha256: String,
    },
}
impl Artifact {
    pub fn bytes(&self) -> u64 {
        match self {
            Self::File { bytes, .. } | Self::Tree { bytes, .. } => *bytes,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TreeEntry {
    Directory {
        path: Native,
        mode: u32,
    },
    File {
        path: Native,
        mode: u32,
        #[serde(with = "decimal")]
        bytes: u64,
        sha256: String,
    },
}
impl TreeEntry {
    pub fn path(&self) -> &Native {
        match self {
            Self::Directory { path, .. } | Self::File { path, .. } => path,
        }
    }
    pub fn mode(&self) -> u32 {
        match self {
            Self::Directory { mode, .. } | Self::File { mode, .. } => *mode,
        }
    }
}
/// One string, assembled by concatenation. Empty means the empty native string.
pub type Value = Vec<Part>;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Part {
    Literal { value: Native },
    Source { path: Native },
    Output { path: Native },
    Cwd,
    WorkRoot,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvEntry {
    pub name: Native,
    #[serde(deserialize_with = "required_option")]
    pub value: Option<Value>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Stdin {
    Null,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sink {
    File,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Exceed {
    Kill,
    Discard,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stream {
    pub sink: Sink,
    #[serde(with = "decimal")]
    pub budget: u64,
    pub on_exceed: Exceed,
    pub events: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitKind {
    AddressSpace,
    JobCommit,
    CgroupMemory,
    SampledMemory,
    CgroupPids,
    CpuTime,
}
impl LimitKind {
    pub fn token(self) -> &'static str {
        match self {
            Self::AddressSpace => "address_space",
            Self::JobCommit => "job_commit",
            Self::CgroupMemory => "cgroup_memory",
            Self::SampledMemory => "sampled_memory",
            Self::CgroupPids => "cgroup_pids",
            Self::CpuTime => "cpu_time",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limit {
    pub kind: LimitKind,
    #[serde(with = "decimal")]
    pub configured: u64,
    #[serde(with = "decimal")]
    pub normalised: u64,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputLists {
    pub sources: Vec<Native>,
    pub support_files: Vec<Native>,
    pub solution_files: Vec<Native>,
    pub assets: Vec<Native>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub key_version: String,
    pub os: String,
    pub arch: String,
    pub cache_root: Native,
    pub salt: Native,
    pub program: Native,
    pub program_sha256: String,
    pub argv: Vec<Value>,
    pub cwd: Value,
    pub env: Vec<EnvEntry>,
    pub stdin: Stdin,
    pub stdout: Stream,
    pub stderr: Stream,
    #[serde(with = "decimal")]
    pub wall_deadline_us: u64,
    pub limits: Vec<Limit>,
    pub declaration: Declaration,
    pub language: Native,
    #[serde(deserialize_with = "required_option")]
    pub profile: Option<String>,
    #[serde(deserialize_with = "required_option")]
    pub entry: Option<Native>,
    pub lists: InputLists,
    pub inputs: Vec<Input>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: u32,
    pub document: String,
    pub platform: String,
    pub key: String,
    pub key_version: String,
    pub os: String,
    pub arch: String,
    pub source_job: String,
    pub created_at: String,
    pub recipe_sha256: String,
    pub program: Native,
    pub program_sha256: String,
    pub salt_sha256: String,
    pub inputs: Vec<Input>,
    pub declaration: Declaration,
    pub artifact: Artifact,
    pub tree: Vec<TreeEntry>,
    pub recipe: Recipe,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Invalid {
    Malformed,
    TooLarge,
    Newer,
}
impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Invalid {}

/// Mutable use metadata is separate from the immutable complete entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Usage {
    pub schema: u32,
    pub document: String,
    pub platform: String,
    pub last_used_at: String,
    pub key: String,
}
