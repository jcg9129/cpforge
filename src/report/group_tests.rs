use super::*;

fn group(
    name: &str,
    points: u64,
    policy: GroupPolicy,
    tests: &[&str],
    requires: &[&str],
) -> ScoreGroup {
    ScoreGroup {
        name: name.into(),
        points,
        policy,
        tests: tests.iter().map(|s| (*s).into()).collect(),
        requires: requires.iter().map(|s| (*s).into()).collect(),
    }
}
fn score(value: &str) -> Score {
    Score::parse(value).unwrap()
}
fn points(scale: &str) -> Scoring {
    Scoring::Points {
        scale: score(scale),
        aggregation: Aggregation::Groups,
    }
}
fn total(result: &AggregateScore) -> (Score, Score, bool) {
    match result {
        AggregateScore::Points {
            value, max, full, ..
        } => (*value, *max, *full),
        _ => panic!("expected numeric score: {result:?}"),
    }
}

#[test]
fn large_group_selection_keeps_report_order_and_counts_missing_once() {
    let ids: Vec<_> = (0..10_000).map(|i| format!("t{i}")).collect();
    let groups = [
        ScoreGroup {
            name: "dependent".into(),
            points: 20,
            policy: GroupPolicy::Mean,
            requires: vec!["base".into()],
            tests: ids.iter().skip(1).step_by(2).cloned().collect(),
        },
        ScoreGroup {
            name: "base".into(),
            points: 10,
            policy: GroupPolicy::Min,
            requires: Vec::new(),
            tests: ids.iter().step_by(2).cloned().collect(),
        },
    ];
    let mut tests: Vec<_> = ids
        .iter()
        .rev()
        .map(|id| (id.as_str(), &TestVerdict::Passed, None))
        .collect();
    let result = aggregate_groups(Scoring::Groups, &groups, &tests).unwrap();
    assert_eq!(total(&result), (score("30"), score("30"), true));
    let rows = result.groups().unwrap();
    assert_eq!(rows[0].name, "dependent");
    assert!(rows[0].tests.iter().copied().eq((0..10_000).step_by(2)));
    assert!(rows[1].tests.iter().copied().eq((1..10_000).step_by(2)));

    // One missing base fraction propagates to the dependent group, but counts
    // once in the total. Neither report order nor dependency order changes it.
    tests[1].1 = &TestVerdict::Unchecked;
    let result = aggregate_groups(Scoring::Groups, &groups, &tests).unwrap();
    assert!(matches!(
        result,
        AggregateScore::Incomplete { missing: 1, .. }
    ));
    assert!(
        result
            .groups()
            .unwrap()
            .iter()
            .all(|g| g.state == GroupState::Incomplete)
    );
    assert_eq!(
        wire::read::read_aggregate_score(&serde_json::to_value(&result).unwrap()).unwrap(),
        result
    );
}

#[test]
fn group_formulas_use_one_division_and_full_uses_fractions() {
    for (policy, value, state) in [
        (GroupPolicy::Min, "0.333333333", GroupState::Partial),
        (GroupPolicy::Mean, "0.5", GroupState::Partial),
    ] {
        let result = aggregate_groups(
            points("3"),
            &[group("g", 1, policy, &["a", "b"], &[])],
            &[
                ("a", &TestVerdict::Scored, Some(score("1"))),
                ("b", &TestVerdict::Scored, Some(score("2"))),
            ],
        )
        .unwrap();
        assert_eq!(total(&result), (score(value), score("1"), false));
        assert_eq!(result.groups().unwrap()[0].state, state);
        let json = serde_json::to_value(&result).unwrap();
        assert_eq!(wire::read::read_aggregate_score(&json).unwrap(), result);
    }
    // A mean of 1/3 rounds only at the end; zero points retain positive policy state.
    for (credit, expected, state) in [
        (1, "0.333333333", GroupState::Partial),
        (0, "0", GroupState::Partial),
    ] {
        let result = aggregate_groups(
            Scoring::Groups,
            &[group("g", credit, GroupPolicy::Mean, &["a", "b", "c"], &[])],
            &[
                ("a", &TestVerdict::Passed, None),
                ("b", &TestVerdict::WrongAnswer, None),
                ("c", &TestVerdict::WrongAnswer, None),
            ],
        )
        .unwrap();
        assert_eq!(total(&result).0, score(expected));
        assert_eq!(result.groups().unwrap()[0].state, state);
    }
    for policy in [GroupPolicy::Min, GroupPolicy::Mean] {
        let result = aggregate_groups(
            points("1000000000"),
            &[group("g", 0, policy, &["a", "b"], &[])],
            &[
                ("a", &TestVerdict::Scored, Some(score("0.000000001"))),
                ("b", &TestVerdict::Passed, Some(score("1000000000"))),
            ],
        )
        .unwrap();
        assert_eq!(result.groups().unwrap()[0].state, GroupState::Partial);
        assert_eq!(total(&result), (score("0"), score("0"), false));
    }
}

#[test]
fn compare_min_mean_and_zero_point_requirements() {
    for (policy, state, value) in [
        (GroupPolicy::Min, GroupState::Zero, "0"),
        (GroupPolicy::Mean, GroupState::Partial, "20"),
    ] {
        let groups = [group("g", 40, policy, &["a", "b"], &[])];
        let result = aggregate_groups(
            Scoring::Groups,
            &groups,
            &[
                ("a", &TestVerdict::Passed, None),
                ("b", &TestVerdict::WrongAnswer, None),
            ],
        )
        .unwrap();
        assert_eq!(result.groups().unwrap()[0].state, state);
        assert_eq!(total(&result), (score(value), score("40"), false));
    }
    for policy in [GroupPolicy::Min, GroupPolicy::Mean] {
        let groups = [
            group("dependent", 20, GroupPolicy::Min, &["c"], &["gate"]),
            group("gate", 0, policy, &["a", "b"], &[]),
        ];
        for (verdict, expected) in [
            (TestVerdict::Passed, GroupState::Full),
            (TestVerdict::WrongAnswer, GroupState::Blocked),
        ] {
            let result = aggregate_groups(
                Scoring::Groups,
                &groups,
                &[
                    ("a", &TestVerdict::Passed, None),
                    ("b", &verdict, None),
                    ("c", &TestVerdict::Passed, None),
                ],
            )
            .unwrap();
            assert_eq!(result.groups().unwrap()[0].state, expected);
            assert_eq!(total(&result).2, expected == GroupState::Full);
        }
    }
}

#[test]
fn incomplete_precedes_blocked_and_partial_selection_excludes_cut_groups() {
    let groups = [
        group("a", 10, GroupPolicy::Min, &["a1", "a2"], &[]),
        group("b", 20, GroupPolicy::Min, &["b"], &[]),
        group("c", 30, GroupPolicy::Min, &["c"], &["b", "a"]),
    ];
    let result = aggregate_groups(
        Scoring::Groups,
        &groups,
        &[
            ("a1", &TestVerdict::Passed, None),
            ("b", &TestVerdict::WrongAnswer, None),
            ("c", &TestVerdict::Passed, None),
        ],
    )
    .unwrap();
    assert!(matches!(
        result,
        AggregateScore::Incomplete {
            missing: 0,
            full: Some(false),
            selection: Some(GroupSelection::Partial),
            ..
        }
    ));
    assert_eq!(result.groups().unwrap()[2].state, GroupState::Incomplete);
    assert_eq!(result.groups().unwrap()[0].tests, [0]);
    let result = aggregate_groups(
        Scoring::Groups,
        &groups,
        &[("a1", &TestVerdict::Passed, None)],
    )
    .unwrap();
    assert_eq!(total(&result), (score("0"), score("0"), false));
    assert_eq!(result.groups().unwrap().len(), 3);
    let result = aggregate_groups(Scoring::Groups, &groups, &[]).unwrap();
    assert!(matches!(
        result,
        AggregateScore::NoTests {
            selection: Some(GroupSelection::Partial),
            ..
        }
    ));
    for group in result.groups().unwrap() {
        assert_eq!(group.state, GroupState::Incomplete);
        assert!(group.value.is_none());
    }
    let result = aggregate_groups(
        Scoring::Groups,
        &groups,
        &[
            ("a1", &TestVerdict::Unchecked, None),
            ("a2", &TestVerdict::Passed, None),
            ("b", &TestVerdict::WrongAnswer, None),
            ("c", &TestVerdict::Passed, None),
        ],
    )
    .unwrap();
    assert!(matches!(
        result,
        AggregateScore::Incomplete { missing: 1, .. }
    ));
}

#[test]
fn maximum_total_and_blocked_line_have_exact_bounds() {
    let ids: Vec<_> = (1..=64)
        .map(|n| format!("g{n:02}{}", "x".repeat(61)))
        .collect();
    let mut groups: Vec<_> = ids
        .iter()
        .map(|id| group(id, 1_000_000_000, GroupPolicy::Mean, &[id], &[]))
        .collect();
    let tests: Vec<_> = ids
        .iter()
        .map(|id| (id.as_str(), &TestVerdict::Passed, Some(score("1000000000"))))
        .collect();
    let result = aggregate_groups(points("1000000000"), &groups, &tests).unwrap();
    assert_eq!(
        total(&result),
        (score("64000000000"), score("64000000000"), true)
    );
    for group in &mut groups {
        group.policy = GroupPolicy::Min;
    }
    let near_maximum: Vec<_> = ids
        .iter()
        .map(|id| {
            (
                id.as_str(),
                &TestVerdict::Scored,
                Some(score("999999999.999999999")),
            )
        })
        .collect();
    let partial = aggregate_groups(points("1000000000"), &groups, &near_maximum).unwrap();
    assert_eq!(
        total(&partial),
        (score("63999999999.999999936"), score("64000000000"), false)
    );
    assert!(
        partial
            .groups()
            .unwrap()
            .iter()
            .all(|group| group.state == GroupState::Partial)
    );
    assert_eq!(
        wire::read::read_aggregate_score(&serde_json::to_value(&partial).unwrap()).unwrap(),
        partial
    );
    let full = aggregate_groups(points("1000000000"), &groups, &tests).unwrap();
    assert_eq!(
        total(&full),
        (score("64000000000"), score("64000000000"), true)
    );
    groups[63].requires = ids[..63].to_vec();
    let tests: Vec<_> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| {
            (
                id.as_str(),
                if i == 63 {
                    &TestVerdict::Passed
                } else {
                    &TestVerdict::WrongAnswer
                },
                None,
            )
        })
        .collect();
    let result = aggregate_groups(Scoring::Groups, &groups, &tests).unwrap();
    let rows = result.groups().unwrap();
    let line = group_line(&rows[63], rows);
    assert!(line.len() < 512);
    assert!(line.contains(&ids[63]));
    let shown = ids[..63]
        .iter()
        .filter(|id| line.contains(id.as_str()))
        .count();
    assert!(line.ends_with(&format!("… (+{} more)", 63 - shown)));
    assert!(!line.contains(&ids[shown]));
    let next = line.replace(
        &format!("… (+{} more)", 63 - shown),
        &format!("{}, … (+{} more)", ids[shown], 62 - shown),
    );
    assert!(next.len() >= 512);
    assert_eq!(rows[63].requires.len(), 63);
}

#[test]
fn independent_rational_vectors_match_engine_and_strict_reader() {
    #[derive(serde::Deserialize)]
    struct Selected {
        id: String,
        verdict: String,
        score: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct Vector {
        name: String,
        scale: Option<u64>,
        groups: Vec<ScoreGroup>,
        selected: Vec<Selected>,
        expected: serde_json::Value,
    }
    let vectors: Vec<Vector> =
        serde_json::from_slice(include_bytes!("wire/fixtures/group_scores.json")).unwrap();
    for vector in vectors {
        let scoring = vector
            .scale
            .map_or(Scoring::Groups, |scale| Scoring::Points {
                scale: Score::new(i128::from(scale) * Score::UNIT).unwrap(),
                aggregation: Aggregation::Groups,
            });
        let verdicts: Vec<_> = vector
            .selected
            .iter()
            .map(|t| match t.verdict.as_str() {
                "passed" => TestVerdict::Passed,
                "scored" => TestVerdict::Scored,
                "wrong_answer" => TestVerdict::WrongAnswer,
                "unchecked" => TestVerdict::Unchecked,
                other => panic!("unexpected fixture verdict {other}"),
            })
            .collect();
        let selected: Vec<_> = vector
            .selected
            .iter()
            .zip(&verdicts)
            .map(|(t, verdict)| (t.id.as_str(), verdict, t.score.as_deref().map(score)))
            .collect();
        let result = aggregate_groups(scoring, &vector.groups, &selected).unwrap();
        assert_eq!(
            serde_json::to_value(&result).unwrap(),
            vector.expected,
            "{}",
            vector.name
        );
        assert_eq!(
            wire::read::read_aggregate_score(&vector.expected).unwrap(),
            result
        );
    }
}

#[test]
fn grouped_wire_rejects_inconsistent_states_totals_dependencies_and_metadata() {
    let groups = [
        group("a", 10, GroupPolicy::Min, &["a"], &[]),
        group("b", 20, GroupPolicy::Mean, &["b"], &["a"]),
    ];
    let result = aggregate_groups(
        Scoring::Groups,
        &groups,
        &[
            ("a", &TestVerdict::Passed, None),
            ("b", &TestVerdict::Passed, None),
        ],
    )
    .unwrap();
    let valid = serde_json::to_value(&result).unwrap();
    assert!(wire::read::read_aggregate_score(&valid).is_ok());
    for field in ["selection", "groups"] {
        let mut invalid = valid.clone();
        invalid.as_object_mut().unwrap().remove(field);
        assert!(wire::read::read_aggregate_score(&invalid).is_err());
    }
    for (path, value) in [
        (vec!["groups", "0", "value"], serde_json::json!("0")),
        (vec!["groups", "1", "state"], serde_json::json!("blocked")),
        (vec!["groups", "1", "tests"], serde_json::json!([0])),
        (vec!["groups", "0", "requires"], serde_json::json!(["b"])),
        (
            vec!["groups", "1", "requires"],
            serde_json::json!(["unknown"]),
        ),
        (vec!["value"], serde_json::json!("29")),
        (vec!["full"], serde_json::json!(false)),
    ] {
        let mut invalid = valid.clone();
        let mut target = &mut invalid;
        for component in path {
            target = if let Ok(index) = component.parse::<usize>() {
                &mut target[index]
            } else {
                &mut target[component]
            };
        }
        *target = value;
        assert!(wire::read::read_aggregate_score(&invalid).is_err());
    }
    let result = aggregate_groups(Scoring::Groups, &groups, &[]).unwrap();
    let mut invalid = serde_json::to_value(&result).unwrap();
    invalid["groups"][0]["value"] = serde_json::Value::Null;
    assert!(wire::read::read_aggregate_score(&invalid).is_err());
}
