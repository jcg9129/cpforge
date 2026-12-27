use super::{ContestSource, SourceError};
use crate::{
    contests::{ContestEntry, Phase},
    http::permit::Host,
    sites::adapter::{collapse, fail},
};
use serde::Deserialize;
use std::collections::BTreeSet;

#[derive(Debug)]
pub(super) struct Codeforces {
    pub gym: bool,
}
impl ContestSource for Codeforces {
    fn host(&self) -> Host {
        Host::Codeforces
    }
    fn current_url(&self) -> String {
        format!("https://codeforces.com/api/contest.list?gym={}", self.gym)
    }
    fn parse(&self, body: &[u8], _: bool) -> Result<Vec<ContestEntry>, SourceError> {
        #[derive(Deserialize)]
        struct Reply {
            status: String,
            comment: Option<String>,
            result: Option<Vec<Row>>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Row {
            id: i64,
            name: String,
            phase: String,
            duration_seconds: i64,
            start_time_seconds: Option<i64>,
        }
        let bad = || fail("parser_failure", "metadata");
        let reply: Reply = serde_json::from_slice(body).map_err(|_| bad())?;
        if reply.status != "OK" {
            return Err(SourceError {
                failure: bad(),
                detail: reply.comment.map(|text| {
                    collapse(&text)
                        .chars()
                        .filter(|ch| !ch.is_control())
                        .take(200)
                        .collect()
                }),
            });
        }
        let mut seen = BTreeSet::new();
        reply
            .result
            .ok_or_else(bad)?
            .into_iter()
            .map(|row| {
                let native = if self.gym {
                    format!("gym{}", row.id)
                } else {
                    row.id.to_string()
                };
                let entry = ContestEntry {
                    identity: format!("codeforces:{native}"),
                    title: collapse(&row.name),
                    url: format!(
                        "https://codeforces.com{}",
                        crate::sites::codeforces::contest_path(&native)
                    ),
                    phase: match row.phase.as_str() {
                        "BEFORE" => Phase::Upcoming,
                        "CODING" | "PENDING_SYSTEM_TEST" | "SYSTEM_TEST" => Phase::Running,
                        "FINISHED" => Phase::Ended,
                        _ => return Err(bad().into()),
                    },
                    start: row
                        .start_time_seconds
                        .map(|seconds| {
                            jiff::Timestamp::from_second(seconds).map(|time| time.to_string())
                        })
                        .transpose()
                        .map_err(|_| bad())?,
                    duration_seconds: Some(row.duration_seconds),
                    fetchable: true,
                    score: None,
                };
                if !entry.validate("codeforces", if self.gym { "gym" } else { "contest" })
                    || !seen.insert(entry.identity.clone())
                {
                    return Err(bad().into());
                }
                Ok(entry)
            })
            .collect()
    }
}
