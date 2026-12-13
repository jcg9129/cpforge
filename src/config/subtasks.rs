//! Group schema, dependency DAG and whole-catalog assignments.
use super::judging::{clean, error, required};
use super::*;
use crate::names::{Identifier, collision_key};
use crate::report::{Aggregation, GroupPolicy, ScoreGroup};
use crate::tests_store::Catalog;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn definitions(
    v: &mut check::Validator<'_>,
    n: &EffectiveNode,
) -> Option<Vec<GroupConfig>> {
    let before = v.diagnostics.len();
    let nodes = n
        .get("groups")
        .and_then(EffectiveNode::array)
        .unwrap_or(&[]);
    let grouped = n.get("scoring").is_some_and(|s| {
        s.get("groups").is_some()
            || s.get("aggregation").and_then(EffectiveNode::string) == Some("groups")
    });
    if nodes.len() > 64 || (grouped && nodes.is_empty()) || (!grouped && !nodes.is_empty()) {
        error(
            v,
            n,
            "group scoring requires 1..=64 groups; groups require group scoring",
            None,
        );
    }
    let mut groups = Vec::new();
    let mut names = BTreeSet::new();
    for node in nodes {
        for key in ["name", "points"] {
            required(v, node, key);
        }
        if !clean(node) {
            continue;
        }
        let Some(name) = node.get("name").and_then(EffectiveNode::string) else {
            continue;
        };
        let Some(points) = node.get("points").and_then(|p| match p.typed {
            Some(TypedValue::Count(n)) => Some(n),
            _ => None,
        }) else {
            continue;
        };
        if !names.insert(collision_key(name)) {
            error(v, node, "duplicate group name by collision key", None);
        }
        let strings = |key| {
            node.get(key)
                .and_then(EffectiveNode::array)
                .unwrap_or(&[])
                .iter()
                .filter_map(EffectiveNode::string)
                .map(str::to_owned)
                .collect()
        };
        groups.push(GroupConfig {
            name: name.into(),
            points,
            tests: strings("tests"),
            requires: strings("requires"),
            policy: if node.get("policy").and_then(EffectiveNode::string) == Some("mean") {
                GroupPolicy::Mean
            } else {
                GroupPolicy::Min
            },
        });
    }
    if let Some(named) = n.get("checkers").and_then(EffectiveNode::table) {
        if named.len() > 16 {
            error(v, n, "at most 16 named checkers", None);
        }
        let mut names = BTreeSet::new();
        for name in named.keys() {
            if !names.insert(collision_key(name)) {
                error(v, n, "duplicate named checker by collision key", None);
            }
        }
    }
    if let Err(message) = dependency_order(&groups) {
        error(v, n, message, None);
    }
    (before == v.diagnostics.len()).then_some(groups)
}

fn dependency_order(groups: &[GroupConfig]) -> Result<(), String> {
    let mut done = BTreeSet::new();
    for group in groups {
        let mut seen = BTreeSet::new();
        for name in &group.requires {
            if name == &group.name || !groups.iter().any(|g| &g.name == name) || !seen.insert(name)
            {
                return Err(format!(
                    "group {:?}: unknown, self or duplicate requirement {name:?}",
                    group.name
                ));
            }
        }
    }
    for _ in 0..groups.len() {
        for group in groups {
            if group.requires.iter().all(|n| done.contains(n)) {
                done.insert(group.name.clone());
            }
        }
    }
    if done.len() != groups.len() {
        return Err("group requirements contain a cycle".into());
    }
    Ok(())
}

/// Anchored byte glob with * as its sole metacharacter.
pub(crate) fn test_pattern(pattern: &str, id: &str) -> bool {
    let (pattern, id) = (pattern.as_bytes(), id.as_bytes());
    let (mut p, mut i, mut star, mut retry) = (0, 0, None, 0);
    while i < id.len() {
        if p < pattern.len() && pattern[p] == id[i] {
            p += 1;
            i += 1;
        } else if p < pattern.len() && pattern[p] == b'*' {
            star = Some(p);
            p += 1;
            retry = i;
        } else if let Some(s) = star {
            retry += 1;
            i = retry;
            p = s + 1;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == b'*' {
        p += 1;
    }
    p == pattern.len()
}

/// Storage keeps malformed overrides listable; their diagnostics belong to config.
pub fn parse_override(raw: &str) -> Result<CheckOverride, String> {
    let document: toml_edit::DocumentMut = format!("check = {raw}\n")
        .parse()
        .map_err(|e| format!("invalid check override: {e}"))?;
    let table = document
        .get("check")
        .and_then(toml_edit::Item::as_table_like)
        .ok_or("check override must be a table")?;
    if table.len() != 1 {
        return Err("check override requires exactly one of compare or checker".into());
    }
    if let Some(name) = table.get("checker") {
        let name = name
            .as_str()
            .ok_or("checker override must name a checker")?;
        Identifier::new(name).map_err(|e| e.to_string())?;
        return Ok(CheckOverride::Checker(name.into()));
    }
    let compare = table
        .get("compare")
        .ok_or("check override requires compare or checker")?;
    let source = LayerSource {
        kind: LayerKind::Workspace,
        file: "<test check>".into(),
    };
    let layer = parse(
        format!("compare = {compare}\n").as_bytes(),
        &source,
        &Environment::default(),
        Platform::host(),
    );
    if !layer.diagnostics.is_empty() {
        return Err(layer
            .diagnostics
            .iter()
            .map(|d| d.message.clone())
            .collect::<Vec<_>>()
            .join("; "));
    }
    let LayerState::Loaded(root) = layer.state else {
        return Err("invalid comparison override".into());
    };
    let Some(TypedValue::Compare(compare)) = root.get("compare").and_then(|n| n.typed.as_ref())
    else {
        return Err("invalid comparison override".into());
    };
    Ok(CheckOverride::Compare(compare.clone()))
}

impl CheckConfig {
    /// Validate an explicit assignment before publishing a newly allocated test.
    pub(crate) fn validate_new_group(&self, id: &str, name: &str) -> Result<(), String> {
        if !self.grouped() || !self.groups.iter().any(|g| g.name == name) {
            return Err(format!(
                "group {name:?} requires group scoring and a declared group"
            ));
        }
        if self
            .groups
            .iter()
            .flat_map(|g| &g.tests)
            .any(|p| test_pattern(p, id))
        {
            return Err(format!(
                "test {id} is assigned by both --group and a group pattern"
            ));
        }
        Ok(())
    }

    pub fn resolve_catalog(&mut self, catalog: &Catalog) -> Result<(), String> {
        let mut assignments: Vec<Option<usize>> = vec![None; catalog.entries.len()];
        self.overrides.clear();
        self.catalog_order = catalog.entries.iter().map(|e| e.id.to_string()).collect();
        for (i, entry) in catalog.entries.iter().enumerate() {
            if let Some(raw) = &entry.check_value {
                let parsed = parse_override(raw).map_err(|e| {
                    format!("{}: {e}", entry.check.as_ref().expect("check location"))
                })?;
                if self.kind.value == crate::report::CheckMode::Interactive {
                    return Err(format!(
                        "test {}: overrides require a batch problem",
                        entry.id
                    ));
                }
                if let CheckOverride::Checker(name) = &parsed {
                    if !self.checkers.contains_key(name) {
                        return Err(format!("test {}: unknown checker {name:?}", entry.id));
                    }
                }
                self.overrides.insert(entry.id.to_string(), parsed);
            }
            if let Some(name) = &entry.group {
                if !self.grouped() {
                    return Err(format!("test {}: group requires group scoring", entry.id));
                }
                assignments[i] = Some(
                    self.groups
                        .iter()
                        .position(|g| &g.name == name)
                        .ok_or_else(|| format!("test {}: unknown group {name:?}", entry.id))?,
                );
            }
        }
        if self.run_twice.as_ref().is_some_and(|r| r.checker_run1)
            && !catalog.entries.iter().filter(|e| e.enabled).any(|entry| {
                match self.overrides.get(entry.id.as_str()) {
                    Some(CheckOverride::Checker(_)) => true,
                    Some(CheckOverride::Compare(_)) => false,
                    None => self.checker.is_some(),
                }
            })
        {
            return Err(
                "checker_run1 requires a main or named checker used by an enabled test".into(),
            );
        }
        if !self.grouped() {
            return Ok(());
        }
        let enabled: BTreeMap<_, _> = catalog
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.enabled)
            .map(|(i, entry)| (entry.id.to_string(), i))
            .collect();
        for (g, group) in self.groups.iter().enumerate() {
            let mut matched = BTreeSet::new();
            let mut patterns = BTreeSet::new();
            for pattern in &group.tests {
                if !patterns.insert(pattern) {
                    continue;
                }
                let mut found = false;
                if let Some((prefix, _)) = pattern.split_once('*') {
                    // Literal prefixes restrict wildcard work to candidate ids;
                    // a list of literal ids uses direct indexed lookups below.
                    for (id, &i) in enabled
                        .range(prefix.to_owned()..)
                        .take_while(|(id, _)| id.starts_with(prefix))
                    {
                        if test_pattern(pattern, id) {
                            found = true;
                            matched.insert(i);
                        }
                    }
                } else if let Some(&i) = enabled.get(pattern) {
                    found = true;
                    matched.insert(i);
                }
                if !found {
                    return Err(format!(
                        "group {:?}: pattern {pattern:?} matches no enabled test",
                        group.name
                    ));
                }
            }
            for i in matched {
                if assignments[i].replace(g).is_some() {
                    return Err(format!(
                        "test {} is assigned to multiple groups or by both forms",
                        catalog.entries[i].id
                    ));
                }
            }
        }
        self.assignments = catalog
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.enabled)
            .filter_map(|(i, e)| {
                assignments[i].map(|g| (e.id.to_string(), self.groups[g].name.clone()))
            })
            .collect();
        self.resolved_groups.clear();
        for (g, group) in self.groups.iter().enumerate() {
            let tests: Vec<_> = catalog
                .entries
                .iter()
                .enumerate()
                .filter(|(i, e)| e.enabled && assignments[*i] == Some(g))
                .map(|(_, e)| e.id.to_string())
                .collect();
            if tests.is_empty() {
                return Err(format!(
                    "group {:?} resolves to no enabled tests",
                    group.name
                ));
            }
            self.resolved_groups.push(ScoreGroup {
                name: group.name.clone(),
                points: group.points,
                policy: group.policy,
                requires: group.requires.clone(),
                tests,
            });
        }
        if let Some((_, entry)) = catalog
            .entries
            .iter()
            .enumerate()
            .find(|(i, e)| e.enabled && assignments[*i].is_none())
        {
            return Err(format!("enabled test {} has no group", entry.id));
        }
        Ok(())
    }
    /// Stress applies only the problem's own judge and per-iteration scale.
    pub fn for_stress(&self) -> Self {
        let mut check = self.clone();
        check.checkers.clear();
        check.groups.clear();
        check.resolved_groups.clear();
        check.overrides.clear();
        check.selected = None;
        check.assignments.clear();
        check.catalog_order.clear();
        match &mut check.scoring.value {
            ScoringConfig::Groups => check.scoring.value = ScoringConfig::PassFail,
            ScoringConfig::Points(p) if p.aggregation.value == Aggregation::Groups => {
                p.aggregation.value = Aggregation::Sum
            }
            _ => {}
        }
        check
    }
}
