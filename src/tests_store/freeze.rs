use super::{Answer, Health, Identifier, TestStore, open_regular};
use crate::storage::inputs::{FrozenFile, InputsError, JobInputs};
use std::fmt;
use std::path::{Path, PathBuf};

pub type TestId = Identifier;

/// Catalog declarations frozen with each test's input and answer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct TestSettings {
    pub group: Option<String>,
    pub check: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrozenAnswer {
    Absent,
    /// A zero length is a deliberately present, empty answer.
    Present {
        path: PathBuf,
        len: u64,
        sha256: [u8; 32],
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrozenTest {
    pub id: TestId,
    pub origin: super::Origin,
    pub input: FrozenFile,
    pub answer: FrozenAnswer,
    pub settings: TestSettings,
}

#[derive(Debug)]
pub struct FrozenManifest {
    entries: Vec<FrozenTest>,
}
impl FrozenManifest {
    pub(crate) fn empty() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
    pub fn entries(&self) -> &[FrozenTest] {
        &self.entries
    }
}

#[derive(Debug)]
pub enum FreezeError {
    Catalog(String),
    UnknownId(TestId),
    /// The same catalog entry was selected more than once.
    DuplicateId(TestId),
    Unhealthy {
        id: TestId,
        role: &'static str,
        path: PathBuf,
        health: Health,
    },
    Inputs(InputsError),
}
impl fmt::Display for FreezeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Catalog(message) => write!(f, "cannot freeze tests: {message}"),
            Self::UnknownId(id) => write!(f, "test {id} is unknown or unregistered"),
            Self::DuplicateId(id) => write!(f, "test {id} is selected more than once"),
            Self::Unhealthy {
                id,
                role,
                path,
                health,
            } => write!(
                f,
                "test {id}: {} file {} is {health}; restore it or run cpf test disable {id}",
                role,
                crate::human::path(path)
            ),
            Self::Inputs(error) => write!(f, "{error}"),
        }
    }
}
impl std::error::Error for FreezeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Inputs(error) => Some(error),
            _ => None,
        }
    }
}
impl From<InputsError> for FreezeError {
    fn from(error: InputsError) -> Self {
        Self::Inputs(error)
    }
}

impl TestStore {
    /// Resolve registered ids exactly in the caller's order. Candidates
    /// never qualify. A failed freeze returns no manifest and cannot be retried
    /// in the same job, even through a newly borrowed inputs capability.
    /// Explicit selection may include disabled entries: the caller filters them
    /// out of default selections. Selecting one entry twice is a
    /// `DuplicateId` error, detected before any file is opened or copied.
    pub fn freeze_into(
        &self,
        ids: &[TestId],
        inputs: &JobInputs<'_>,
    ) -> Result<FrozenManifest, FreezeError> {
        inputs.finish(self.freeze_selected(ids, inputs, false))
    }

    /// Interactive jobs preserve occurrences, each with its own frozen files.
    pub(crate) fn freeze_repeated_into(
        &self,
        ids: &[TestId],
        inputs: &JobInputs<'_>,
    ) -> Result<FrozenManifest, FreezeError> {
        inputs.finish(self.freeze_selected(ids, inputs, true))
    }

    fn freeze_selected(
        &self,
        ids: &[TestId],
        inputs: &JobInputs<'_>,
        repeated: bool,
    ) -> Result<FrozenManifest, FreezeError> {
        inputs.ensure_active()?;
        let catalog = self.catalog().map_err(FreezeError::Catalog)?;
        let by_id: std::collections::BTreeMap<_, _> = catalog
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| (entry.id.as_str(), index))
            .collect();
        let mut chosen = vec![false; catalog.entries.len()];
        let mut selected = Vec::with_capacity(ids.len());
        for id in ids {
            let index = by_id
                .get(id.as_str())
                .copied()
                .ok_or_else(|| FreezeError::UnknownId(id.clone()))?;
            let entry = &catalog.entries[index];
            let duplicate = std::mem::replace(&mut chosen[index], true);
            if duplicate && !repeated {
                return Err(FreezeError::DuplicateId(id.clone()));
            }
            selected.push((entry, duplicate));
        }
        let mut entries = Vec::with_capacity(selected.len());
        for (occurrence, (entry, duplicate)) in selected.into_iter().enumerate() {
            let copy = |source: &str, extension: &str| -> Result<FrozenFile, FreezeError> {
                let path = self.directory.join(source);
                let mut file = open_regular(&path).map_err(|health| FreezeError::Unhealthy {
                    id: entry.id.clone(),
                    role: if extension == "in" { "input" } else { "answer" },
                    path,
                    health,
                })?;
                let name = format!("{}.{extension}", entry.id);
                let relative = if duplicate {
                    Path::new("repeats").join(occurrence.to_string()).join(name)
                } else {
                    PathBuf::from(name)
                };
                inputs
                    .copy(&relative, &mut file)
                    .map_err(FreezeError::Inputs)
            };
            let input = copy(&entry.input, "in")?;
            let answer = match &entry.answer {
                Answer::Absent => FrozenAnswer::Absent,
                Answer::Named(path) => {
                    let file = copy(path, "ans")?;
                    FrozenAnswer::Present {
                        path: file.path,
                        len: file.len,
                        sha256: file.sha256,
                    }
                }
            };
            crate::storage::crash::barrier(&format!("inputs.test_copied#{}", entries.len() + 1));
            entries.push(FrozenTest {
                id: entry.id.clone(),
                origin: entry.origin,
                input,
                answer,
                settings: TestSettings {
                    group: entry.group.clone(),
                    check: entry.check_value.clone(),
                },
            });
        }
        Ok(FrozenManifest { entries })
    }
}
