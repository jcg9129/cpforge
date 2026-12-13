//! Problem-owned file-set declarations. No language participates in this target.
use super::{EffectiveNode, MergedConfig, Placeholder, check};
use crate::names::{PortableComponent, collision_key};

pub(crate) const DEFAULT_PATTERN: &str = "outputs/{test}.out";

pub(crate) fn is_files(merged: &MergedConfig) -> bool {
    merged
        .problem_kind
        .as_deref()
        .and_then(EffectiveNode::string)
        == Some("output_only")
}

pub(crate) fn reserved(path: &str) -> bool {
    let mut parts = path.split('/');
    parts
        .next()
        .is_some_and(|part| collision_key(part) == ".cpforge")
        && parts.next().is_some_and(|part| {
            [
                "runs",
                "cache",
                "staging",
                "facts",
                "downloads",
                "fetch",
                "archive",
                "quarantine",
                "submit",
                "state.toml",
                "lock",
                "job-seq",
            ]
            .contains(&collision_key(part).as_str())
        })
}

pub(crate) fn validate_pattern(pattern: &str) -> Result<(), &'static str> {
    if pattern.is_empty() || pattern.len() > 1024 || pattern.matches("{test}").count() != 1 {
        return Err("output_only.files requires exactly one {test} and 1..=1024 bytes");
    }
    let substituted = pattern.replace("{test}", "test");
    if substituted.contains(['{', '}', '\\', '\0'])
        || substituted
            .split('/')
            .any(|part| PortableComponent::new(part).is_err())
        || reserved(&substituted)
    {
        return Err(
            "output_only.files must be a portable relative path outside reserved tool trees",
        );
    }
    Ok(())
}

pub(crate) fn pattern(merged: &MergedConfig) -> &str {
    merged
        .at(&["output_only", "files"])
        .and_then(EffectiveNode::string)
        .unwrap_or(DEFAULT_PATTERN)
}

pub(super) fn validate(v: &mut check::Validator<'_>) {
    let merged = v.merged;
    if !is_files(merged) {
        if let Some(node) = merged.at(&["output_only"]) {
            v.error(
                node.origin.clone(),
                "output_only is allowed only on output-only problems",
                None,
            );
        }
        return;
    }
    for key in [
        "language",
        "sources",
        "support_files",
        "solution_files",
        "entry",
        "build",
        "run",
        "io",
    ] {
        if let Some(node) = merged.at(&["config", key]) {
            v.error(
                node.origin.clone(),
                format!("{key} is not allowed on an output-only problem"),
                None,
            );
        }
    }
    if let Some(node) = merged
        .at(&["check", "kind"])
        .filter(|n| n.string() == Some("interactive"))
    {
        v.error(
            node.origin.clone(),
            "output-only requires compare or checker judging",
            None,
        );
    }
    if let Some(stage) = super::stages::output_submit(merged) {
        v.stage(&stage);
        if let Some(node) = stage.node.get("test").filter(|n| n.boolean() == Some(true)) {
            v.error(
                node.origin.clone(),
                "packaged output-only artifact testing is unsupported",
                None,
            );
        }
        for value in &stage.deferred {
            if !matches!(
                value.placeholder,
                Placeholder::SubmitDir | Placeholder::ProblemId | Placeholder::Judge
            ) {
                v.error(
                    value.origin.clone(),
                    "output-only submit allows only {submit_dir}, {problem_id} and {judge}",
                    None,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_patterns_allow_one_identifier_and_no_other_braces() {
        for valid in [
            DEFAULT_PATTERN,
            "{test}",
            "answers/{test}/out",
            "tests/{test}.out",
            ".cpforge/custom/{test}.out",
        ] {
            assert!(validate_pattern(valid).is_ok(), "{valid}");
        }
        for invalid in [
            "",
            "../{test}",
            "/{test}",
            "x//{test}",
            "{test}/.",
            "{test}/{test}",
            "{test}/{other}",
            "{{test}}",
            "{test}\\out",
            ".cpforge/runs/{test}",
            "CON/{test}",
        ] {
            assert!(validate_pattern(invalid).is_err(), "{invalid}");
        }
        assert!(validate_pattern(&format!("{}/{{test}}", "x".repeat(1024))).is_err());
    }
}
