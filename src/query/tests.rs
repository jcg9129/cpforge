use super::*;
use jiff::tz::TimeZone;
// The shared date cases are loaded once, by the organisation date tests.
use crate::organisation_dates::tests::cases as local_days;

fn sample() -> Item {
    let mut item = Item::new("abc400_a Two Sum DP greedy");
    item.title("Two Sum");
    for (field, values) in [
        ("name", vec!["abc400_a", "atcoder:abc400_a"]),
        ("tag", vec!["DP", "greedy"]),
        ("status", vec!["new"]),
        ("site", vec!["atcoder"]),
        ("contest", vec!["atcoder-abc400", "atcoder:abc400"]),
        ("created", vec!["2026-03-08"]),
        ("updated", vec!["2026-03-09T03:59:59.999Z"]),
        ("solved", vec!["2026-11-01T06:00:00.000Z"]),
        ("archived", vec!["2026-12-25T10:00:00.000Z"]),
    ] {
        item.set(field, values.into_iter().map(str::to_owned));
    }
    item
}
fn matched(query: &str, item: &Item) -> bool {
    Query::problems(query)
        .unwrap()
        .score(item, &TimeZone::UTC)
        .is_some()
}

#[test]
fn lexer_quotes_escapes_and_uppercase_whole_token_or() {
    let tokens = lex(r#"title:"two \"sum\"\\" OR or ORange | -tag:dp,greedy"#).unwrap();
    assert_eq!(tokens[0].kind, Kind::Bare("title:".into()));
    assert_eq!(tokens[0].column, 1);
    assert_eq!(tokens[1].column, 7);
    assert_eq!(tokens[1].kind, Kind::Quoted("two \"sum\"\\".into()));
    assert_eq!(tokens[2].kind, Kind::Or);
    assert_eq!(tokens[3].kind, Kind::Bare("or".into()));
    assert_eq!(tokens[4].kind, Kind::Bare("ORange".into()));
    assert_eq!(tokens[5].kind, Kind::Or);
    let mut item = Item::new("say \"hello\" \\ world");
    item.title("Two Sum");
    assert!(matched(r#""say \"hello\" \\""#, &item));
    assert!(matched(r#"title:"two sum""#, &item));
    assert!(!matched("title:world", &item));
}

#[test]
fn all_errors_report_character_columns_without_partial_evaluation() {
    for (text, column, message) in [
        ("unknown:x", 1, "unknown field"),
        ("é unknown:x", 3, "unknown field"),
        ("tag:", 5, "empty value"),
        ("tag: dp", 5, "empty value"),
        ("tag:a,", 7, "empty value"),
        ("tag:a,,b", 7, "empty value"),
        ("\"\"", 1, "empty value"),
        ("title:\"\"", 7, "empty value"),
        ("(a", 1, "unbalanced parenthesis"),
        ("(", 1, "unbalanced parenthesis"),
        ("a)", 2, "unbalanced parenthesis"),
        ("OR a", 1, "stray or trailing OR"),
        ("| a", 1, "stray or trailing OR"),
        ("a OR", 3, "stray or trailing OR"),
        ("a |", 3, "stray or trailing OR"),
        ("a OR | b", 3, "stray or trailing OR"),
        ("(a OR )", 4, "stray or trailing OR"),
        ("-", 1, "- needs an operand"),
        ("a -", 3, "- needs an operand"),
        ("- OR a", 1, "- needs an operand"),
        ("\"abc", 1, "unterminated quote"),
        ("title:\"abc", 7, "unterminated quote"),
        ("\"a\\q\"", 4, "invalid quote escape"),
        ("created:2026-02-30", 9, "invalid date range"),
        ("updated:2026-03-09..2026-03-08", 9, "invalid date range"),
        ("solved:..", 8, "invalid date range"),
        ("status:5", 8, "unknown status"),
        ("status:new,INVALID", 12, "unknown status"),
    ] {
        let failure = Query::problems(text).unwrap_err();
        assert_eq!(failure.column, column, "{text}: {failure}");
        assert!(failure.message.contains(message), "{text}: {failure}");
        assert!(
            failure
                .to_string()
                .starts_with(&format!("query:{column}: "))
        );
    }
}

#[test]
fn precedence_comma_negation_parentheses_and_each_problem_field() {
    let item = sample();
    for query in [
        "",
        "  ",
        "two sum",
        "-xyz",
        "--sum",
        "tag:dp",
        "tag:missing,GREEDY",
        "-tag:graphs,math",
        "status:new",
        "site:atcoder",
        "contest:atcoder-abc400",
        "contest:atcoder:abc400",
        "name:abc400_a",
        "name:atcoder:abc400_a",
        "title:ts",
        "created:2026-03-08",
        "updated:..2026-03-09",
        "solved:2026-11-01..",
        "archived:2026-12-01..2026-12-31",
        "tag:missing OR site:atcoder -status:solved",
        "(tag:dp | tag:graphs) site:atcoder",
        "-tag:missing,graphs -status:solved",
    ] {
        assert!(matched(query, &item), "{query}");
    }
    for query in [
        "xyz",
        "-sum",
        "tag:graphs",
        "-tag:math,dp",
        "status:solved",
        "site:local",
        "contest:other",
        "name:abc400",
        "title:dp",
        "created:2026-03-09",
        "solved:2026-11-02..",
        "archived:..2026-12-24",
        "site:local OR tag:dp status:solved",
        "(site:atcoder OR tag:dp) status:solved",
        "-(tag:dp OR tag:graphs)",
    ] {
        assert!(!matched(query, &item), "{query}");
    }
    let mut custom = item.clone();
    custom.set("status", ["wa".into()]);
    assert!(matched("status:wa", &custom));
    assert!(!matched("status:new", &custom));
}

#[test]
fn local_dates_reuse_all_existing_dst_gap_fold_and_date_only_cases() {
    for &(rules, stored, expected) in local_days::POSIX_CASES {
        let zone = TimeZone::posix(rules).unwrap();
        let mut item = Item::new("problem");
        for field in ["solved", "created", "updated", "archived"] {
            item.set(field, [stored.to_owned()]);
            for range in [
                expected.to_owned(),
                format!("{expected}..{expected}"),
                format!("..{expected}"),
                format!("{expected}.."),
            ] {
                let query = Query::problems(&format!("{field}:{range}")).unwrap();
                assert!(query.has_dates);
                assert_eq!(
                    query.score(&item, &zone),
                    Some(0),
                    "{rules}: {stored}: {field}:{range}"
                );
            }
        }
    }
}

#[test]
fn ranking_adds_scores_and_keeps_equal_candidates_in_input_order() {
    let query = Query::problems("dp").unwrap();
    assert!(query.has_words);
    let items = [
        Item::new("deep"),
        Item::new("dp"),
        Item::new("dp"),
        Item::new("xyz"),
    ];
    let mut ranked = items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| query.score(item, &TimeZone::UTC).map(|score| (i, score)))
        .collect::<Vec<_>>();
    ranked.sort_by_key(|(_, score)| std::cmp::Reverse(*score));
    assert_eq!(
        ranked.iter().map(|(i, _)| *i).collect::<Vec<_>>(),
        [1, 2, 0]
    );
    let item = sample();
    let a = Query::problems("sum")
        .unwrap()
        .score(&item, &TimeZone::UTC)
        .unwrap();
    let b = Query::problems("two")
        .unwrap()
        .score(&item, &TimeZone::UTC)
        .unwrap();
    assert_eq!(
        Query::problems("sum two")
            .unwrap()
            .score(&item, &TimeZone::UTC),
        Some(a + b)
    );
    assert_eq!(
        Query::problems("sum OR two")
            .unwrap()
            .score(&item, &TimeZone::UTC),
        Some(a.max(b))
    );
    assert_eq!(
        Query::problems("sum -xyz")
            .unwrap()
            .score(&item, &TimeZone::UTC),
        Some(a)
    );
    assert!(!Query::problems("tag:dp").unwrap().has_words);
    assert!(Query::problems("title:sum").unwrap().has_words);
}

#[test]
fn item_adapter_includes_implicit_new_and_extensible_field_tables() {
    let problem = crate::organisation_read::Problem {
        selected: crate::selection::Problem {
            dir: std::path::PathBuf::new(),
            identity: crate::names::ProblemIdentity::parse("local:sum").unwrap(),
        },
        document: "schema=1\n[problem]\nid='local:sum'\ntitle='Two Sum'\ntags=['math']\n"
            .parse()
            .unwrap(),
    };
    let item = problem_item(&problem, &[]);
    assert!(matched(
        "status:new site:local name:sum title:ts tag:math",
        &item
    ));
    let fields = [
        Field {
            name: "phase",
            kind: FieldKind::Exact,
        },
        Field {
            name: "start",
            kind: FieldKind::Date,
        },
    ];
    let mut contest = Item::new("Educational Codeforces Round 170");
    contest.set("phase", ["upcoming".into()]);
    contest.set("start", ["2026-12-27".into()]);
    assert_eq!(
        Query::parse("phase:upcoming start:2026-12-27", &fields)
            .unwrap()
            .score(&contest, &TimeZone::UTC),
        Some(0)
    );
    assert_eq!(Query::parse("tag:dp", &fields).unwrap_err().column, 1);
}

#[test]
fn repository_tzif_rules_are_shared_with_date_flags() {
    for &(name, stored, day) in local_days::TZIF_CASES {
        let bytes = match name {
            "America/Sao_Paulo" => {
                include_bytes!("../../tests/fixtures/timezones/America/Sao_Paulo").as_slice()
            }
            "Europe/Berlin" => {
                include_bytes!("../../tests/fixtures/timezones/Europe/Berlin").as_slice()
            }
            _ => unreachable!(),
        };
        let zone = TimeZone::tzif(name, bytes).unwrap();
        let mut item = Item::new("problem");
        item.set("solved", [stored.into()]);
        assert_eq!(
            Query::problems(&format!("solved:{day}"))
                .unwrap()
                .score(&item, &zone),
            Some(0)
        );
    }
}

#[test]
fn excessive_nesting_has_a_query_error_instead_of_exhausting_the_stack() {
    for text in [
        format!("{}sum", "-".repeat(130)),
        format!("{}sum{}", "(".repeat(130), ")".repeat(130)),
    ] {
        assert!(
            Query::problems(&text)
                .unwrap_err()
                .message
                .contains("nesting")
        );
    }
}
