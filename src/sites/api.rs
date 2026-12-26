//! Shared policy and metadata helpers for the single-request public JSON APIs.
use super::{
    Document,
    adapter::{classify, collapse, fail},
    sample::canonical_text,
};
use crate::http::{Failure, dispatcher::Policy};
use reqwest::{Url, header::HeaderMap};
use serde_json::Value;

pub(crate) struct Request<'a> {
    pub url: &'a str,
    pub reference: &'a super::ProblemRef,
    pub login: &'static str,
}
impl Policy for Request<'_> {
    fn redirect(&self, target: &Url) -> Result<(), Failure> {
        if target.path().starts_with(self.login) {
            return Err(fail("auth_required", ""));
        }
        if target.as_str() == self.url {
            return Ok(());
        }
        if self.reference.identity.site().as_str() == "informatics" {
            // Validate within the API namespace; never follow to Moodle.
            let path = format!("/py/problem/{}/json", self.reference.identity.native());
            return if target.path().strip_suffix('/').unwrap_or(target.path()) == path {
                Ok(())
            } else {
                Err(fail("unrecognized", "redirect"))
            };
        }
        let mut page = target.clone();
        if self.reference.identity.site().as_str() == "codechef" {
            // Preserve the identity rule within the API namespace; robots
            // excludes every HTML statement URL, even for the same identity.
            let code = target
                .path()
                .strip_prefix("/api/contests/PRACTICE/problems/")
                .ok_or_else(|| fail("unrecognized", "redirect"))?;
            page.set_path(&format!("/problems/{code}"));
        } else if page.path().trim_end_matches('/') == "/ShowProblem.api" {
            page.set_path("/ShowProblem");
        }
        match super::resolve(page.as_str()) {
            Ok(super::Resolved::Problem(got)) if got.identity == self.reference.identity => Ok(()),
            _ => Err(fail("unrecognized", "redirect")),
        }
    }
    fn body(&self, _: u16, _: &HeaderMap, bytes: &[u8]) -> Result<(), Failure> {
        if serde_json::from_slice::<Value>(bytes).is_err() {
            if let Ok(doc) = Document::parse(bytes, None) {
                classify(&doc, &[("challenge", super::cses::markers::CHALLENGE)])?;
            }
        }
        Ok(())
    }
    fn failure(&self, error: Failure) -> Failure {
        if error.class == "network"
            && matches!(error.reason, "too_large_wire" | "too_large_decoded")
        {
            bad()
        } else {
            error
        }
    }
}
pub(crate) fn bad() -> Failure {
    fail("unrecognized", "markers")
}
pub(crate) fn document(bytes: &[u8]) -> Result<Value, Failure> {
    if bytes.len() > 8 * 1024 * 1024 {
        return Err(bad());
    }
    serde_json::from_slice(bytes).map_err(|_| bad())
}
pub(crate) fn title(text: &str, warnings: &mut Vec<String>) -> Option<String> {
    let text = collapse(text);
    if text.is_empty() || text.len() > 1024 {
        warnings.push("title_unparsed".into());
        None
    } else {
        Some(text)
    }
}
pub(crate) fn limits(
    time: Option<i64>,
    memory: Option<i64>,
    warn_memory: bool,
    warnings: &mut Vec<String>,
) {
    if time.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if warn_memory && memory.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
}
pub(crate) fn pair(input: &str, output: &str) -> Result<[Vec<u8>; 2], Failure> {
    Ok([
        canonical_text(input.as_bytes())?,
        canonical_text(output.as_bytes())?,
    ])
}
// Decimal strings are scaled exactly, then rounded half up to milliseconds;
// zero is kept so a caller can take a maximum before requiring a positive limit.
pub(crate) fn milliseconds(text: &str) -> Option<i64> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    if whole.is_empty()
        || (text.contains('.') && fraction.is_empty())
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let ms = whole.parse::<u128>().ok()?.checked_mul(1000)?;
    let mut digits = fraction.bytes().chain(std::iter::repeat(b'0'));
    let part = u128::from(digits.next()? - b'0') * 100
        + u128::from(digits.next()? - b'0') * 10
        + u128::from(digits.next()? - b'0');
    let rounded = ms
        .checked_add(part)?
        .checked_add(u128::from(digits.next()? >= b'5'))?;
    (rounded <= 1 << 53).then_some(rounded as i64)
}
/// A positive limit in seconds as milliseconds.
pub(crate) fn seconds(text: &str) -> Option<i64> {
    milliseconds(text).filter(|ms| *ms > 0)
}
pub(crate) fn number(value: &Value, scale: f64, round: bool) -> Option<i64> {
    let scaled = value.as_f64()? * scale;
    let n = if round { scaled.round() } else { scaled };
    (n.is_finite() && n > 0.0 && n <= (1u64 << 53) as f64 && n.fract() == 0.0).then_some(n as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimal_milliseconds_round_without_floating_point_or_overflow() {
        for (text, expected) in [
            ("1", Some(1000)),
            ("2.5", Some(2500)),
            // ZeroJudge spells JSON numbers this way; f64 scaling would give 500.
            ("0.5005", Some(501)),
            ("1.0", Some(1000)),
            ("0.1234999", Some(123)),
            ("0.1235", Some(124)),
            ("0.0005", Some(1)),
            ("0.0004", None),
            ("0", None),
            ("-1", None),
            ("1e3", None),
            ("1.", None),
            ("1.2.3", None),
            ("9007199254740.992", Some(1 << 53)),
            ("9007199254740.993", None),
            ("340282366920938463463374607431768211455", None),
        ] {
            assert_eq!(seconds(text), expected, "{text}");
        }
        assert_eq!(seconds(&Value::from(0.5005).to_string()), Some(501));
    }
}
