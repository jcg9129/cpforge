//! Schema-2 shared-root membership, also used by fsck's report reader.
use super::{
    e,
    judging::serialized,
    read,
    value::{Error, Result, Value, bounded, checked_array, ident, required},
};
use crate::report as r;
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn sessions(sessions: &[r::PersistentSession]) -> Result<Value> {
    checked_array(sessions, 1, |session| {
        for id in &session.tests {
            ident(id)?;
        }
        if let Some(id) = &session.ended_by {
            ident(id)?;
        }
        if session.tests.is_empty() || session.tests.len() > 1000 {
            return Err(Error("invalid persistent membership size"));
        }
        let value = serialized(session)?;
        // A bounded identifier, including JSON escaping, costs at most 98 B.
        bounded(&value, 256 + 100 * session.tests.len())?;
        Ok(value)
    })
}

fn array<'a>(v: &'a Json, key: &str) -> Result<&'a [Json]> {
    v.get(key)
        .and_then(Json::as_array)
        .map(Vec::as_slice)
        .ok_or(Error("missing persistent report array"))
}

fn canonical<T: serde::Serialize>(input: &Json, value: &T) -> Result<()> {
    required(
        input,
        &serde_json::to_value(value).map_err(|_| Error("invalid persistent value"))?,
    )
}

/// Schema 1 must refuse even null/false new members. Unknown unrelated
/// members retain the report contract's ordinary forward-compatibility rule.
pub(super) fn validate(v: &Json) -> Result<()> {
    let tests = array(v, "tests")?;
    let executions = array(v, "executions")?;
    let config = &v["target"]["check"]["interactive"];
    let new_role = executions.iter().any(|e| e["role"]["kind"] == "session");
    let new_reason = tests
        .iter()
        .any(|t| t["verdict"]["reason"] == "session_ended")
        || executions
            .iter()
            .any(|e| e["coverage"]["reason"] == "session_ended");
    if v["schema"] == 1 {
        if v.get("sessions").is_some()
            || config.get("persistent").is_some()
            || tests
                .iter()
                .any(|t| t["session"].get("persistent").is_some())
            || new_role
            || new_reason
        {
            return Err(Error("persistent members require report schema 2"));
        }
        return Ok(());
    }
    let sessions: Vec<r::PersistentSession> = match v.get("sessions") {
        Some(value) => serde_json::from_value(value.clone())
            .map_err(|_| Error("invalid persistent sessions"))?,
        None => Vec::new(), // Early schema-2 reports predate S2b.
    };
    self::sessions(&sessions)?;
    if let Some(value) = v.get("sessions") {
        canonical(value, &sessions)?;
    }
    let enabled = config
        .get("persistent")
        .and_then(Json::as_bool)
        .unwrap_or(false);
    if sessions.is_empty() {
        if new_role
            || new_reason
            || (enabled && !tests.is_empty())
            || tests.iter().any(|t| !t["session"]["persistent"].is_null())
        {
            return Err(Error("persistent tests require a session"));
        }
        return Ok(());
    }
    if !enabled || v["command"] != "test" {
        return Err(Error("shared sessions require a persistent test job"));
    }
    let mut membership = BTreeMap::new();
    let mut ordered = Vec::new();
    let mut shared = BTreeSet::new();
    for (index, session) in sessions.iter().enumerate() {
        if session.index as usize != index || !shared.insert(session.solution as usize) {
            return Err(Error("invalid persistent session index"));
        }
        let execution = executions
            .get(session.solution as usize)
            .ok_or(Error("persistent solution index is out of range"))?;
        if execution["role"]["kind"] != "session"
            || execution["role"]["session"] != session.index
            || execution["stage"] != "run"
        {
            return Err(Error(
                "persistent solution must reference a session-role run",
            ));
        }
        if session
            .ended_by
            .as_ref()
            .is_some_and(|id| !session.tests.contains(id))
        {
            return Err(Error("persistent ended_by is not a member"));
        }
        for (position, id) in session.tests.iter().enumerate() {
            if membership
                .insert(id.as_str(), (session, position))
                .is_some()
            {
                return Err(Error("duplicate persistent membership"));
            }
            ordered.push(id.as_str());
        }
    }
    if ordered.len() != tests.len()
        || ordered
            .iter()
            .zip(tests)
            .any(|(id, t)| t["id"].as_str() != Some(*id))
    {
        return Err(Error("persistent membership order does not match tests"));
    }
    for (index, execution) in executions.iter().enumerate() {
        if (execution["role"]["kind"] == "session") != shared.contains(&index) {
            return Err(Error("orphan session-role execution"));
        }
    }
    let mut totals = vec![0_u64; sessions.len()];
    let mut skipped_members = BTreeSet::new();
    for test in tests {
        let id = test["id"]
            .as_str()
            .ok_or(Error("invalid persistent test id"))?;
        let (session, position) = membership[id];
        if test["solution"] != session.solution {
            return Err(Error("persistent test references the wrong solution"));
        }
        let first = read::read_u32(&test["executions"]["first"])? as usize;
        let count = read::read_u32(&test["executions"]["count"])? as usize;
        let end = first
            .checked_add(count)
            .filter(|end| *end <= executions.len())
            .ok_or(Error("invalid persistent test range"))?;
        if shared.range(first..end).next().is_some() {
            return Err(Error("shared solution is inside a test execution range"));
        }
        if executions[first..end]
            .iter()
            .any(|e| e["role"]["kind"] == "interactor")
            && session.solution as usize >= first
        {
            return Err(Error("shared solution must precede its interactors"));
        }
        let participation = &test["session"]["persistent"];
        if !test["session"].is_null() {
            let participation: r::PersistentParticipation =
                serde_json::from_value(participation.clone())
                    .map_err(|_| Error("invalid persistent participation"))?;
            canonical(&test["session"]["persistent"], &participation)?;
            if participation.session != session.index || participation.position as usize != position
            {
                return Err(Error("persistent participation does not match membership"));
            }
            totals[session.index as usize] = totals[session.index as usize]
                .checked_add(participation.unconsumed)
                .ok_or(Error("persistent byte count overflow"))?;
        } else {
            // Preparation can fail or be cancelled before I starts. Such a
            // test has no participation facts, but still owns that failure.
            let failed_before_start = matches!(
                test["verdict"]["kind"].as_str(),
                Some("infrastructure" | "cancelled" | "checker_failed")
            );
            let interactor_started = executions[first..end]
                .iter()
                .any(|e| e["role"]["kind"] == "interactor" && e["coverage"]["kind"] == "started");
            if interactor_started || (test["verdict"]["kind"] != "not_run" && !failed_before_start)
            {
                return Err(Error("started persistent test has no participation"));
            }
        }
        if test["verdict"]["reason"] == "session_ended" {
            if !test["session"].is_null() {
                return Err(Error("session_ended member has participation"));
            }
            let ended = session
                .ended_by
                .as_ref()
                .and_then(|id| session.tests.iter().position(|t| t == id));
            if ended.is_none_or(|ended| ended >= position) {
                return Err(Error("session_ended requires an earlier ending case"));
            }
            let ending = &tests[ended.expect("validated ending position")]["verdict"]["kind"];
            if matches!(
                ending.as_str(),
                Some("passed" | "cancelled" | "infrastructure" | "not_run")
            ) {
                return Err(Error("session_ended requires a non-accepted ending case"));
            }
            skipped_members.extend(first..end);
        }
    }
    for (index, execution) in executions.iter().enumerate() {
        if execution["coverage"]["reason"] == "session_ended" && !skipped_members.contains(&index) {
            return Err(Error(
                "session_ended execution is outside an unstarted member",
            ));
        }
    }
    for session in &sessions {
        if totals[session.index as usize] != session.unconsumed {
            return Err(Error("persistent unconsumed total does not match cases"));
        }
        if let Some(id) = &session.ended_by {
            let ending = tests
                .iter()
                .find(|t| t["id"].as_str() == Some(id.as_str()))
                .expect("membership validated");
            if ending["verdict"]["kind"] == "passed" {
                return Err(Error("persistent ended_by names an accepted case"));
            }
        }
    }
    Ok(())
}

/// Validate the same relationships before encoding, without cloning stream
/// captures or materializing an entire report solely for membership checks.
pub(super) fn validate_engine(v: &e::ReportData) -> Result<()> {
    let config = v
        .details
        .target
        .as_ref()
        .and_then(|t| t.check.as_ref())
        .and_then(|c| c.interactive.as_ref());
    if v.details.sessions.is_empty() {
        if v.executions.iter().any(|e| {
            matches!(e.plan.role, e::Role::Session { .. })
                || e.result.coverage
                    == r::Coverage::Skipped {
                        reason: r::SkipReason::SessionEnded,
                    }
        }) || v.tests.iter().any(|t| {
            t.session.as_ref().is_some_and(|s| s.persistent.is_some())
                || t.verdict
                    == Some(r::TestVerdict::NotRun {
                        reason: r::SkipReason::SessionEnded,
                    })
        }) || (config.is_some_and(|c| c.persistent) && !v.tests.is_empty())
        {
            return Err(Error("persistent tests require a session"));
        }
        return Ok(());
    }
    let executions = v.executions.iter().map(|execution| {
        let role = match execution.plan.role {
            e::Role::Session { session } => json!({"kind":"session", "session":session}),
            e::Role::Interactor { .. } => json!({"kind":"interactor"}),
            _ => json!({"kind":"other"}),
        };
        let reason = match execution.result.coverage {
            r::Coverage::Skipped { reason } => Some(reason.wire_token()),
            _ => None,
        };
        json!({"role":role, "stage":if execution.plan.stage == e::Stage::Run {"run"} else {"other"},
            "coverage":{"kind":execution.result.coverage.wire_token(),"reason":reason}})
    }).collect::<Vec<_>>();
    let tests = v.tests.iter().map(|t| {
        let owner = v.details.sessions.iter().find(|s| s.tests.iter().any(|id| id == t.frozen.id.as_str()));
        let reason = match &t.verdict { Some(r::TestVerdict::NotRun { reason }) => Some(reason.wire_token()), _ => None };
        json!({
            "id":t.frozen.id.as_str(), "solution":owner.map(|s| s.solution),
            "executions":{"first":t.first_execution,"count":t.execution_count},
            "session":t.session.as_ref().map(|s| json!({"persistent":s.persistent})),
            "verdict":{"kind":t.verdict.as_ref().map(r::TestVerdict::wire_token),"reason":reason},
        })
    }).collect::<Vec<_>>();
    validate(&json!({
        "schema":2,"command":v.command.wire_token(),"sessions":v.details.sessions,
        "target":{"check":{"interactive":config}},"executions":executions,"tests":tests,
    }))
}

#[cfg(test)]
mod tests;
