//! Two-pass declaration validation; no execution or filesystem access.
use super::check::Validator;
use super::judging::{error, role};
use super::{EffectiveNode, MergedConfig, RunTwiceSettings};

pub(crate) fn is_twice(merged: &MergedConfig) -> bool {
    merged
        .problem_kind
        .as_deref()
        .and_then(EffectiveNode::string)
        == Some("run_twice")
}

pub(super) fn validate(
    v: &mut Validator<'_>,
    check: &EffectiveNode,
) -> Option<Box<RunTwiceSettings>> {
    let declaration = check.get("run_twice");
    if !is_twice(v.merged) {
        if let Some(node) = declaration {
            error(
                v,
                node,
                "check.run_twice requires problem kind run_twice",
                None,
            );
        }
        return None;
    }
    if let Some(node) = check
        .get("kind")
        .filter(|n| n.string() == Some("interactive"))
    {
        error(
            v,
            node,
            "run-twice requires compare or checker judging",
            None,
        );
    }
    if let Some(node) = v.merged.at(&["config", "io"]) {
        error(
            v,
            node,
            "file I/O is not allowed for run-twice problems",
            None,
        );
    }
    for judge in check
        .get("checker")
        .into_iter()
        .chain(
            check
                .get("checkers")
                .and_then(EffectiveNode::table)
                .into_iter()
                .flat_map(|roles| roles.values()),
        )
        .chain(declaration.and_then(|n| n.get("bridge")))
    {
        for asset in judge
            .get("assets")
            .and_then(EffectiveNode::array)
            .into_iter()
            .flatten()
        {
            if asset.string().is_some_and(|path| {
                super::syntax::source_key(path.split('/').next().unwrap_or(""), v.merged.platform)
                    == "run1"
            }) {
                error(v, asset, "reserved asset first component", None);
            }
        }
    }
    let declared_bridge = declaration.and_then(|n| n.get("bridge"));
    let bridge = declared_bridge.and_then(|node| {
        if let Some(profile) = node
            .get("profile")
            .filter(|p| p.string() != Some("testlib"))
        {
            error(v, profile, "bridge profile must be testlib", None);
        }
        role(v, node, false).map(Box::new)
    });
    if declared_bridge.is_some() && bridge.is_none() {
        return None;
    }
    Some(Box::new(RunTwiceSettings {
        bridge,
        checker_run1: declaration
            .and_then(|n| n.get("checker_run1"))
            .and_then(EffectiveNode::boolean)
            .unwrap_or(false),
    }))
}
