//! One disposable creation host per handoff helper operation (execution §2).
use super::{
    CancelToken, CreationError, Creator, NotStarted, OutputSpec, ProgramSpec, RootOutcome,
    RunControls, SpawnOptions, StdinSpec, admit, create_root, wait_root,
};

#[derive(Clone, Copy, Debug)]
pub(crate) enum HelperKind {
    Clipboard,
    #[cfg(feature = "ui")]
    Browser,
}
impl HelperKind {
    fn deadline(self) -> std::time::Duration {
        std::time::Duration::from_secs(match self {
            Self::Clipboard => 2,
            #[cfg(feature = "ui")]
            Self::Browser => 10,
        })
    }
    fn accepts(self, stdin: &StdinSpec) -> bool {
        match self {
            Self::Clipboard => matches!(stdin, StdinSpec::File(_)),
            #[cfg(feature = "ui")]
            Self::Browser => matches!(stdin, StdinSpec::Null),
        }
    }
}

pub(crate) async fn handoff_helper(
    kind: HelperKind,
    spec: ProgramSpec,
    cancel: &CancelToken,
) -> Result<Box<RootOutcome>, CreationError> {
    if cancel.is_cancelled() {
        return Err(NotStarted::CancelledBeforeStart.into());
    }
    // Enforce the helper's worker-free I/O recipe at this boundary.
    if !kind.accepts(&spec.stdin)
        || !matches!(spec.stdout, OutputSpec::Null)
        || !matches!(spec.stderr, OutputSpec::Null)
        || !spec.limits.is_empty()
        || !spec.measure.is_empty()
    {
        return Err(NotStarted::Unsupported.into());
    }
    #[cfg(feature = "storage-test-hooks")]
    let _held = if std::env::var_os("CPF_STORAGE_HELPER_NO_CREDITS").is_some() {
        super::global_bounds().map(|bounds| {
            std::iter::from_fn(|| bounds.thread_credits.try_reserve(1)).collect::<Vec<_>>()
        })
    } else {
        None
    };
    let creator = Creator::start()?;
    let admission = admit()?;
    let options = SpawnOptions {
        #[cfg(target_os = "linux")]
        cgroup_exempt: true,
        ..SpawnOptions::default()
    };
    let mut root = create_root(&creator, spec, admission, &options, cancel).await?;
    root.inner.handoff_helper = true;
    crate::storage::crash::clipboard_trace(format_args!("helper.created {}", root.pid()));
    let outcome = Box::new(
        wait_root(
            root,
            RunControls {
                wall_deadline: kind.deadline(),
                cancel: cancel.clone(),
                events: None,
            },
        )
        .await,
    );
    crate::storage::crash::clipboard_trace(format_args!(
        "helper.cleanup {:?}",
        outcome.termination.cleanup
    ));
    // Creator::drop closes the queue and transfers its thread and credit to
    // the cleanup poller; it never joins a stalled creation thread here.
    drop(creator);
    Ok(outcome)
}
