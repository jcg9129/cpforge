//! Batch judge evidence in Appendix A member order.
use super::value::*;
use crate::report as r;

pub(super) fn serialized<T: serde::Serialize>(v: &T) -> Result<Value> {
    serde_json::to_vec(v)
        .map(Value::Verbatim)
        .map_err(|_| Error("judging encoding failed"))
}
pub(super) fn config(v: &r::CheckConfig) -> Result<Value> {
    if v.kind == r::CheckMode::Compare && matches!(v.scoring, r::Scoring::Points { .. }) {
        return Err(Error("comparison cannot use points scoring"));
    }
    if v.scoring == r::Scoring::Groups && v.kind != r::CheckMode::Compare {
        return Err(Error("groups-only scoring requires comparison"));
    }
    if (v.kind == r::CheckMode::Interactive) != v.interactive.is_some() {
        return Err(Error("interactive config does not match check kind"));
    }
    if v.run_twice.is_some() && v.interactive.is_some() {
        return Err(Error("two-pass cannot be interactive"));
    }
    if v.interactive.as_ref().is_some_and(|i| {
        i.persistent
            && (i.mode != r::InteractiveMode::Relay
                || i.checking != r::InteractiveChecking::Interactor)
    }) {
        return Err(Error(
            "persistent config requires relay and interactor checking",
        ));
    }
    r::test_score(v.scoring, &r::TestVerdict::Passed, None)
        .map_err(|_| Error("invalid scoring scale"))?;
    // Wire nullable members are required even when the fingerprint's compact
    // semantic representation omits inactive settings.
    Ok(obj([
        ("kind", serialized(&v.kind)?),
        ("answer", serialized(&v.answer)?),
        ("scoring", serialized(&v.scoring)?),
        ("display", serialized(&v.display)?),
        ("interactive", serialized(&v.interactive)?),
        ("run_twice", serialized(&v.run_twice)?),
    ]))
}
pub(super) fn aggregate(v: &r::AggregateScore) -> Result<Value> {
    let json = serde_json::to_value(v).map_err(|_| Error("invalid aggregate score"))?;
    read_aggregate_score(&json)?;
    serialized(v)
}
pub(super) fn text(v: &r::JudgeText, cap: usize, utf8: bool) -> Result<Value> {
    if v.head.len() > cap
        || v.len < v.head.len() as u64
        || (utf8 && std::str::from_utf8(&v.head).is_err())
    {
        return Err(Error("invalid judge text summary"));
    }
    Ok(obj([
        ("head", super::native::ns(&v.head)),
        ("len", u(v.len)),
        ("truncated", b(v.len > v.head.len() as u64)),
        ("sha256", hex(&v.sha256)),
    ]))
}
pub(super) fn optional_text(v: Option<&r::JudgeText>, cap: usize, utf8: bool) -> Result<Value> {
    v.map(|v| text(v, cap, utf8))
        .transpose()
        .map(|v| v.unwrap_or(Value::Null))
}
pub(super) fn validation(v: &r::Validation) -> Result<Value> {
    let value = obj([
        ("execution", n(v.execution)),
        ("profile", serialized(&v.profile)?),
        ("outcome", serialized(&v.outcome)?),
        ("stderr", optional_text(v.stderr.as_ref(), 1024, false)?),
    ]);
    bounded(&value, 2560)?;
    Ok(value)
}
pub(super) fn judge(v: &r::Judge) -> Result<Value> {
    if v.role == r::JudgeRole::Bridge
        && (v.profile != r::JudgeProfile::Testlib
            || matches!(v.result, Some(r::JudgeResult::Scored { .. })))
    {
        return Err(Error("bridge requires testlib transport evidence"));
    }
    if v.name.is_some() && v.role != r::JudgeRole::Checker {
        return Err(Error("only checker judges have names"));
    }
    if let Some(r::JudgeResult::Scored { raw, scale }) = v.result {
        if raw > scale {
            return Err(Error("judge score exceeds scale"));
        }
    }
    if v.profile == r::JudgeProfile::Simple && (v.message.is_some() || v.report.is_some()) {
        return Err(Error("simple judge has testlib evidence"));
    }
    if matches!(
        v.result,
        Some(r::JudgeResult::NotRead {
            reason: r::JudgeNotRead::ExtractionFailed
        })
    ) && v.report.as_ref().is_some_and(|v| v.path.is_some())
    {
        return Err(Error("failed extraction names an extracted report"));
    }
    let report = v
        .report
        .as_ref()
        .map(|v| -> Result<Value> {
            if v.bytes > 65_537 || (v.bytes > 65_536 && v.path.is_some()) {
                return Err(Error("judge report exceeds read cap"));
            }
            let path = v
                .path
                .as_ref()
                .map(|p| -> Result<Value> {
                    let run = p
                        .strip_suffix("/judge/report")
                        .ok_or(Error("invalid judge report path"))?;
                    super::schema::run_id(run)?;
                    Ok(s(p))
                })
                .transpose()?
                .unwrap_or(Value::Null);
            Ok(obj([
                ("path", path),
                ("bytes", u(v.bytes)),
                ("encoding", serialized(&v.encoding)?),
            ]))
        })
        .transpose()?
        .unwrap_or(Value::Null);
    let value = obj([
        ("role", serialized(&v.role)?),
        (
            "name",
            v.name
                .as_deref()
                .map(ident)
                .transpose()?
                .unwrap_or(Value::Null),
        ),
        ("execution", n(v.execution)),
        ("profile", serialized(&v.profile)?),
        ("result", serialized(&v.result)?),
        ("message", optional_text(v.message.as_ref(), 4096, true)?),
        ("stderr", optional_text(v.stderr.as_ref(), 1024, false)?),
        ("report", report),
    ]);
    bounded(&value, 11 * 1024)?;
    Ok(value)
}

type Json = serde_json::Value;
fn member<'a>(v: &'a Json, key: &str) -> Result<&'a Json> {
    v.get(key).ok_or(Error("missing judging member"))
}
fn parsed<T: serde::de::DeserializeOwned + serde::Serialize>(v: &Json) -> Result<T> {
    let result = serde_json::from_value(v.clone()).map_err(|_| Error("invalid judging value"))?;
    required(
        v,
        &serde_json::to_value(&result).map_err(|_| Error("invalid judging value"))?,
    )?;
    Ok(result)
}
fn optional<T>(v: &Json, f: impl FnOnce(&Json) -> Result<T>) -> Result<Option<T>> {
    if v.is_null() {
        Ok(None)
    } else {
        f(v).map(Some)
    }
}
pub(super) fn read_text(v: &Json, cap: usize, utf8: bool) -> Result<r::JudgeText> {
    let native = member(v, "head")?;
    // One canonical `ns` form (report §§3.3, 3.5).
    let head = match (native.get("utf8"), native.get("bytes_b64")) {
        (Some(text), None) => {
            let text = text.as_str().ok_or(Error("invalid summary head"))?;
            if super::native::eligible(text.as_bytes()).is_none() {
                return Err(Error("invalid UTF-8 summary head"));
            }
            text.as_bytes().to_vec()
        }
        (None, Some(b64)) => {
            let bytes = super::decode_base64(b64.as_str().ok_or(Error("invalid summary head"))?)?;
            if super::native::eligible(&bytes).is_some() {
                return Err(Error("non-canonical summary head"));
            }
            bytes
        }
        _ => return Err(Error("invalid summary head")),
    };
    let len = super::read::read_u64(member(v, "len")?)?;
    let hash = member(v, "sha256")?
        .as_str()
        .ok_or(Error("invalid text hash"))?;
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
    {
        return Err(Error("invalid text hash"));
    }
    let mut sha256 = [0; 32];
    for (i, byte) in sha256.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hash[i * 2..i * 2 + 2], 16)
            .map_err(|_| Error("invalid text hash"))?;
    }
    if member(v, "truncated")?.as_bool() != Some(len > head.len() as u64) {
        return Err(Error("invalid text truncation"));
    }
    if len == head.len() as u64 {
        use sha2::{Digest, Sha256};
        if Sha256::digest(&head)[..] != sha256[..] {
            return Err(Error("summary hash does not cover its value"));
        }
    }
    let result = r::JudgeText { head, len, sha256 };
    text(&result, cap, utf8)?;
    Ok(result)
}
pub fn read_check_config(v: &Json) -> Result<r::CheckConfig> {
    for key in [
        "kind",
        "answer",
        "scoring",
        "display",
        "interactive",
        "run_twice",
    ] {
        member(v, key)?;
    }
    if let Some(interactive) = v.get("interactive").filter(|v| !v.is_null()) {
        for key in [
            "checking",
            "mode",
            "idle_us",
            "early_reader_close",
            "interactor_allowance_us",
            "peer_allowance_us",
            "solution_seed",
            "interactor_seed",
        ] {
            member(interactive, key)?;
        }
    }
    // Schema-1 and early schema-2 configurations predate persistence. The
    // envelope reader rejects new members in schema 1 before this fallback.
    let mut normalized = v.clone();
    if let Some(interactive) = normalized
        .get_mut("interactive")
        .and_then(Json::as_object_mut)
    {
        interactive.entry("persistent").or_insert(Json::Bool(false));
    }
    let result = parsed(&normalized)?;
    config(&result)?;
    Ok(result)
}
pub fn read_judge_result(v: &Json) -> Result<r::JudgeResult> {
    let result = parsed(v)?;
    if let r::JudgeResult::Scored { raw, scale } = result {
        if raw > scale {
            return Err(Error("judge score exceeds scale"));
        }
    }
    Ok(result)
}
pub fn read_judged_check(v: &Json) -> Result<r::JudgedCheck> {
    let result = parsed(v)?;
    if let r::JudgedCheck::Scored { raw, scale, .. } = result {
        if raw > scale {
            return Err(Error("check score exceeds scale"));
        }
    }
    Ok(result)
}
pub fn read_validation(v: &Json) -> Result<r::Validation> {
    let result = r::Validation {
        execution: super::read::read_u32(member(v, "execution")?)?,
        profile: parsed(member(v, "profile")?)?,
        outcome: parsed(member(v, "outcome")?)?,
        stderr: optional(member(v, "stderr")?, |v| read_text(v, 1024, false))?,
    };
    validation(&result)?;
    Ok(result)
}
pub fn read_judge(v: &Json) -> Result<r::Judge> {
    let result = r::Judge {
        name: optional(member(v, "name")?, |v| {
            let name = v.as_str().ok_or(Error("invalid judge name"))?;
            ident(name)?;
            Ok(name.to_owned())
        })?,
        role: parsed(member(v, "role")?)?,
        execution: super::read::read_u32(member(v, "execution")?)?,
        profile: parsed(member(v, "profile")?)?,
        result: optional(member(v, "result")?, read_judge_result)?,
        message: optional(member(v, "message")?, |v| read_text(v, 4096, true))?,
        stderr: optional(member(v, "stderr")?, |v| read_text(v, 1024, false))?,
        report: optional(member(v, "report")?, |v| {
            Ok(r::JudgeReport {
                path: parsed(member(v, "path")?)?,
                bytes: super::read::read_u64(member(v, "bytes")?)?,
                encoding: parsed(member(v, "encoding")?)?,
            })
        })?,
    };
    judge(&result)?;
    Ok(result)
}
pub fn read_aggregate_score(v: &Json) -> Result<r::AggregateScore> {
    let group_values = member(v, "groups")?;
    member(v, "selection")?;
    let result: r::AggregateScore = parsed(v)?;
    let grouped = result.groups().is_some();
    match &result {
        r::AggregateScore::Points {
            aggregation,
            value,
            max,
            full,
            selection,
            ..
        } => {
            if value > max
                || (!grouped && *full != (value == max))
                || grouped != (*aggregation == r::Aggregation::Groups)
                || grouped != selection.is_some()
            {
                return Err(Error("invalid aggregate score"));
            }
        }
        r::AggregateScore::Incomplete {
            aggregation,
            missing,
            full,
            selection,
            ..
        } => {
            if (!grouped && (*missing == 0 || v.get("full").is_some()))
                || (grouped && *full != Some(false))
                || grouped != (*aggregation == r::Aggregation::Groups)
                || grouped != selection.is_some()
            {
                return Err(Error("invalid incomplete score"));
            }
        }
        r::AggregateScore::NoTests { selection, .. } => {
            if grouped != selection.is_some() {
                return Err(Error("invalid no_tests score"));
            }
        }
    }
    if let Some(groups) = result.groups() {
        if groups.is_empty() || groups.len() > 64 {
            return Err(Error("invalid group count"));
        }
        let mut names = std::collections::BTreeSet::new();
        let mut indices = std::collections::BTreeSet::new();
        for (group, json) in groups.iter().zip(
            group_values
                .as_array()
                .ok_or(Error("invalid group array"))?,
        ) {
            ident(&group.name)?;
            if !names.insert(crate::names::collision_key(&group.name))
                || group.points > 1_000_000_000
                || group.requires.len() > 63
                || group.tests.windows(2).any(|p| p[0] >= p[1])
                || group.tests.iter().any(|i| !indices.insert(*i))
                || (group.state == r::GroupState::Incomplete) != group.value.is_none()
                || (group.state == r::GroupState::Incomplete && json.get("value").is_some())
                || group
                    .value
                    .is_some_and(|v| v.nanounits() > i128::from(group.points) * r::Score::UNIT)
                || matches!(group.state, r::GroupState::Blocked | r::GroupState::Zero)
                    && group.value != r::Score::new(0)
                || group.state == r::GroupState::Full
                    && group.value.map(r::Score::nanounits)
                        != Some(i128::from(group.points) * r::Score::UNIT)
            {
                return Err(Error("invalid group row"));
            }
            let mut requires = std::collections::BTreeSet::new();
            for name in &group.requires {
                ident(name)?;
                if name == &group.name
                    || !requires.insert(name)
                    || !groups.iter().any(|g| &g.name == name)
                {
                    return Err(Error("invalid group requirement"));
                }
            }
        }
        let mut done = std::collections::BTreeSet::new();
        for _ in groups {
            for group in groups {
                if group.requires.iter().all(|n| done.contains(n)) {
                    done.insert(group.name.clone());
                }
            }
        }
        if done.len() != groups.len() {
            return Err(Error("group dependency cycle"));
        }
        for group in groups {
            let required: Vec<_> = groups
                .iter()
                .filter(|g| group.requires.contains(&g.name))
                .collect();
            let incomplete = required
                .iter()
                .any(|g| g.state == r::GroupState::Incomplete);
            let blocked = required.iter().any(|g| g.state != r::GroupState::Full);
            if (group.state != r::GroupState::Incomplete && incomplete)
                || (group.state == r::GroupState::Blocked && !blocked)
                || (matches!(
                    group.state,
                    r::GroupState::Full | r::GroupState::Partial | r::GroupState::Zero
                ) && blocked)
                || (group.tests.is_empty() && group.state != r::GroupState::Incomplete)
            {
                return Err(Error("group state contradicts dependencies or selection"));
            }
        }
        match &result {
            r::AggregateScore::Points {
                value,
                max,
                full,
                selection,
                ..
            } => {
                let counted: Vec<_> = groups
                    .iter()
                    .filter(|g| g.state != r::GroupState::Incomplete)
                    .collect();
                let sum = counted
                    .iter()
                    .map(|g| g.value.expect("complete group value").nanounits())
                    .sum::<i128>();
                let maximum = counted
                    .iter()
                    .map(|g| i128::from(g.points) * r::Score::UNIT)
                    .sum::<i128>();
                let complete = *selection == Some(r::GroupSelection::Complete);
                if value.nanounits() != sum
                    || max.nanounits() != maximum
                    || *full != (complete && counted.iter().all(|g| g.state == r::GroupState::Full))
                    || (complete && counted.len() != groups.len())
                {
                    return Err(Error("group total contradicts group rows"));
                }
            }
            r::AggregateScore::NoTests { selection, .. } => {
                if *selection != Some(r::GroupSelection::Partial)
                    || groups
                        .iter()
                        .any(|g| !g.tests.is_empty() || g.state != r::GroupState::Incomplete)
                {
                    return Err(Error("no_tests contradicts group rows"));
                }
            }
            r::AggregateScore::Incomplete {
                missing, selection, ..
            } => {
                let incomplete_members = groups
                    .iter()
                    .filter(|g| g.state == r::GroupState::Incomplete)
                    .map(|g| g.tests.len())
                    .sum::<usize>();
                let supported = groups.iter().any(|g| {
                    g.state == r::GroupState::Incomplete
                        && !g.tests.is_empty()
                        && (*missing > 0
                            || g.requires.iter().any(|name| {
                                groups.iter().any(|required| {
                                    &required.name == name
                                        && required.state == r::GroupState::Incomplete
                                })
                            }))
                });
                if !supported
                    || *missing as usize > incomplete_members
                    || (*selection == Some(r::GroupSelection::Complete)
                        && (*missing == 0 || groups.iter().any(|g| g.tests.is_empty())))
                {
                    return Err(Error("incomplete total contradicts group rows"));
                }
            }
        }
    }
    Ok(result)
}
pub(super) fn validate_members(v: &Json) -> Result<()> {
    super::persistent::validate(v)?;
    validate_two_pass(v)?;
    for key in ["roles", "submission", "stress"] {
        member(v, key)?;
    }
    if member(v, "tests")?
        .as_array()
        .is_some_and(|tests| tests.iter().any(|t| !t["rerun"].is_null()))
        && (v["command"] != "test"
            || !member(v, "fact")?.is_null()
            || v["tests"]
                .as_array()
                .is_some_and(|tests| tests.iter().any(|t| t["rerun"].is_null()))
            || member(v, "hooks")?
                .as_array()
                .is_none_or(|hooks| !hooks.is_empty())
            || super::read::read_u32(member(v, "hooks_dropped")?)? != 0)
    {
        return Err(Error("rerun job cannot publish a fact or run hooks"));
    }
    let stress = member(v, "command")?.as_str() == Some("stress");
    if stress && !v["stress"].is_null() {
        let effective = &v["stress"]["effective_judge"];
        // Transcript playback resolves no judge, so its target has no check;
        // the source session makes the problem's own kind interactive.
        let fallback = if v["replay"].is_null() {
            "compare"
        } else {
            "interactive"
        };
        let kind = v["target"]["check"]["kind"].as_str().unwrap_or(fallback);
        if effective["kind"] != kind
            || effective["overrides_ignored"] != true
            || effective["groups_applicable"] != false
        {
            return Err(Error("invalid stress effective judge"));
        }
    }
    super::roles::read_roles(member(v, "roles")?, stress)?;
    for execution in member(v, "executions")?
        .as_array()
        .ok_or(Error("expected executions"))?
    {
        super::run::stage_role(
            super::read::read_stage(member(execution, "stage")?)?,
            &super::read::read_execution_role(member(execution, "role")?)?,
        )?;
    }
    for warning in member(v, "warnings")?
        .as_array()
        .ok_or(Error("expected warnings"))?
    {
        if matches!(
            warning.get("kind").and_then(Json::as_str),
            Some("judge_scratch" | "testlib_header")
        ) {
            super::roles::read_judge_warning(warning)?;
        }
    }
    if let Some(fingerprints) = v.get("fingerprints").filter(|v| !v.is_null()) {
        // §4.16 permits a null source only for a file-set target after
        // capture I/O failure; the tests fingerprint is always required.
        let files = v["target"]["kind"] == "files";
        for key in ["source", "tests", "judge"] {
            let value = member(fingerprints, key)?;
            if key == "tests" || (key == "source" && !files) || !value.is_null() {
                super::roles::read_hash(value)?;
            }
        }
    }
    let result = member(v, "result")?;
    let score = optional(member(result, "score")?, read_aggregate_score)?;
    let mut scoring = None;
    let mut interactive = None;
    if let Some(target) = v.get("target").filter(|v| !v.is_null()) {
        let check = member(target, "check")?;
        if !check.is_null() {
            let config = read_check_config(check)?;
            scoring = Some(config.scoring);
            interactive = config.interactive;
        }
        member(target, "io")?;
    }
    // Comparison groups have an aggregate but no per-test points (report §2.13).
    let pass_fail = scoring == Some(r::Scoring::PassFail);
    let compare_groups = scoring == Some(r::Scoring::Groups);
    let grouped = compare_groups
        || matches!(
            scoring,
            Some(r::Scoring::Points {
                aggregation: r::Aggregation::Groups,
                ..
            })
        );
    let test_job = v["command"] == "test"
        || (v["command"] == "submit_prep" && !v["submission"]["test_check"].is_null());
    let group_score = score.as_ref().and_then(r::AggregateScore::groups);
    if grouped && test_job && group_score.is_none() {
        return Err(Error("group scoring requires a grouped aggregate"));
    }
    if group_score.is_some() && !(grouped && test_job) {
        return Err(Error(
            "grouped aggregate requires group scoring on a test job",
        ));
    }
    if pass_fail && score.is_some() {
        return Err(Error("pass_fail report has an aggregate score"));
    }
    if let Some(groups) = score.as_ref().and_then(r::AggregateScore::groups) {
        let tests = member(v, "tests")?
            .as_array()
            .ok_or(Error("expected tests"))?;
        let indices: std::collections::BTreeSet<_> =
            groups.iter().flat_map(|g| &g.tests).copied().collect();
        if indices.len() != tests.len() || indices.iter().copied().ne(0..tests.len() as u32) {
            return Err(Error("group members do not partition selected tests"));
        }
        validate_group_evidence(
            score.as_ref().expect("grouped aggregate"),
            compare_groups,
            tests,
        )?;
    }
    for test in member(v, "tests")?
        .as_array()
        .ok_or(Error("expected tests"))?
    {
        if optional(member(test, "score")?, parsed::<r::Score>)?.is_some()
            && (pass_fail || compare_groups)
        {
            return Err(Error("pass_fail test has a score"));
        }
        optional(member(test, "check_override")?, read_override)?;
        optional(member(test, "validation")?, read_validation)?;
        let judges = member(test, "judges")?
            .as_array()
            .ok_or(Error("expected judges"))?;
        if judges.len() > 2 {
            return Err(Error("too many judges"));
        }
        for judge in judges {
            read_judge(judge)?;
        }
        let session = optional(member(test, "session")?, super::session::read_session)?;
        if let Some(rerun) = optional(member(test, "rerun")?, super::session::read_rerun)? {
            if interactive.is_none()
                || test["id"].as_str() != Some(rerun.of_test.as_str())
                || rerun.reproduced.is_some() != session.is_some()
            {
                return Err(Error("rerun does not match interactive test/session"));
            }
            let session_bytes = session
                .as_ref()
                .map(super::session::session)
                .transpose()?
                .map_or(0, |v| encode(&v).len());
            if session_bytes + encode(&super::session::rerun(&rerun)?).len() > 19 * 1024 {
                return Err(Error("session and rerun exceed sizing row"));
            }
        }
        let first = super::read::read_u32(member(member(test, "executions")?, "first")?)? as usize;
        let count = super::read::read_u32(member(member(test, "executions")?, "count")?)? as usize;
        let end = first
            .checked_add(count)
            .ok_or(Error("invalid test execution range"))?;
        let pair_skipped = member(v, "executions")?
            .as_array()
            .and_then(|executions| executions.get(first..end))
            .ok_or(Error("invalid test execution range"))?
            .iter()
            .filter(|e| matches!(e["stage"].as_str(), Some("run" | "interactor")))
            .collect::<Vec<_>>();
        let pair_skipped = pair_skipped.len() == 2
            && pair_skipped
                .iter()
                .all(|e| e["coverage"]["kind"] == "skipped");
        // Persistent membership validation above checks every null session:
        // unstarted members and preparation/validator failures have no I facts.
        let session_absent = pair_skipped
            || (interactive.as_ref().is_some_and(|c| c.persistent) && session.is_none());
        match (interactive.as_ref(), session.as_ref()) {
            (Some(config), Some(session))
                if config.checking == session.checking
                    && config.mode == session.mode
                    && config.persistent == session.persistent.is_some() => {}
            (None, None) => {}
            (Some(_), None) if session_absent => {}
            _ => {
                return Err(Error(
                    "session does not match target interactive configuration",
                ));
            }
        }
        if interactive.is_some() {
            super::schema::interactive_test_fields(
                true,
                !member(test, "check")?.is_null(),
                member(test, "diagnostic")?.as_bool() != Some(false),
            )?;
        }
        member(test, "output_file")?;
        if let Some(check) = test.get("check").filter(|v| {
            matches!(
                v.get("kind").and_then(Json::as_str),
                Some("rejected" | "scored" | "judge_failed")
            ) || (v.get("kind").and_then(Json::as_str) == Some("unchecked")
                && v.get("reason").and_then(Json::as_str) != Some("no_answer"))
        }) {
            read_judged_check(check)?;
        }
    }
    Ok(())
}

fn validate_group_evidence(score: &r::AggregateScore, compare: bool, tests: &[Json]) -> Result<()> {
    let groups = score.groups().expect("grouped aggregate");
    if tests.is_empty() != matches!(score, r::AggregateScore::NoTests { .. }) {
        return Err(Error("group aggregate does not match selected test count"));
    }
    let missing = tests
        .iter()
        .map(|test| -> Result<bool> {
            if compare {
                // Report §2.13: comparison fractions come from verdicts,
                // never from the (necessarily null) per-test score.
                Ok(!matches!(
                    member(test, "verdict")?["kind"].as_str(),
                    Some(
                        "passed"
                            | "wrong_answer"
                            | "output_rejected"
                            | "presentation_error"
                            | "wall_deadline"
                            | "cpu_time_limit"
                            | "session_limit"
                            | "idle"
                            | "output_budget"
                            | "memory_limit"
                            | "signal"
                            | "nonzero_exit"
                    )
                ))
            } else {
                Ok(optional(member(test, "score")?, parsed::<r::Score>)?.is_none())
            }
        })
        .collect::<Result<Vec<_>>>()?;
    if let r::AggregateScore::Incomplete { missing: count, .. } = score {
        if *count as usize != missing.iter().filter(|v| **v).count() {
            return Err(Error("aggregate missing count contradicts selected tests"));
        }
    }
    for group in groups {
        let incomplete = group.tests.iter().any(|&i| missing[i as usize])
            || group.requires.iter().any(|name| {
                groups.iter().any(|required| {
                    &required.name == name && required.state == r::GroupState::Incomplete
                })
            });
        // With partial selection an incomplete row may also describe a cut
        // group; the report does not contain its unselected catalog members.
        let must_match = incomplete || score.selection() == Some(r::GroupSelection::Complete);
        if must_match && (group.state == r::GroupState::Incomplete) != incomplete {
            return Err(Error("group state contradicts selected test evidence"));
        }
    }
    Ok(())
}

pub(super) fn read_override(v: &Json) -> Result<()> {
    match member(v, "kind")?.as_str() {
        Some("compare") => {
            super::read::validate_comparator(member(v, "compare")?)?;
        }
        Some("checker") => {
            ident(
                member(v, "name")?
                    .as_str()
                    .ok_or(Error("invalid checker name"))?,
            )?;
        }
        _ => return Err(Error("invalid check override")),
    }
    Ok(())
}

/// Pass references name plan slots, including skipped stages. They never name
/// admission ids and cannot escape their own test's contiguous execution range.
pub(super) fn validate_two_pass_report(v: &crate::jobs::engine::ReportData) -> Result<()> {
    use crate::jobs::engine::Role;
    let settings = v
        .details
        .target
        .as_ref()
        .and_then(|t| t.check.as_ref())
        .and_then(|c| c.run_twice.as_ref());
    if settings.is_some()
        && (v
            .details
            .problem
            .as_ref()
            .is_none_or(|p| p.kind != "run_twice")
            || v.details.target.as_ref().is_some_and(|t| t.io.is_some()))
    {
        return Err(Error("two-pass target does not match problem"));
    }
    if settings.is_none()
        && v.executions
            .iter()
            .any(|e| matches!(e.plan.role, Role::Pass { .. } | Role::Bridge { .. }))
    {
        return Err(Error("two-pass execution outside two-pass target"));
    }
    for test in &v.tests {
        if test.verdict.is_some()
            && settings.is_none()
            && v.details
                .problem
                .as_ref()
                .is_some_and(|p| p.kind == "run_twice")
        {
            return Err(Error("missing two-pass target settings"));
        }
        let Some(settings) = settings.filter(|_| test.verdict.is_some()) else {
            if test.passes.is_some() {
                return Err(Error("pass references outside two-pass judging"));
            }
            continue;
        };
        let passes = test
            .passes
            .as_ref()
            .ok_or(Error("missing pass references"))?;
        if test.session.is_some()
            || test.output_file.is_some()
            || test.check.as_ref().is_some_and(|c| c.diagnostic)
        {
            return Err(Error("two-pass test has incompatible evidence"));
        }
        let end = test
            .first_execution
            .checked_add(test.execution_count)
            .ok_or(Error("invalid two-pass range"))?;
        let checker = match test
            .frozen
            .settings
            .check
            .as_deref()
            .map(crate::config::parse_override)
            .transpose()
            .map_err(|_| Error("invalid check override"))?
        {
            Some(crate::config::CheckOverride::Checker(_)) => true,
            Some(crate::config::CheckOverride::Compare(_)) => false,
            None => v
                .details
                .target
                .as_ref()
                .and_then(|t| t.check.as_ref())
                .is_some_and(|c| c.kind == r::CheckMode::Checker),
        };
        if end as usize > v.executions.len()
            || Some(passes.run1)
                != test
                    .first_execution
                    .checked_add(u32::from(test.validation.is_some()))
            || Some(end) != passes.run2.checked_add(1 + u32::from(checker))
            || test.judges.len() != usize::from(settings.bridge) + usize::from(checker)
        {
            return Err(Error("invalid two-pass execution range"));
        }
        let reference = |index: u32, pass: Option<u32>| -> Result<()> {
            let execution = v
                .executions
                .get(index as usize)
                .ok_or(Error("invalid pass reference"))?;
            let role_matches = match (&execution.plan.role, pass) {
                (
                    Role::Pass {
                        test: id,
                        pass: actual,
                    },
                    Some(pass),
                ) => id == test.frozen.id.as_str() && *actual == pass,
                (Role::Bridge { test: id }, None) => id == test.frozen.id.as_str(),
                _ => false,
            };
            if index < test.first_execution
                || index >= end
                || execution.plan.index != index
                || !role_matches
            {
                return Err(Error("pass reference does not match execution"));
            }
            Ok(())
        };
        reference(passes.run1, Some(1))?;
        reference(passes.run2, Some(2))?;
        if settings.bridge != passes.bridge.is_some() || passes.run1 >= passes.run2 {
            return Err(Error("invalid two-pass bridge shape"));
        }
        if let Some(index) = passes.bridge {
            reference(index, None)?;
            if index != passes.run1 + 1
                || passes.run2 != index + 1
                || test
                    .judges
                    .first()
                    .is_none_or(|j| j.role != r::JudgeRole::Bridge || j.execution != index)
            {
                return Err(Error("bridge out of order"));
            }
        } else if passes.run2 != passes.run1 + 1 {
            return Err(Error("passes out of order"));
        }
        for judge in test.judges.iter().skip(usize::from(settings.bridge)) {
            let execution = v
                .executions
                .get(judge.execution as usize)
                .ok_or(Error("invalid final checker reference"))?;
            if judge.role != r::JudgeRole::Checker
                || judge.execution != passes.run2 + 1
                || !matches!(&execution.plan.role, Role::Checker { test: id } if id == test.frozen.id.as_str())
            {
                return Err(Error("final checker out of order"));
            }
        }
    }
    Ok(())
}

fn validate_two_pass(v: &Json) -> Result<()> {
    let settings = v
        .get("target")
        .and_then(|t| t.get("check"))
        .and_then(|c| c.get("run_twice"))
        .filter(|r| !r.is_null());
    if settings.is_some() && (v["problem"]["kind"] != "run_twice" || !v["target"]["io"].is_null()) {
        return Err(Error("two-pass target does not match problem"));
    }
    let Some(executions) = v.get("executions").and_then(Json::as_array) else {
        return Ok(());
    };
    for execution in executions {
        if settings.is_none()
            && (execution["role"].get("pass").is_some() || execution["role"]["kind"] == "bridge")
        {
            return Err(Error("two-pass execution outside two-pass target"));
        }
    }
    let Some(tests) = v.get("tests").and_then(Json::as_array) else {
        return Ok(());
    };
    for test in tests {
        let passes = member(test, "passes")?;
        if !test["verdict"].is_null() && settings.is_none() && v["problem"]["kind"] == "run_twice" {
            return Err(Error("missing two-pass target settings"));
        }
        if settings.is_none() || test["verdict"].is_null() {
            if !passes.is_null() {
                return Err(Error("pass references outside two-pass judging"));
            }
            continue;
        }
        if !test["solution"].is_null()
            || !test["session"].is_null()
            || !test["output_file"].is_null()
            || test["diagnostic"] == true
        {
            return Err(Error("two-pass test has incompatible evidence"));
        }
        let first = super::read::read_u32(member(&test["executions"], "first")?)?;
        let count = super::read::read_u32(member(&test["executions"], "count")?)?;
        let end = first
            .checked_add(count)
            .ok_or(Error("invalid two-pass range"))?;
        let reference = |key: &str, kind: &str, pass: Option<u64>| -> Result<u32> {
            let index = super::read::read_u32(member(passes, key)?)?;
            let execution = executions
                .get(index as usize)
                .ok_or(Error("invalid pass reference"))?;
            if index < first
                || index >= end
                || execution["index"].as_u64() != Some(u64::from(index))
                || execution["role"]["test"] != test["id"]
                || execution["role"]["kind"] != kind
                || execution["role"].get("pass").and_then(Json::as_u64) != pass
            {
                return Err(Error("pass reference does not match execution"));
            }
            Ok(index)
        };
        let run1 = reference("run1", "test", Some(1))?;
        let run2 = reference("run2", "test", Some(2))?;
        let checker = match test["check_override"]["kind"].as_str() {
            Some("checker") => true,
            Some("compare") => false,
            _ => v["target"]["check"]["kind"] == "checker",
        };
        if end as usize > executions.len()
            || run1 != first + u32::from(!test["validation"].is_null())
            || end != run2 + 1 + u32::from(checker)
        {
            return Err(Error("invalid two-pass execution range"));
        }
        if run1 >= run2 {
            return Err(Error("passes out of order"));
        }
        let bridge = if settings.expect("shape")["bridge"] == true {
            let index = reference("bridge", "bridge", None)?;
            if index != run1 + 1 || run2 != index + 1 {
                return Err(Error("bridge out of order"));
            }
            Some(index)
        } else {
            if !member(passes, "bridge")?.is_null() || run2 != run1 + 1 {
                return Err(Error("unexpected bridge"));
            }
            None
        };
        let judges = member(test, "judges")?
            .as_array()
            .ok_or(Error("invalid judges"))?;
        if judges.len() != usize::from(bridge.is_some()) + usize::from(checker) {
            return Err(Error("two-pass judges do not match effective checker"));
        }
        if let Some(index) = bridge {
            if judges.first().is_none_or(|judge| {
                judge["role"] != "bridge" || judge["execution"].as_u64() != Some(u64::from(index))
            }) {
                return Err(Error("bridge judge does not match pass references"));
            }
        }
        for judge in judges.iter().skip(usize::from(bridge.is_some())) {
            if judge["role"] != "checker"
                || judge["execution"].as_u64() != Some(u64::from(run2 + 1))
                || executions.get((run2 + 1) as usize).is_none_or(|e| {
                    e["role"]["kind"] != "checker" || e["role"]["test"] != test["id"]
                })
            {
                return Err(Error("final checker out of order"));
            }
        }
    }
    Ok(())
}
