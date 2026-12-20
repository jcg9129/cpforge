//! Approved failed first fetches publish add-style directories, without a fetch transaction.
use std::path::PathBuf;

use crate::{
    fetch::PlaceholderState,
    names::{ProblemIdentity, Resolution},
    storage::{ErrorKind, WorkspaceGuard, WorkspaceLock},
    workspace::layout,
};

#[derive(Debug)]
pub(crate) struct PlaceholderResult {
    pub state: PlaceholderState,
    pub finding: Option<String>,
    pub warnings: Vec<String>,
}

fn inspect(guard: &WorkspaceGuard<'_>, identity: &ProblemIdentity) -> Result<bool, &'static str> {
    layout::check_key(guard.root(), "problems", identity).map_err(|_| "key_collision")?;
    if super::incomplete(guard.root(), identity.name()).is_some() {
        return Err("fetch_incomplete");
    }
    match crate::selection::inspect_problem_for(guard.root(), identity.name(), Some(identity))
        .map_err(|_| "name_collision")?
        .0
    {
        Resolution::Exists => Ok(false),
        Resolution::Create => Ok(true),
        _ => Err("name_collision"),
    }
}

pub(crate) fn create(
    lock: &WorkspaceLock,
    identity: &str,
    url: &str,
    config_path: Option<PathBuf>,
) -> PlaceholderResult {
    let mut report = crate::workspace::Report::default();
    let result = (|| {
        let guard = lock.acquire("fetch placeholder").map_err(|e| {
            if matches!(e.kind, ErrorKind::Busy { .. }) {
                "busy"
            } else {
                "io"
            }
        })?;
        let parsed = ProblemIdentity::parse(identity).map_err(|_| "name_collision")?;
        if !matches!(parsed, ProblemIdentity::Remote(_)) {
            return Err("name_collision");
        }
        if !inspect(&guard, &parsed)? {
            return Ok(PlaceholderState::Existing);
        }
        let now = crate::organisation::now().map_err(|_| "io")?;
        let (mut document, template) =
            crate::add::fetch_material(&guard, parsed.name(), identity, &now, config_path)
                .map_err(|_| "config")?;
        if url.is_empty() || url.len() > 2048 {
            return Err("config");
        }
        document["problem"]["url"] = toml_edit::value(url);
        crate::workspace_files::check_problem(&document).map_err(|_| "config")?;
        let bytes = super::encoded(&document).map_err(|_| "config")?;
        let directory = layout::problem(guard.root(), &parsed).map_err(|_| "io")?;
        match crate::add::stage_and_publish(
            &guard,
            &directory,
            &parsed,
            &bytes,
            template.as_ref(),
            &mut report,
        ) {
            Ok(true) => Ok(PlaceholderState::Created),
            other => {
                // An outside creator can win the no-clobber publication race.
                match inspect(&guard, &parsed) {
                    Ok(false) => Ok(PlaceholderState::Existing),
                    Err(reason) => Err(reason),
                    Ok(true) => Err(if other.is_ok() {
                        "name_collision"
                    } else {
                        "io"
                    }),
                }
            }
        }
    })();
    PlaceholderResult {
        state: result.as_ref().copied().unwrap_or(PlaceholderState::Failed),
        finding: result
            .err()
            .map(|reason| format!("placeholder_failed:{reason}")),
        warnings: report
            .warnings
            .into_iter()
            .map(|warning| {
                if warning.contains("durability uncertain:") {
                    format!("durability_uncertain:{warning}")
                } else {
                    format!("cleanup_pending:{warning}")
                }
            })
            .collect(),
    }
}
