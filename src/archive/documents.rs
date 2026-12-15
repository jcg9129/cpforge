//! Canonical stdout documents. Payload objects are assembled by archive policy;
//! these functions own the complete document member order.
use crate::report::wire::Result;
use crate::report::wire::value::{Value, document};

pub(super) fn plan(
    platform: &str,
    plan: Value,
    target: Value,
    problems: Value,
    warnings: Value,
) -> Result<Value> {
    document(
        "archive_plan",
        platform,
        vec![
            ("plan", plan),
            ("target", target),
            ("problems", problems),
            ("warnings", warnings),
        ],
    )
}

pub(super) fn archive(
    platform: &str,
    plan: Value,
    problems: Value,
    contest: Value,
    resumed: Value,
) -> Result<Value> {
    document(
        "archive",
        platform,
        vec![
            ("plan", plan),
            ("problems", problems),
            ("contest", contest),
            ("resumed", resumed),
        ],
    )
}

pub(super) fn restore(
    platform: &str,
    snapshot: Value,
    restored: Value,
    contest: Value,
    omissions: Value,
    externals: Value,
    findings: Value,
) -> Result<Value> {
    document(
        "restore",
        platform,
        vec![
            ("snapshot", snapshot),
            ("restored", restored),
            ("contest", contest),
            ("omissions", omissions),
            ("externals", externals),
            ("findings", findings),
        ],
    )
}

#[cfg(test)]
#[path = "documents_tests.rs"]
mod tests;
