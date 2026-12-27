//! Schema-1 workspace work tabs. Positions are JSON numbers, one-based.
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::value::{Error, Result};
use crate::{report::DocumentKind, storage::tabs::Kind};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabsDocument {
    pub schema: u32,
    pub document: DocumentKind,
    pub platform: String,
    pub current: Option<usize>,
    pub tabs: Vec<TabEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabEntry {
    pub n: usize,
    pub kind: Kind,
    #[serde(rename = "ref")]
    pub reference: String,
    pub name: String,
    pub missing: bool,
    pub status: Option<String>,
}

pub(super) fn validate(value: &TabsDocument) -> Result<()> {
    if value.schema != 1
        || value.document != DocumentKind::Tabs
        || !["unix", "windows"].contains(&value.platform.as_str())
        || value.tabs.len() > crate::storage::tabs::LIMIT
        || value
            .current
            .is_some_and(|n| n == 0 || n > value.tabs.len())
    {
        return Err(Error("invalid tabs envelope"));
    }
    let mut seen = BTreeSet::new();
    for (index, entry) in value.tabs.iter().enumerate() {
        let identity_valid = match entry.kind {
            Kind::Problem => crate::names::ProblemIdentity::parse(&entry.reference)
                .is_ok_and(|id| id.to_string() == entry.reference),
            Kind::Contest => crate::names::Identifier::new(entry.reference.as_str()).is_ok(),
        };
        if entry.n != index + 1
            || !identity_valid
            || entry.name.is_empty()
            || ((entry.missing || entry.kind == Kind::Contest) && entry.status.is_some())
            || !seen.insert((entry.kind, &entry.reference))
        {
            return Err(Error("invalid tab entry"));
        }
    }
    Ok(())
}

pub fn encode_tabs(value: &TabsDocument) -> Result<Vec<u8>> {
    validate(value)?;
    serde_json::to_vec(value).map_err(|_| Error("cannot encode tabs"))
}

#[cfg(test)]
mod tests;
