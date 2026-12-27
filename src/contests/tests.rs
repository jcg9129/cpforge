use super::*;
use crate::cli::{Cli, Command};
use clap::Parser;

fn args(flags: &[&str]) -> ContestArgs {
    let cli = Cli::try_parse_from(
        ["cpf", "contests", "atcoder"]
            .into_iter()
            .chain(flags.iter().copied()),
    )
    .unwrap();
    let Some(Command::Contests(args)) = cli.command else {
        panic!("expected contests")
    };
    args
}
fn entry(id: &str, phase: Phase, start: Option<&str>) -> ContestEntry {
    ContestEntry {
        identity: format!("atcoder:{id}"),
        title: format!("Synthetic Contest {id}"),
        url: format!("https://atcoder.jp/contests/{id}/tasks"),
        phase,
        start: start.map(str::to_owned),
        duration_seconds: Some(9000),
        fetchable: phase != Phase::Upcoming,
        score: None,
    }
}
fn entries() -> Vec<ContestEntry> {
    vec![
        entry("old", Phase::Ended, Some("2026-12-20T12:00:00Z")),
        entry("later", Phase::Upcoming, Some("2026-12-30T12:00:00Z")),
        entry("new", Phase::Ended, Some("2026-12-26T12:00:00Z")),
        entry("now", Phase::Running, Some("2026-12-27T12:00:00Z")),
        entry("next", Phase::Upcoming, Some("2026-12-28T12:00:00Z")),
        entry("unknown", Phase::Upcoming, None),
    ]
}
#[test]
fn table_order_combined_phase_filters_and_null_start() {
    let zone = jiff::tz::TimeZone::UTC;
    let rows = select(entries(), &args(&[]), "contest", None, &zone);
    assert_eq!(
        rows.iter()
            .map(|row| row.identity.as_str())
            .collect::<Vec<_>>(),
        [
            "atcoder:now",
            "atcoder:next",
            "atcoder:later",
            "atcoder:unknown",
            "atcoder:new",
            "atcoder:old"
        ]
    );
    let output = table(&rows, &zone);
    assert!(output.contains("2026-12-27 12:00"));
    assert!(output.contains("2:30"));
    assert_eq!(
        select(
            entries(),
            &args(&["--running", "--past"]),
            "contest",
            None,
            &zone
        )
        .len(),
        3
    );
    assert_eq!(
        select(entries(), &args(&["--upcoming"]), "contest", None, &zone).len(),
        3
    );
    let zone = jiff::tz::TimeZone::fixed(jiff::tz::Offset::from_seconds(9 * 3600).unwrap());
    assert!(table(&rows, &zone).contains("2026-12-27 21:00"));
}
#[test]
fn query_words_fields_scores_and_local_dates_share_the_query_engine() {
    let args = args(&[
        "-q",
        "next phase:upcoming kind:contest title:synthetic start:2026-12-28",
    ]);
    let query = Query::parse(args.query.as_ref().unwrap(), crate::query::CONTEST_FIELDS).unwrap();
    let rows = select(
        entries(),
        &args,
        "contest",
        Some(&query),
        &jiff::tz::TimeZone::UTC,
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].identity, "atcoder:next");
    assert!(rows[0].score.is_some());
    let query = Query::parse(
        "phase:running,ended -title:old",
        crate::query::CONTEST_FIELDS,
    )
    .unwrap();
    let rows = select(
        entries(),
        &args,
        "contest",
        Some(&query),
        &jiff::tz::TimeZone::UTC,
    );
    assert_eq!(rows.len(), 2);
    let query = Query::parse("start:2026-12-28..2026-12-28", crate::query::CONTEST_FIELDS).unwrap();
    let zone = jiff::tz::TimeZone::fixed(jiff::tz::Offset::from_seconds(-10 * 3600).unwrap());
    let rows = select(
        vec![entry(
            "boundary",
            Phase::Ended,
            Some("2026-12-29T01:00:00Z"),
        )],
        &args,
        "contest",
        Some(&query),
        &zone,
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].score, None);
    for (text, column) in [
        ("tag:dp", 1),
        ("phase:before", 7),
        ("kind:training", 6),
        ("start:yesterday", 7),
    ] {
        assert_eq!(
            Query::parse(text, crate::query::CONTEST_FIELDS)
                .unwrap_err()
                .column,
            column
        );
    }
}
