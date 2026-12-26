//! Problem and selection fetching.
use crate::{
    http::{self, cache::CachedDispatcher},
    sites::{self, Availability, ProblemRef, Provenance, atcoder::Language},
    storage::{WorkspaceLock, fetch::engine::Attempt},
    supervisor::CancelToken,
};

pub use crate::storage::fetch::engine::Outcome;

/// The decision after an eligible failed first fetch. The attempt stays failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceholderState {
    Created,
    Existing,
    Declined,
    NotRequested,
    Failed,
}
impl PlaceholderState {
    pub fn token(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Existing => "existing",
            Self::Declined => "declined",
            Self::NotRequested => "not_requested",
            Self::Failed => "failed",
        }
    }
}

/// Pair policy for an existing problem. The default preserves removed entries.
#[derive(Clone, Debug, Default)]
pub struct Options {
    pub disable_removed: bool,
    /// User configuration override used when creating a problem and its template.
    pub config_path: Option<std::path::PathBuf>,
}

/// A completed attempt. Site failures retain their class and retry deadline;
/// storage decisions, transaction id and warnings live in `storage`.
#[derive(Debug)]
pub struct ProblemOutcome {
    pub identity: String,
    pub io: Option<crate::report::FileIo>,
    pub storage: Outcome,
    pub failure: Option<http::Failure>,
    pub eligible: bool,
    pub placeholder: Option<PlaceholderState>,
    pub provenance: Option<Provenance>,
    pub availability: Availability,
    pub cache_warnings: Vec<http::cache::Warning>,
    pub http_warnings: Vec<http::Warning>,
}

/// Fetch one resolved problem, creating its directory when absent. The lock
/// and cache must belong to the same workspace. `attempted_at` is the caller's
/// invocation time, in UTC with second precision (YYYY-MM-DDTHH:MM:SSZ).
///
/// Prepare and commit acquire the workspace lock separately; the adapter and
/// dispatcher run between them, without that lock. An adapter failure records
/// status only. Once commit begins it completes even if cancellation arrives.
/// HTTP warnings are drained into the result, so a caller can aggregate them.
pub async fn problem(
    lock: &WorkspaceLock,
    http: &mut CachedDispatcher,
    reference: &ProblemRef,
    language: Language,
    attempted_at: &str,
    cancel: &CancelToken,
) -> ProblemOutcome {
    problem_with_options(
        lock,
        http,
        reference,
        language,
        attempted_at,
        cancel,
        Options::default(),
    )
    .await
}

/// Fetch with the pair policy supplied by the caller.
pub async fn problem_with_options(
    lock: &WorkspaceLock,
    http: &mut CachedDispatcher,
    reference: &ProblemRef,
    language: Language,
    attempted_at: &str,
    cancel: &CancelToken,
    options: Options,
) -> ProblemOutcome {
    let mut result = ProblemOutcome {
        identity: reference.identity.to_string(),
        io: None,
        storage: Outcome::new("refused"),
        failure: None,
        eligible: false,
        placeholder: None,
        provenance: None,
        availability: Availability::default(),
        cache_warnings: Vec::new(),
        http_warnings: Vec::new(),
    };
    if cancel.is_cancelled() {
        result.storage.outcome = "cancelled".into();
        return result;
    }
    let attempt = match Attempt::prepare_report(lock, &result.identity, attempted_at) {
        Ok(attempt) => attempt
            .with_disable_removed(options.disable_removed)
            .with_config_path(options.config_path),
        Err(refusal) => {
            result.storage = refusal;
            return result;
        }
    };
    let creates = attempt.creates();
    crate::storage::crash::stderr_barrier("fetch.before_network");
    match sites::fetch_problem(http, reference, language, cancel).await {
        Ok(fetched) => {
            let attempt = attempt.with_provenance(&fetched.provenance);
            result.provenance = Some(fetched.provenance);
            result.availability = fetched.availability;
            let io = fetched.parsed.io.clone();
            result.storage = attempt.finish(lock, Ok(fetched.parsed), attempted_at);
            if matches!(result.storage.outcome.as_str(), "committed" | "unchanged") {
                result.io = io;
            }
            for warning in fetched.warnings {
                if !result.storage.warnings.contains(&warning) {
                    result.storage.warnings.push(warning);
                }
            }
        }
        Err(mut failure) => {
            failure.http_status = failure
                .http_status
                .or_else(|| http.last_provenance.as_ref().and_then(|p| p.status));
            result.provenance = http.last_provenance.clone();
            result.storage = attempt.finish(lock, Err(failure.to_string()), attempted_at);
            if failure.class == "cancelled" {
                result.storage.outcome = "cancelled".into();
            } else {
                result.eligible =
                    !http.is_saved_page() && creates && result.storage.outcome == "failed";
                result.failure = Some(failure);
            }
        }
    }
    result.cache_warnings = http.take_warnings();
    result.http_warnings = http.dispatcher.permits.take_warnings();
    result
}

mod membership;
mod selection;
pub use selection::{
    Approval, Candidate, PlaceholderPolicy, SelectionError, SelectionOptions, SelectionOutcome,
    selection,
};
