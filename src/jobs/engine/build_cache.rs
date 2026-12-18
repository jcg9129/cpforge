//! Cache evidence and the final projection from planned to actual executions.
use super::*;
use crate::storage::build_cache as c;

pub(super) async fn work<T: Send + 'static>(
    executor: &mut dyn Executor,
    owner: crate::storage::job::JobOwner,
    task: impl FnOnce() -> T + Send + 'static,
) -> Result<T, StartFailure> {
    let result = Arc::new(std::sync::Mutex::new(None));
    let destination = result.clone();
    executor
        .cache_work(Box::new(move || {
            let _owner = owner;
            *destination
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()) = Some(task());
        }))
        .await?;
    let value = result
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .take();
    value.ok_or(StartFailure {
        reason: NotStartedReason::Worker,
        api: None,
        os_error: None,
        invalid_limit: None,
    })
}

pub(super) async fn evict(
    executor: &mut dyn Executor,
    ready: &crate::jobs::ReadyExecutionJob<'_>,
    details: &mut ReportDetails,
) {
    let workspace = ready.workspace.clone();
    let cap = ready.cache_policy.bytes;
    let result = work(executor, ready.owner.clone(), move || {
        c::Store::new(&workspace, cap).map(|store| {
            store.maintain(
                c::Maintenance::Evict,
                &crate::supervisor::CancelToken::new(),
            )
        })
    })
    .await;
    match result {
        Ok(Ok(report)) => {
            if report.errors != 0 || report.newer != 0 {
                warning(
                    details,
                    "io",
                    None,
                    format!(
                        "build cache retention: {} errors; {} newer entries kept",
                        report.errors, report.newer
                    ),
                );
            }
        }
        _ => warning(details, "io", None, "build cache retention unavailable"),
    }
}

pub(super) fn warning(
    details: &mut ReportDetails,
    reason: &'static str,
    key: Option<String>,
    message: impl Into<String>,
) {
    warnings::push(
        details,
        WireWarning {
            kind: WarningKind::BuildCache { reason, key },
            message: message.into(),
        },
    );
}
pub(super) fn error_reason(error: &c::StoreError) -> &'static str {
    match error {
        c::StoreError::CacheBusy => "cache_busy",
        c::StoreError::Invalid(c::Invalid::TooLarge) => "manifest_too_large",
        c::StoreError::Invalid(_) => "uncacheable",
        _ => "io",
    }
}
pub(super) fn describe(
    root: &std::path::Path,
    declaration: &c::Declaration,
    bound: u64,
    cancel: &crate::supervisor::CancelToken,
    details: &mut ReportDetails,
    key: Option<String>,
) -> Option<(c::Artifact, Vec<c::TreeEntry>)> {
    let executable = match declaration {
        c::Declaration::File { name } => vec![name.clone()],
        _ => Vec::new(),
    };
    match c::describe_artifact(root, declaration, &executable, bound, cancel) {
        Ok(value) => Some(value),
        Err(error) => {
            warning(
                details,
                match error {
                    c::StoreError::Invalid(c::Invalid::TooLarge) => "manifest_too_large",
                    c::StoreError::Invalid(_) => "uncacheable",
                    _ => "digest_unavailable",
                },
                key,
                format!("build artefact digest unavailable: {error}"),
            );
            None
        }
    }
}

/// Hit markers exist only in the planner's private index space, keeping all
/// frozen dependencies valid during execution. They never enter wire evidence,
/// supervisor admission, persistence, events or usage accounting.
pub(super) fn compact(
    hits: &std::collections::BTreeSet<u32>,
    executions: &mut Vec<ExecutionReport>,
    tests: &mut [TestReport],
    build: &mut Option<BuildReport>,
    details: &mut ReportDetails,
) {
    if hits.is_empty() {
        return;
    }
    let index = |value: u32| value - hits.range(..value).count() as u32;
    executions.retain(|execution| !hits.contains(&execution.plan.index));
    for execution in executions {
        execution.plan.index = index(execution.plan.index);
    }
    for test in tests {
        test.first_execution = index(test.first_execution);
        if let Some(passes) = &mut test.passes {
            passes.run1 = index(passes.run1);
            passes.run2 = index(passes.run2);
            passes.bridge = passes.bridge.map(index);
        }
        if let Some(validation) = &mut test.validation {
            validation.execution = index(validation.execution);
        }
        for judge in &mut test.judges {
            judge.execution = index(judge.execution);
        }
    }
    if let Some(build) = build {
        build.execution = build.execution.map(index);
    }
    for session in &mut details.sessions {
        session.solution = index(session.solution);
    }
    for role in &mut details.roles {
        if let Some(build) = &mut role.build {
            build.execution = build.execution.map(index);
        }
    }
    for hook in &mut details.hooks {
        hook.execution = hook.execution.map(index);
    }
}
