use super::{ContestSource, SourceError};
use crate::{
    contests::{ContestEntry, Phase},
    http::{Failure, permit::Host},
    sites::{
        Document,
        adapter::{collapse, fail},
        dom::Element,
    },
};
use std::collections::BTreeSet;

#[derive(Debug)]
pub(super) struct AtCoder;
impl ContestSource for AtCoder {
    fn host(&self) -> Host {
        Host::AtCoder
    }
    fn current_url(&self) -> String {
        "https://atcoder.jp/contests/".into()
    }
    fn archive_url(&self, page: u32) -> Option<String> {
        Some(format!("https://atcoder.jp/contests/archive?page={page}"))
    }
    fn parse(&self, body: &[u8], archive: bool) -> Result<Vec<ContestEntry>, SourceError> {
        let doc =
            Document::parse(body, None).map_err(|error| fail(error.class(), error.reason()))?;
        let mut entries = Vec::new();
        let mut seen = BTreeSet::new();
        if archive {
            let bodies: Vec<_> = doc
                .elements()
                .filter(|e| e.is_tag("tbody") && e.parent().is_some_and(|p| p.is_tag("table")))
                .collect();
            if bodies.len() > 1 {
                return Err(fail("parser_failure", "member").into());
            }
            if let Some(body) = bodies.first() {
                rows(*body, Phase::Ended, &mut entries, &mut seen)?;
            }
        } else {
            for (id, phase, required) in [
                ("contest-table-action", Phase::Running, false),
                ("contest-table-upcoming", Phase::Upcoming, true),
                ("contest-table-recent", Phase::Ended, true),
            ] {
                let containers: Vec<_> = doc
                    .elements()
                    .filter(|e| e.is_tag("div") && e.attr("id").as_deref() == Some(id))
                    .collect();
                if containers.len() > 1 || (required && containers.is_empty()) {
                    return Err(fail("parser_failure", "member").into());
                }
                if let Some(container) = containers.first() {
                    let bodies: Vec<_> = container
                        .descendants()
                        .filter(|e| e.is_tag("tbody"))
                        .collect();
                    if bodies.len() != 1 {
                        return Err(fail("parser_failure", "member").into());
                    }
                    rows(bodies[0], phase, &mut entries, &mut seen)?;
                }
            }
        }
        Ok(entries)
    }
}
fn rows(
    body: Element<'_>,
    phase: Phase,
    entries: &mut Vec<ContestEntry>,
    seen: &mut BTreeSet<String>,
) -> Result<(), Failure> {
    let bad = || fail("parser_failure", "member");
    for row in body.children().filter(|e| e.is_tag("tr")) {
        let cells: Vec<_> = row.children().filter(|e| e.is_tag("td")).collect();
        if cells.len() < 3 {
            return Err(bad());
        }
        let times: Vec<_> = cells[0]
            .descendants()
            .filter(|e| e.is_tag("time") && e.has_class("fixtime"))
            .collect();
        let links: Vec<_> = cells[1]
            .descendants()
            .filter(|e| {
                e.is_tag("a")
                    && e.attr("href")
                        .is_some_and(|href| href.starts_with("/contests/"))
            })
            .collect();
        if times.len() != 1 || links.len() != 1 {
            return Err(bad());
        }
        let time = collapse(&times[0].text());
        if time.len() != 24
            || !time.is_ascii()
            || time.as_bytes()[10] != b' '
            || !matches!(time.as_bytes()[19], b'+' | b'-')
        {
            return Err(bad());
        }
        // Convert the explicit numeric offset to RFC 3339 before parsing it.
        let mut time = time;
        time.replace_range(10..11, "T");
        time.insert(22, ':');
        let start = time
            .parse::<jiff::Timestamp>()
            .map_err(|_| bad())?
            .to_string();
        let duration = collapse(&cells[2].text());
        let (hours, minutes) = duration.split_once(':').ok_or_else(bad)?;
        if hours.len() < 2
            || minutes.len() != 2
            || !hours
                .bytes()
                .chain(minutes.bytes())
                .all(|ch| ch.is_ascii_digit())
        {
            return Err(bad());
        }
        let hours: i64 = hours.parse().map_err(|_| bad())?;
        let minutes: i64 = minutes.parse().map_err(|_| bad())?;
        if minutes >= 60 {
            return Err(bad());
        }
        let seconds = hours
            .checked_mul(3600)
            .and_then(|seconds| seconds.checked_add(minutes * 60))
            .ok_or_else(bad)?;
        let href = links[0].attr("href").ok_or_else(bad)?;
        let native = href.strip_prefix("/contests/").ok_or_else(bad)?;
        let entry = ContestEntry {
            identity: format!("atcoder:{native}"),
            title: collapse(&links[0].text()),
            url: format!("https://atcoder.jp/contests/{native}/tasks"),
            phase,
            start: Some(start),
            duration_seconds: Some(seconds),
            fetchable: phase != Phase::Upcoming,
            score: None,
        };
        if !entry.validate("atcoder", "contest") || !seen.insert(entry.identity.clone()) {
            return Err(bad());
        }
        entries.push(entry);
    }
    Ok(())
}
