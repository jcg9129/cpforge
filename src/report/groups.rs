//! Exact group arithmetic and dependency evaluation, independent of execution.
use super::{
    AggregateScore, Aggregation, GroupPolicy, GroupScore, GroupSelection, GroupState, Invariant,
    Score, ScoreGroup, Scoring, TestVerdict,
};

impl GroupPolicy {
    pub const fn wire_token(self) -> &'static str {
        match self {
            Self::Min => "min",
            Self::Mean => "mean",
        }
    }
}
impl GroupState {
    pub const fn wire_token(self) -> &'static str {
        match self {
            Self::Incomplete => "incomplete",
            Self::Blocked => "blocked",
            Self::Full => "full",
            Self::Partial => "partial",
            Self::Zero => "zero",
        }
    }
}
/// Selected tests appear in report order; group membership was resolved before selection.
pub fn aggregate_groups(
    scoring: Scoring,
    groups: &[ScoreGroup],
    tests: &[(&str, &TestVerdict, Option<Score>)],
) -> Result<AggregateScore, Invariant> {
    let bad = Invariant::JobEvidence;
    if groups.is_empty() || groups.len() > 64 || tests.len() > 10_000 {
        return Err(bad);
    }
    // The contract supplies one fraction per resolved catalog member. Multiple
    // interactive occurrences have no specified combining rule.
    let mut selected = std::collections::BTreeMap::new();
    for (index, (id, _, _)) in tests.iter().enumerate() {
        if selected.insert(*id, index).is_some() {
            return Err(bad);
        }
    }
    let scale = match scoring {
        Scoring::Points {
            scale,
            aggregation: Aggregation::Groups,
        } => {
            super::test_score(scoring, &TestVerdict::Passed, None)?;
            scale.nanounits() / Score::UNIT
        }
        Scoring::Groups => 1,
        _ => return Err(bad),
    };
    let fractions: Vec<_> = tests
        .iter()
        .map(|(_, verdict, score)| {
            if matches!(scoring, Scoring::Points { .. }) {
                score.map(Score::nanounits)
            } else {
                match verdict {
                    TestVerdict::Passed => Some(Score::UNIT),
                    TestVerdict::WrongAnswer
                    | TestVerdict::MissingOutput
                    | TestVerdict::OutputRejected
                    | TestVerdict::PresentationError
                    | TestVerdict::WallDeadline
                    | TestVerdict::CpuTimeLimit
                    | TestVerdict::SessionLimit
                    | TestVerdict::Idle
                    | TestVerdict::OutputBudget
                    | TestVerdict::MemoryLimit
                    | TestVerdict::Signal
                    | TestVerdict::NonzeroExit => Some(0),
                    _ => None,
                }
            }
        })
        .collect();
    let full_fraction = scale.checked_mul(Score::UNIT).ok_or(bad)?;
    if fractions
        .iter()
        .flatten()
        .any(|&r| r < 0 || r > full_fraction)
    {
        return Err(bad);
    }
    let mut rows: Vec<Option<GroupScore>> = vec![None; groups.len()];
    let mut counted = vec![false; groups.len()];
    let mut membership = vec![0_usize; tests.len()];
    let mut selected_members = Vec::with_capacity(groups.len());
    for (index, group) in groups.iter().enumerate() {
        if group.tests.is_empty() || group.points > 1_000_000_000 {
            return Err(bad);
        }
        let mut members: Vec<_> = group
            .tests
            .iter()
            .filter_map(|id| selected.get(id.as_str()).copied())
            .collect();
        counted[index] = members.len() == group.tests.len();
        // Report indices follow selection order, not catalog or group order.
        members.sort_unstable();
        members.dedup();
        for &i in &members {
            membership[i] += 1;
        }
        selected_members.push(members);
    }
    if membership.iter().any(|&n| n != 1) {
        return Err(bad);
    }
    for _ in 0..groups.len() {
        let mut progress = false;
        for (index, group) in groups.iter().enumerate() {
            if rows[index].is_some() {
                continue;
            }
            let required = group
                .requires
                .iter()
                .map(|name| groups.iter().position(|g| &g.name == name).ok_or(bad))
                .collect::<Result<Vec<_>, _>>()?;
            if required.iter().any(|&i| rows[i].is_none()) {
                continue;
            }
            let members = &selected_members[index];
            let incomplete = !counted[index]
                || members.iter().any(|&i| fractions[i].is_none())
                || required
                    .iter()
                    .any(|&i| rows[i].as_ref().unwrap().state == GroupState::Incomplete);
            let blocked = required
                .iter()
                .any(|&i| rows[i].as_ref().unwrap().state != GroupState::Full);
            let all_full = members.iter().all(|&i| fractions[i] == Some(full_fraction));
            let aggregate = match group.policy {
                GroupPolicy::Min => members
                    .iter()
                    .filter_map(|&i| fractions[i])
                    .min()
                    .unwrap_or(0),
                GroupPolicy::Mean => members
                    .iter()
                    .filter_map(|&i| fractions[i])
                    .try_fold(0_i128, |a, b| a.checked_add(b))
                    .ok_or(bad)?,
            };
            let state = if incomplete {
                GroupState::Incomplete
            } else if blocked {
                GroupState::Blocked
            } else if all_full {
                GroupState::Full
            } else if aggregate > 0 {
                GroupState::Partial
            } else {
                GroupState::Zero
            };
            let value = match state {
                GroupState::Incomplete => None,
                GroupState::Blocked | GroupState::Zero => Score::new(0),
                _ => {
                    let denominator = scale
                        .checked_mul(if group.policy == GroupPolicy::Mean {
                            members.len() as i128
                        } else {
                            1
                        })
                        .ok_or(bad)?;
                    Some(
                        Score::new(
                            i128::from(group.points).checked_mul(aggregate).ok_or(bad)?
                                / denominator,
                        )
                        .ok_or(bad)?,
                    )
                }
            };
            rows[index] = Some(GroupScore {
                name: group.name.clone(),
                points: group.points,
                policy: group.policy,
                requires: group.requires.clone(),
                tests: members.iter().map(|&i| i as u32).collect(),
                state,
                value,
            });
            progress = true;
        }
        if rows.iter().all(Option::is_some) {
            break;
        }
        if !progress {
            return Err(bad);
        }
    }
    let rows = rows.into_iter().collect::<Option<Vec<_>>>().ok_or(bad)?;
    let selection = Some(if counted.iter().all(|v| *v) {
        GroupSelection::Complete
    } else {
        GroupSelection::Partial
    });
    if tests.is_empty() {
        return Ok(AggregateScore::NoTests {
            selection,
            groups: Some(rows),
        });
    }
    if rows
        .iter()
        .zip(&counted)
        .any(|(g, counted)| *counted && g.state == GroupState::Incomplete)
    {
        return Ok(AggregateScore::Incomplete {
            aggregation: Aggregation::Groups,
            missing: fractions.iter().filter(|v| v.is_none()).count() as u32,
            full: Some(false),
            selection,
            groups: Some(rows),
        });
    }
    let mut value = 0_i128;
    let mut max = 0_i128;
    let mut full = selection == Some(GroupSelection::Complete);
    for (row, counted) in rows.iter().zip(counted) {
        if counted {
            value = value
                .checked_add(row.value.ok_or(bad)?.nanounits())
                .ok_or(bad)?;
            max = max
                .checked_add(i128::from(row.points).checked_mul(Score::UNIT).ok_or(bad)?)
                .ok_or(bad)?;
            full &= row.state == GroupState::Full;
        }
    }
    Ok(AggregateScore::Points {
        aggregation: Aggregation::Groups,
        value: Score::new(value).ok_or(bad)?,
        max: Score::new(max).ok_or(bad)?,
        full,
        selection,
        groups: Some(rows),
    })
}

impl AggregateScore {
    pub fn selection(&self) -> Option<GroupSelection> {
        match self {
            Self::Points { selection, .. }
            | Self::Incomplete { selection, .. }
            | Self::NoTests { selection, .. } => *selection,
        }
    }

    pub fn groups(&self) -> Option<&[GroupScore]> {
        match self {
            Self::Points { groups, .. }
            | Self::Incomplete { groups, .. }
            | Self::NoTests { groups, .. } => groups.as_deref(),
        }
    }
}

/// One bounded UTF-8 line; names are never split, omitted requirements are counted.
pub fn group_line(group: &GroupScore, rows: &[GroupScore]) -> String {
    let mut line = format!("group {}: {}", group.name, group.state.wire_token());
    if let Some(value) = group.value {
        line.push_str(&format!(" {value}/{}", group.points));
    }
    if group.state == GroupState::Blocked {
        let blocked: Vec<_> = rows
            .iter()
            .filter(|r| group.requires.contains(&r.name) && r.state != GroupState::Full)
            .map(|r| r.name.as_str())
            .collect();
        line.push_str("; blocked by ");
        for keep in (0..=blocked.len()).rev() {
            let names = blocked[..keep].join(", ");
            let suffix = if keep == blocked.len() {
                String::new()
            } else {
                format!(
                    "{}… (+{} more)",
                    if keep == 0 { "" } else { ", " },
                    blocked.len() - keep
                )
            };
            if line.len() + names.len() + suffix.len() < 512 {
                line.push_str(&names);
                line.push_str(&suffix);
                break;
            }
        }
    }
    line
}
