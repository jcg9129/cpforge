//! Public contest data, independent of site parsing and workspace records.
mod command;
#[cfg(feature = "ui")]
pub(crate) mod interactive;
pub(crate) use command::run;

use crate::{
    cli::ContestArgs,
    query::{Item, Query},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Upcoming,
    Running,
    Ended,
}
impl Phase {
    pub fn token(self) -> &'static str {
        match self {
            Self::Upcoming => "upcoming",
            Self::Running => "running",
            Self::Ended => "ended",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContestEntry {
    pub identity: String,
    pub title: String,
    pub url: String,
    pub phase: Phase,
    pub start: Option<String>,
    pub duration_seconds: Option<i64>,
    pub fetchable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<i64>,
}
impl ContestEntry {
    pub(crate) fn validate(&self, site: &str, kind: &str) -> bool {
        crate::names::ContestIdentity::parse(&self.identity).is_ok()
            && self.identity.starts_with(&format!("{site}:"))
            && matches!(crate::sites::resolve(&self.url), Ok(crate::sites::Resolved::Contest(reference))
                if reference.identity == self.identity && reference.url == self.url)
            && (kind == "gym") == self.identity.starts_with("codeforces:gym")
            && !self.title.is_empty()
            && self.title.len() <= 4096
            && !self.title.chars().any(char::is_control)
            && self.start.as_ref().is_none_or(|value| utc_timestamp(value))
            && self.duration_seconds.is_none_or(|value| value >= 0)
            && self.score.is_none_or(|value| value >= 0)
    }
    fn item(&self, kind: &str) -> Item {
        let mut item = Item::new(&format!("{} {}", self.title, self.identity));
        item.title(&self.title);
        item.set("phase", [self.phase.token().into()]);
        item.set("kind", [kind.into()]);
        item.set("start", self.start.clone());
        item
    }
}
pub(crate) fn utc_timestamp(value: &str) -> bool {
    value.ends_with('Z') && value.parse::<jiff::Timestamp>().is_ok()
}

pub(crate) fn select(
    mut entries: Vec<ContestEntry>,
    args: &ContestArgs,
    kind: &str,
    query: Option<&Query>,
    zone: &jiff::tz::TimeZone,
) -> Vec<ContestEntry> {
    let phases = args.upcoming || args.running || args.past;
    entries.retain_mut(|entry| {
        if phases
            && !match entry.phase {
                Phase::Upcoming => args.upcoming,
                Phase::Running => args.running,
                Phase::Ended => args.past,
            }
        {
            return false;
        }
        entry.score = None;
        if let Some(query) = query {
            let Some(score) = query.score(&entry.item(kind), zone) else {
                return false;
            };
            if query.has_words {
                entry.score = Some(score);
            }
        }
        true
    });
    entries.sort_by(|a, b| {
        let rank = |phase| match phase {
            Phase::Running => 0,
            Phase::Upcoming => 1,
            Phase::Ended => 2,
        };
        rank(a.phase)
            .cmp(&rank(b.phase))
            .then_with(|| match (&a.start, &b.start) {
                (Some(a_start), Some(b_start)) => {
                    let a_time = a_start.parse::<jiff::Timestamp>().ok();
                    let b_time = b_start.parse::<jiff::Timestamp>().ok();
                    if a.phase == Phase::Ended {
                        b_time.cmp(&a_time)
                    } else {
                        a_time.cmp(&b_time)
                    }
                }
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            })
            .then_with(|| a.identity.cmp(&b.identity))
    });
    entries
}

pub(crate) fn table(entries: &[ContestEntry], zone: &jiff::tz::TimeZone) -> String {
    use std::fmt::Write as _;
    let mut output = String::from("PHASE     START             DURATION  ID  TITLE\n");
    for entry in entries {
        let start = entry
            .start
            .as_ref()
            .and_then(|value| value.parse::<jiff::Timestamp>().ok())
            .map(|value| {
                value
                    .to_zoned(zone.clone())
                    .strftime("%Y-%m-%d %H:%M")
                    .to_string()
            })
            .unwrap_or_else(|| "-".into());
        let duration = entry
            .duration_seconds
            .map(|value| format!("{}:{:02}", value / 3600, value / 60 % 60))
            .unwrap_or_else(|| "-".into());
        let id = entry
            .identity
            .split_once(':')
            .map_or(entry.identity.as_str(), |(_, id)| id);
        let _ = writeln!(
            output,
            "{:<9} {start:<17} {duration:>8}  {id}  {}",
            entry.phase.token(),
            entry.title
        );
    }
    output
}

#[cfg(test)]
mod tests;
