//! Per-problem site matching; site tables contribute only stage rows.
use std::collections::BTreeSet;

use super::{EffectiveNode, MergedConfig};

pub(super) fn unknown_name<'a>(
    kind: &str,
    name: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> String {
    let closest = candidates.into_iter().min_by_key(|candidate| {
        let mut row: Vec<usize> = (0..=candidate.len()).collect();
        for (i, a) in name.bytes().enumerate() {
            let mut diagonal = row[0];
            row[0] = i + 1;
            for (j, b) in candidate.bytes().enumerate() {
                let old = row[j + 1];
                row[j + 1] = (row[j] + 1)
                    .min(old + 1)
                    .min(diagonal + usize::from(a != b));
                diagonal = old;
            }
        }
        row[candidate.len()]
    });
    let mut message = format!("unknown {kind} {name:?}");
    if let Some(closest) = closest {
        message.push_str(&format!("; did you mean {closest:?}?"));
    }
    message
}

impl MergedConfig {
    pub(crate) fn site_language(&self, language: &str) -> Option<&EffectiveNode> {
        let site = self.matched_site.as_ref()?.string()?;
        self.at(&["sites", site, "languages", language])
    }

    pub(super) fn profile_names(&self, language: &str) -> BTreeSet<&str> {
        [
            self.at(&["languages", language]),
            self.site_language(language),
        ]
        .into_iter()
        .flatten()
        .filter_map(|node| node.get("profiles")?.table())
        .flat_map(|profiles| profiles.keys().map(String::as_str))
        .collect()
    }
}
