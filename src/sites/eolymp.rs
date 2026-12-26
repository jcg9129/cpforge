//! Eolymp app-router Flight metadata and ordered raw sample assets.
use super::{
    Availability, Document, Fetched, Problem, ProblemRef,
    adapter::{Page, classify, collapse, fail, page},
};
use crate::{
    http::{Failure, cache::CachedDispatcher, dispatcher::Policy, permit::Host},
    supervisor::CancelToken,
};
use reqwest::{Url, header::HeaderMap};
use serde_json::Value;

const FLIGHT_CAP: usize = 8 << 20;

fn flight(doc: &Document) -> Result<String, Failure> {
    let mut flight = String::new();
    for script in doc.elements().filter(|e| e.is_tag("script")) {
        let text = script.text();
        let mut rest = text.trim();
        while let Some(argument) = rest.strip_prefix("self.__next_f.push(") {
            let mut stream = serde_json::Deserializer::from_str(argument).into_iter::<Value>();
            let value = stream
                .next()
                .and_then(Result::ok)
                .ok_or_else(|| fail("parser_failure", "metadata"))?;
            rest = argument[stream.byte_offset()..]
                .trim_start()
                .strip_prefix(')')
                .ok_or_else(|| fail("parser_failure", "metadata"))?
                .trim_start_matches(';')
                .trim_start();
            let array = value
                .as_array()
                .ok_or_else(|| fail("parser_failure", "metadata"))?;
            if array.first().and_then(Value::as_u64) == Some(1) {
                let chunk = array
                    .get(1)
                    .and_then(Value::as_str)
                    .ok_or_else(|| fail("parser_failure", "metadata"))?;
                if chunk.len() > FLIGHT_CAP - flight.len() {
                    return Err(fail("parser_failure", "metadata"));
                }
                flight.push_str(chunk);
            }
        }
    }
    Ok(flight)
}

/// Drop Flight text rows (`<hex id>:T<hex byte length>,<payload>`). Their payload
/// is raw text, not JSON, and may hold unbalanced quotes or braces; the next row
/// starts right after it. Every other row is kept up to its newline.
fn json_rows(flight: &str) -> Result<String, Failure> {
    let bad = || fail("parser_failure", "metadata");
    let bytes = flight.as_bytes();
    let mut out = String::with_capacity(flight.len());
    let mut i = 0;
    while i < bytes.len() {
        let line_end = bytes[i..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(bytes.len(), |p| i + p);
        let id_end = bytes[i..line_end]
            .iter()
            .position(|b| !b.is_ascii_hexdigit())
            .map(|p| i + p);
        if let Some(colon) =
            id_end.filter(|&c| c > i && bytes[c] == b':' && bytes.get(c + 1) == Some(&b'T'))
        {
            let start = colon + 2;
            let comma = bytes[start..line_end]
                .iter()
                .position(|&b| b == b',')
                .map(|p| start + p)
                .filter(|&c| c > start)
                .ok_or_else(bad)?;
            let length = usize::from_str_radix(&flight[start..comma], 16).map_err(|_| bad())?;
            let end = (comma + 1)
                .checked_add(length)
                .filter(|&end| end <= bytes.len() && flight.is_char_boundary(end))
                .ok_or_else(bad)?;
            i = end;
            continue;
        }
        out.push_str(flight.get(i..line_end).ok_or_else(bad)?);
        out.push('\n');
        i = line_end + 1;
    }
    Ok(out)
}

/// Scan string tokens and balanced braces, then parse only anchored objects.
/// Flight records need not together form one JSON value. Braces/anchors inside
/// JSON strings are never treated as structure; all located values use serde.
fn objects(text: &str) -> Result<[Value; 3], Failure> {
    let bytes = text.as_bytes();
    let mut stack: Vec<(usize, bool)> = Vec::new();
    let mut found: [Option<Value>; 3] = [None, None, None];
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => stack.push((i, false)),
            b'}' => {
                if let Some((start, true)) = stack.pop() {
                    let value: Value = serde_json::from_str(&text[start..=i])
                        .map_err(|_| fail("parser_failure", "metadata"))?;
                    let slot = match value["type"].as_str() {
                        Some("problem-constraints") => Some(1),
                        Some("problem-examples") => Some(2),
                        Some(_) if value.get("number").is_some() && value["title"].is_string() => {
                            Some(0)
                        }
                        _ => None,
                    };
                    if let Some(slot) = slot {
                        if found[slot].replace(value).is_some() {
                            return Err(fail("unrecognized", "markers"));
                        }
                    }
                }
            }
            b'"' => {
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                if i >= bytes.len() {
                    return Err(fail("parser_failure", "metadata"));
                }
                let mut next = i + 1;
                while next < bytes.len() && bytes[next].is_ascii_whitespace() {
                    next += 1;
                }
                if bytes.get(next) == Some(&b':') {
                    let key: String = serde_json::from_str(&text[start..=i])
                        .map_err(|_| fail("parser_failure", "metadata"))?;
                    let node_type = key == "type"
                        && serde_json::Deserializer::from_str(&text[next + 1..])
                            .into_iter::<String>()
                            .next()
                            .and_then(Result::ok)
                            .is_some_and(|kind| {
                                matches!(kind.as_str(), "problem-constraints" | "problem-examples")
                            });
                    if key == "number" || node_type {
                        if let Some((_, anchored)) = stack.last_mut() {
                            *anchored = true;
                        }
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    let [problem, constraints, examples] = found;
    let missing = || fail("unrecognized", "markers");
    Ok([
        problem.ok_or_else(missing)?,
        constraints.ok_or_else(missing)?,
        examples.ok_or_else(missing)?,
    ])
}

fn nodes(doc: &Document, native: &str) -> Result<[Value; 3], Failure> {
    classify(doc, &[("challenge", super::cses::markers::CHALLENGE)])?;
    let nodes = objects(&json_rows(&flight(doc)?)?)?;
    if nodes[0]["number"].as_u64() != native.parse::<u64>().ok() {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(nodes)
}

pub(crate) fn recognize(doc: &Document, native: &str) -> Result<(), Failure> {
    nodes(doc, native).map(|_| ())
}

fn limit(value: &Value) -> Option<i64> {
    let text = value.as_str()?;
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse::<i64>()
        .ok()
        .filter(|n| (1..=1 << 53).contains(n))
}

fn sample_ref(value: &Value) -> Result<String, Failure> {
    let bad = || fail("parser_failure", "pairing");
    let text = value.as_str().ok_or_else(bad)?;
    // Validate the literal spelling too: URL parsing normalizes dot segments,
    // empty userinfo and explicit default ports, none of which are asset refs.
    let path = text
        .strip_prefix("https://eolympusercontent.com/")
        .ok_or_else(bad)?;
    let valid = if let Some(name) = path
        .strip_prefix("files/")
        .and_then(|s| s.strip_suffix(".txt"))
    {
        !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    } else if let Some(name) = path.strip_prefix("objects/") {
        !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    } else {
        false
    };
    if !valid {
        return Err(bad());
    }
    Ok(text.into())
}

fn examples(value: &Value) -> Result<Vec<[String; 2]>, Failure> {
    let bad = || fail("parser_failure", "pairing");
    let children = value["children"]
        .as_array()
        .filter(|c| c.len() <= 20)
        .ok_or_else(bad)?;
    let mut pairs = Vec::new();
    for (i, child) in children.iter().enumerate() {
        if child["type"] != "problem-example-hint"
            || child["attr"]["index"].as_str() != Some((i + 1).to_string().as_str())
        {
            return Err(bad());
        }
        pairs.push([
            sample_ref(&child["attr"]["input-ref"])?,
            sample_ref(&child["attr"]["output-ref"])?,
        ]);
    }
    Ok(pairs)
}

/// Flight escapes a string that starts with `$` as `$$`; any other leading `$`
/// is a reference to another row, not the value itself.
fn flight_string(text: &str) -> Option<&str> {
    match text.strip_prefix('$') {
        Some(rest) if rest.starts_with('$') => Some(rest),
        Some(_) => None,
        None => Some(text),
    }
}

struct Sample<'a>(&'a str);
impl Policy for Sample<'_> {
    fn redirect(&self, url: &Url) -> Result<(), Failure> {
        if url.as_str() == self.0 {
            Ok(())
        } else {
            Err(fail("parser_failure", "pairing"))
        }
    }
    fn follows_redirects(&self) -> bool {
        false
    }
    fn body(&self, status: u16, _: &HeaderMap, _: &[u8]) -> Result<(), Failure> {
        if status == 200 {
            Ok(())
        } else {
            Err(fail("parser_failure", "pairing"))
        }
    }
    fn failure(&self, error: Failure) -> Failure {
        if error.http_status.is_some_and(|status| status != 200) {
            fail("parser_failure", "pairing")
        } else {
            error
        }
    }
}

pub(crate) async fn fetch(
    http: &mut CachedDispatcher,
    reference: &ProblemRef,
    cancel: &CancelToken,
) -> Result<Fetched<Box<Problem>>, Failure> {
    let (doc, provenance) = page(http, &Page::Problem(reference), cancel).await?;
    let [data, constraints, example_node] = nodes(&doc, reference.identity.native())?;
    if data["type"] != "PROGRAM" {
        return Err(fail("unsupported", "kind"));
    }
    let mut warnings = Vec::new();
    let title = flight_string(data["title"].as_str().unwrap_or(""))
        .map(collapse)
        .filter(|title| !title.is_empty() && title.len() <= 1024);
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    let time_ms = limit(&constraints["attr"]["cpu-limit-max"]);
    let memory_bytes = limit(&constraints["attr"]["memory-limit-max"]);
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    let pairs = examples(&example_node)?;
    if pairs.is_empty() {
        warnings.push("no_samples".into());
    }
    let mut samples = Vec::new();
    for pair in pairs {
        let mut bytes = [Vec::new(), Vec::new()];
        for (side, url) in pair.iter().enumerate() {
            let response = http
                .get(Host::EolympContent, url, &Sample(url), cancel)
                .await?;
            // Like Library Checker, raw files retain CR, trailing bytes, absent
            // final LF and empty sides; HTML sample normalization does not apply.
            bytes[side] = response.body;
        }
        samples.push(bytes);
    }
    let availability = Availability {
        title: title.is_some(),
        kind: true,
        time_ms: time_ms.is_some(),
        memory_bytes: memory_bytes.is_some(),
    };
    Ok(Fetched {
        parsed: Box::new(Problem {
            io: Some(crate::report::FileIo::default()),
            identity: reference.identity.to_string(),
            url: reference.url.clone(),
            title,
            kind: Some("batch".into()),
            time_ms,
            memory_bytes,
            samples,
            checker: None,
            attachment: None,
            fetched_at: provenance.fetched_at.clone(),
        }),
        provenance,
        warnings,
        availability,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(chunks: &[Value]) -> Document {
        let html = chunks
            .iter()
            .map(|value| format!("<script>self.__next_f.push({value})</script>"))
            .collect::<String>();
        Document::parse(html.as_bytes(), None).unwrap()
    }

    #[test]
    fn flight_chunk_types_order_json_escapes_and_cap() {
        let doc = document(&[
            serde_json::json!([0]),
            serde_json::json!([1, "a\n\"λ"]),
            serde_json::json!([2, "ignored"]),
            serde_json::json!([1, "}b"]),
        ]);
        assert_eq!(flight(&doc).unwrap(), "a\n\"λ}b");
        let doc = document(&[serde_json::json!([1, "x".repeat(FLIGHT_CAP)])]);
        assert_eq!(flight(&doc).unwrap().len(), FLIGHT_CAP);
        let doc = document(&[
            serde_json::json!([1, "x".repeat(FLIGHT_CAP)]),
            serde_json::json!([1, "!"]),
        ]);
        assert_eq!(flight(&doc).unwrap_err().class, "parser_failure");
    }

    #[test]
    fn balanced_json_objects_ignore_prose_anchors_and_allow_reordered_fields() {
        let text = concat!(
            "0:{\"title\":\"} \\\"number\\\":4 {\",\"type\":\"PROGRAM\",\"number\":73}\n",
            "1:{\"attr\":{}, \"type\" : \"problem-constraints\"}\n",
            "2:{\"children\":[],\"type\":\"problem-examples\"}\n"
        );
        let found = objects(text).unwrap();
        assert_eq!(found[0]["number"], 73);
        assert_eq!(found[1]["attr"], serde_json::json!({}));
        assert_eq!(
            objects(&format!("{text}{text}")).unwrap_err().class,
            "unrecognized"
        );
        assert_eq!(objects("{}").unwrap_err().reason, "markers");
        assert_eq!(
            objects("{\"number\":73, broken}").unwrap_err().class,
            "parser_failure"
        );
    }

    #[test]
    fn text_rows_are_skipped_and_flight_strings_unescaped() {
        let payload = "an \"unmatched quote { and \u{3bb}";
        let flight = format!(
            "5:T{:x},{payload}6:{{\"type\":\"problem-examples\",\"children\":[]}}\n",
            payload.len()
        );
        let rows = json_rows(&flight).unwrap();
        assert!(!rows.contains("unmatched"));
        assert!(rows.contains("problem-examples"));
        assert!(json_rows("5:T99,short").is_err());
        assert!(json_rows("5:T,x").is_err());
        assert_eq!(json_rows("0:[1]\n1:{}").unwrap(), "0:[1]\n1:{}\n");
        assert_eq!(flight_string("$$5 coins"), Some("$5 coins"));
        assert_eq!(flight_string("$a"), None);
        assert_eq!(flight_string("Two Digits"), Some("Two Digits"));
    }

    #[test]
    fn refs_limits_and_example_bounds_are_strict_and_refs_are_not_deduplicated() {
        for text in [
            "https://eolympusercontent.com/files/abc012.txt",
            "https://eolympusercontent.com/objects/0a9f",
        ] {
            assert_eq!(sample_ref(&Value::String(text.into())).unwrap(), text);
        }
        for text in [
            "https://eolympusercontent.com/files/a.txt?x",
            "https://eolympusercontent.com/objects/AB",
            "https://eolympusercontent.com/files/../files/a.txt",
            "https://eolympusercontent.com:443/files/a.txt",
        ] {
            assert!(sample_ref(&Value::String(text.into())).is_err());
        }
        for text in ["0", "", "+1", "1.0", " 1", "9007199254740993"] {
            assert!(limit(&Value::String(text.into())).is_none());
        }
        assert_eq!(
            limit(&Value::String("9007199254740992".into())),
            Some(1 << 53)
        );
        let children = (1..=21).map(|i| serde_json::json!({"type":"problem-example-hint", "attr": {
            "index": i.to_string(), "input-ref":"https://eolympusercontent.com/files/a.txt", "output-ref":"https://eolympusercontent.com/objects/a"}
        })).collect::<Vec<_>>();
        assert_eq!(
            examples(&serde_json::json!({"children": &children[..20]}))
                .unwrap()
                .len(),
            20
        );
        assert_eq!(
            examples(&serde_json::json!({"children": children}))
                .unwrap_err()
                .reason,
            "pairing"
        );
    }

    #[test]
    fn url_and_identity_bounds_and_host_normalization() {
        for n in ["1", "73", "9999999"] {
            for host in ["eolymp.com", "www.eolymp.com", "basecamp.eolymp.com"] {
                for prefix in ["", "/en", "/uk"] {
                    let super::super::Resolved::Problem(p) = super::super::resolve(&format!(
                        "http://{host}{prefix}/problems/{n}/?ignored#fragment"
                    ))
                    .unwrap() else {
                        panic!("problem")
                    };
                    assert_eq!(p.identity.to_string(), format!("eolymp:{n}"));
                    assert_eq!(p.url, format!("https://eolymp.com/problems/{n}"));
                    assert_eq!(p.identity.directory().as_str(), format!("eolymp-{n}"));
                }
            }
        }
        for path in [
            "/compete/1",
            "/signin",
            "/problems",
            "/users",
            "/problems/0",
            "/problems/01",
            "/problems/10000000",
            "/EN/problems/73",
        ] {
            assert_eq!(
                super::super::resolve(&format!("https://eolymp.com{path}"))
                    .unwrap_err()
                    .class,
                "unsupported"
            );
        }
    }
}
