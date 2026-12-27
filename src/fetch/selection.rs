//! Enumeration is completed and bounded before the first problem transaction.
use super::{Options, PlaceholderState, ProblemOutcome, membership, problem_with_options};
use crate::{
    http::{self, cache::CachedDispatcher},
    sites::{self, Member, Provenance, Resolved, SelectionFailure, atcoder::Language},
    storage::WorkspaceLock,
    supervisor::CancelToken,
};

#[derive(Clone, Debug)]
pub struct Candidate {
    pub label: String,
    pub identity: String,
    pub reason: String,
    pub not_found: bool,
    pub selection: Option<String>,
    pub members: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Approval {
    Yes,
    No,
    Cancelled,
}
/// Asked once with every eligible member, in selection order.
pub type Prompt = Box<dyn FnMut(&[Candidate]) -> Approval>;

#[derive(Default)]
pub enum PlaceholderPolicy {
    #[default]
    Never,
    Always,
    Ask(Prompt),
}

impl std::fmt::Debug for PlaceholderPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Never => "Never",
            Self::Always => "Always",
            Self::Ask(_) => "Ask(..)",
        })
    }
}

#[derive(Debug, Default)]
pub struct SelectionOptions {
    /// Empty selects the entire enumeration; repeated labels select once.
    pub only: Vec<String>,
    /// Refuse a multi-member selection before starting any problem transaction.
    pub require_single: bool,
    pub problem: Options,
    pub placeholders: PlaceholderPolicy,
}

/// A refusal before any member transaction begins.
#[derive(Debug)]
pub enum SelectionError {
    Site(http::Failure),
    Selection(SelectionFailure),
    OnlyForBulk,
    SwitchNeedsOne,
    Cancelled,
}
impl SelectionError {
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Site(failure) if failure.class == "cancelled" => 130,
            Self::Site(_) => 12,
            Self::Selection(_) | Self::OnlyForBulk | Self::SwitchNeedsOne => 2,
            Self::Cancelled => 130,
        }
    }
}
impl std::fmt::Display for SelectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Site(error) => error.fmt(f),
            Self::Selection(error) => error.fmt(f),
            Self::OnlyForBulk => f.write_str("label selection requires a contest or section"),
            Self::SwitchNeedsOne => {
                f.write_str("--switch requires exactly one problem; use --only <label>")
            }
            Self::Cancelled => f.write_str("cancelled"),
        }
    }
}
impl std::error::Error for SelectionError {}

/// Attempts are in enumeration order, with unstarted members omitted.
#[derive(Debug)]
pub struct SelectionOutcome {
    pub kind: &'static str,
    pub identity: Option<String>,
    pub url: String,
    pub section: Option<String>,
    pub members: usize,
    pub problems: Vec<ProblemOutcome>,
    pub cancelled: bool,
    pub membership_error: Option<String>,
    pub findings: Vec<String>,
    pub warnings: Vec<String>,
    pub provenance: Option<Provenance>,
    pub cache_warnings: Vec<http::cache::Warning>,
    pub http_warnings: Vec<http::Warning>,
}
impl SelectionOutcome {
    /// Fetch's library-level status, before CLI delivery and signal handling.
    pub fn exit_code(&self) -> u8 {
        if self.cancelled {
            return 130;
        }
        let succeeded = self
            .problems
            .iter()
            .filter(|p| {
                matches!(p.storage.outcome.as_str(), "committed" | "unchanged")
                    || p.placeholder == Some(PlaceholderState::Created)
            })
            .count();
        // Workspace failures precede partial outcomes across every member.
        if self.problems.iter().any(|p| {
            p.placeholder == Some(PlaceholderState::Failed)
                || !matches!(
                    p.storage.outcome.as_str(),
                    "committed" | "unchanged" | "conflict"
                ) && p.failure.is_none()
        }) || (succeeded == 0 && self.membership_error.is_some())
        {
            return 8;
        }
        if self.problems.iter().any(partial)
            || (succeeded > 0
                && (succeeded < self.problems.len() || self.membership_error.is_some()))
        {
            return 9;
        }
        if self.problems.iter().any(|p| p.failure.is_some()) {
            return 12;
        }
        0
    }
}
fn partial(problem: &ProblemOutcome) -> bool {
    problem.placeholder == Some(PlaceholderState::Created)
        || problem.storage.outcome == "conflict"
        || (problem.storage.outcome == "committed"
            && problem.storage.findings.iter().any(|f| {
                matches!(
                    f.split(':').next().unwrap_or(f),
                    "metadata_conflict"
                        | "metadata_not_applied"
                        | "metadata_pending"
                        | "history_pending"
                        | "history_blocked"
                        | "journal_pending"
                )
            }))
}

/// Enumerate once, apply labels and the 50-member bound, then fetch sequentially
/// through the single-problem path with one shared HTTP invocation budget.
/// Contest membership is edited last, admitting only committed disk records.
pub async fn selection(
    lock: &WorkspaceLock,
    http: &mut CachedDispatcher,
    reference: &Resolved,
    language: Language,
    attempted_at: &str,
    cancel: &CancelToken,
    options: &mut SelectionOptions,
) -> Result<SelectionOutcome, SelectionError> {
    if cancel.is_cancelled() {
        return Err(SelectionError::Cancelled);
    }
    let mut contest = None;
    let mut out = SelectionOutcome {
        kind: "problem",
        identity: None,
        url: String::new(),
        section: None,
        members: 0,
        problems: Vec::new(),
        cancelled: false,
        membership_error: None,
        findings: Vec::new(),
        warnings: Vec::new(),
        provenance: None,
        cache_warnings: Vec::new(),
        http_warnings: Vec::new(),
    };
    let members = match reference {
        Resolved::Problem(problem) => {
            if !options.only.is_empty() {
                return Err(SelectionError::OnlyForBulk);
            }
            out.identity = Some(problem.identity.to_string());
            out.url.clone_from(&problem.url);
            vec![Member {
                title: None,
                label: String::new(),
                problem: problem.clone(),
            }]
        }
        Resolved::Contest(reference) => {
            let preflight = (|| {
                let guard = lock
                    .acquire("fetch contest preflight")
                    .map_err(|e| e.to_string())?;
                let identity = crate::names::ProblemIdentity::parse(&reference.identity)
                    .map_err(|e| e.to_string())?;
                crate::workspace::layout::check_key(guard.root(), "contests", &identity)
                    .map_err(|e| e.to_string())
            })();
            if let Err(error) = preflight {
                out.kind = "contest";
                out.identity = Some(reference.identity.clone());
                out.url.clone_from(&reference.url);
                out.membership_error = Some(error);
                return Ok(out);
            }
            let fetched = sites::fetch_contest(http, reference, cancel)
                .await
                .map_err(SelectionError::Site)?;
            out.kind = "contest";
            out.identity = Some(fetched.parsed.identity.clone());
            out.url.clone_from(&fetched.parsed.url);
            out.provenance = Some(fetched.provenance);
            out.warnings = fetched.warnings;
            contest = Some(fetched.parsed);
            Vec::new()
        }
        Resolved::Section(reference) => {
            let fetched = sites::fetch_section(http, reference, cancel)
                .await
                .map_err(SelectionError::Site)?;
            out.kind = "problem_set";
            out.url = fetched.provenance.url.clone();
            out.section = Some(fetched.parsed.section);
            out.provenance = Some(fetched.provenance);
            out.warnings = fetched.warnings;
            fetched.parsed.members
        }
    };
    let members = contest
        .as_ref()
        .map_or(members.as_slice(), |c| c.members.as_slice());
    let selected =
        sites::select_members(members, &options.only).map_err(SelectionError::Selection)?;
    if options.require_single && selected.len() != 1 {
        return Err(SelectionError::SwitchNeedsOne);
    }
    out.members = selected.len();
    out.cache_warnings = http.take_warnings();
    out.http_warnings = http.dispatcher.permits.take_warnings();
    for member in &selected {
        if cancel.is_cancelled() {
            break;
        }
        out.problems.push(
            problem_with_options(
                lock,
                http,
                &member.problem,
                language,
                attempted_at,
                cancel,
                options.problem.clone(),
            )
            .await,
        );
        crate::storage::crash::point("fetch.member_finished");
    }
    crate::storage::crash::stderr_barrier("fetch.before_placeholders");
    if !cancel.is_cancelled() {
        let candidates: Vec<_> = out
            .problems
            .iter()
            .enumerate()
            .filter(|(_, p)| p.eligible)
            .map(|(i, p)| Candidate {
                selection: match out.kind {
                    "contest" => out.identity.clone(),
                    "problem_set" => Some(format!(
                        "CSES section {}",
                        out.section.as_deref().unwrap_or("unknown")
                    )),
                    _ => None,
                },
                members: out.members,
                label: selected[i].label.clone(),
                identity: p.identity.clone(),
                reason: p
                    .failure
                    .as_ref()
                    .expect("eligible failure")
                    .for_problem(&p.identity),
                not_found: p.failure.as_ref().is_some_and(|f| f.class == "not_found"),
            })
            .collect();
        if !candidates.is_empty() {
            let approval = match &mut options.placeholders {
                PlaceholderPolicy::Never => None,
                PlaceholderPolicy::Always => {
                    for candidate in &candidates {
                        if candidate.not_found {
                            crate::stderrln!(
                                "cpf: warning: {}: the site reported this problem as nonexistent (not_found)",
                                candidate.identity
                            );
                        }
                    }
                    Some(Approval::Yes)
                }
                PlaceholderPolicy::Ask(prompt) => Some(prompt(&candidates)),
            };
            if approval == Some(Approval::Cancelled) {
                cancel.cancel();
            }
            for (i, problem) in out
                .problems
                .iter_mut()
                .enumerate()
                .filter(|(_, p)| p.eligible)
            {
                if cancel.is_cancelled() {
                    break;
                }
                problem.placeholder = match approval {
                    None => Some(PlaceholderState::NotRequested),
                    Some(Approval::No) => Some(PlaceholderState::Declined),
                    Some(Approval::Cancelled) => break,
                    Some(Approval::Yes) => {
                        let result = crate::storage::fetch::placeholder::create(
                            lock,
                            &problem.identity,
                            &selected[i].problem.url,
                            options.problem.config_path.clone(),
                        );
                        problem.storage.findings.extend(result.finding);
                        problem.storage.warnings.extend(result.warnings);
                        Some(result.state)
                    }
                };
                if approval.is_some()
                    && problem
                        .failure
                        .as_ref()
                        .is_some_and(|f| f.class == "not_found")
                {
                    problem
                        .storage
                        .warnings
                        .push("placeholder_not_found".into());
                }
            }
        }
    }
    // Cancellation stops admission of the membership edit as well.
    if !cancel.is_cancelled() {
        if let Some(contest) = &contest {
            let membership = membership::edit(lock, contest, &selected);
            out.membership_error = membership.error;
            out.findings = membership.findings;
            out.warnings.extend(membership.warnings);
        }
    }
    out.cancelled = cancel.is_cancelled();
    if out.cancelled && out.problems.is_empty() {
        return Err(SelectionError::Cancelled);
    }
    Ok(out)
}
