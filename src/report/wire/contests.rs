use super::value::{Error, Result};
use crate::{contests::ContestEntry, report::DocumentKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Public contest listing. Integers here are JSON numbers, as specified by W4d.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContestsDocument {
    pub schema: u32,
    pub document: DocumentKind,
    pub platform: String,
    pub site: String,
    pub kind: String,
    pub refreshed_at: Option<String>,
    pub from_cache: bool,
    pub entries: Vec<ContestEntry>,
    pub query: Option<String>,
}
pub(super) fn validate(value: &ContestsDocument) -> Result<()> {
    if value.schema != 1
        || value.document != DocumentKind::Contests
        || !["unix", "windows"].contains(&value.platform.as_str())
        || !["atcoder", "codeforces"].contains(&value.site.as_str())
        || !["contest", "gym"].contains(&value.kind.as_str())
        || (value.kind == "gym" && value.site != "codeforces")
        || value
            .refreshed_at
            .as_ref()
            .is_some_and(|value| !crate::contests::utc_timestamp(value))
    {
        return Err(Error("invalid contests envelope"));
    }
    let query = value
        .query
        .as_ref()
        .map(|text| crate::query::Query::parse(text, crate::query::CONTEST_FIELDS))
        .transpose()
        .map_err(|_| Error("invalid contest query"))?;
    let scored = query.is_some_and(|query| query.has_words);
    let mut seen = BTreeSet::new();
    if value.entries.iter().any(|entry| {
        !entry.validate(&value.site, &value.kind)
            || entry.score.is_some() != scored
            || !seen.insert(&entry.identity)
    }) {
        return Err(Error("invalid contest entry"));
    }
    Ok(())
}
pub fn encode_contests(value: &ContestsDocument) -> Result<Vec<u8>> {
    validate(value)?;
    serde_json::to_vec(value).map_err(|_| Error("cannot encode contests"))
}

#[cfg(test)]
mod tests;
