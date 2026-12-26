//! Library Checker's public REST metadata and versioned public bucket.
use super::{
    Availability, Fetched, ProblemRef,
    adapter::{collapse, fail, provenance, quantity},
};
use crate::{
    http::{
        Failure,
        cache::CachedDispatcher,
        dispatcher::{Policy, Response},
        permit::Host,
    },
    storage::fetch::engine::ParsedProblem,
    supervisor::CancelToken,
};
use reqwest::{
    Url,
    header::{CONTENT_TYPE, HeaderMap},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const BUCKET: &str = "https://storage.googleapis.com/v2-prod-library-checker-data-public";
pub const CHECKER_HINT: &str = "checker.cpp downloaded (testlib). To use it, add to problem.toml:\n[check]\nkind = \"checker\"\nchecker = { sources = [\"checker.cpp\"], support_files = [\"testlib.h\"], language = \"cpp\", profile = \"testlib\" }\nand put your testlib.h next to it.";

struct Asset<'a> {
    url: &'a str,
    metadata: bool,
}
impl Policy for Asset<'_> {
    // Cache validation calls redirect too: accept only the exact original URL.
    fn redirect(&self, target: &Url) -> Result<(), Failure> {
        if target.as_str() == self.url {
            Ok(())
        } else {
            Err(Failure::network("redirect"))
        }
    }
    fn follows_redirects(&self) -> bool {
        false
    }
    fn body(&self, _: u16, headers: &HeaderMap, _: &[u8]) -> Result<(), Failure> {
        if self.metadata {
            for header in headers.get_all(CONTENT_TYPE).iter() {
                let kind = header
                    .to_str()
                    .map_err(|_| fail("parser_failure", "metadata"))?
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                if !(kind == "application/json"
                    || (kind.starts_with("application/") && kind.ends_with("+json"))
                    || kind.starts_with("text/"))
                {
                    return Err(fail("parser_failure", "metadata"));
                }
            }
        }
        Ok(())
    }
}
async fn get(
    http: &mut CachedDispatcher,
    host: Host,
    url: &str,
    metadata: bool,
    cancel: &CancelToken,
) -> Result<Response, Failure> {
    http.get(host, url, &Asset { url, metadata }, cancel).await
}
fn hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn json(bytes: &[u8], reason: &'static str) -> Result<serde_json::Map<String, Value>, Failure> {
    let value: Value = serde_json::from_slice(bytes).map_err(|_| fail("parser_failure", reason))?;
    value
        .as_object()
        .cloned()
        .ok_or_else(|| fail("parser_failure", reason))
}
struct Metadata {
    title: Option<String>,
    time_ms: Option<i64>,
    overall: String,
    testcases: String,
    warnings: Vec<String>,
}
fn metadata(bytes: &[u8]) -> Result<Metadata, Failure> {
    let object = json(bytes, "metadata")?;
    let bad = || fail("parser_failure", "metadata");
    let title = object
        .get("title")
        .and_then(Value::as_str)
        .ok_or_else(bad)?;
    let time = object
        .get("time_limit")
        .filter(|v| v.is_number())
        .ok_or_else(bad)?;
    let version = |key| {
        object
            .get(key)
            .and_then(Value::as_str)
            .filter(|v| hex(v))
            .map(str::to_owned)
            .ok_or_else(bad)
    };
    let overall = version("overall_version")?;
    let testcases = version("testcases_version")?;
    let mut warnings = Vec::new();
    let title = collapse(title);
    let title = if title.is_empty() || title.len() > 1024 {
        warnings.push("title_unparsed".into());
        None
    } else {
        Some(title)
    };
    let time_ms = quantity(&format!("{time} s"), &[("s", 1000)]);
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    Ok(Metadata {
        title,
        time_ms,
        overall,
        testcases,
        warnings,
    })
}
struct Example {
    digits: String,
    hashes: [String; 2],
}
fn examples(bytes: &[u8]) -> Result<Vec<Example>, Failure> {
    let object = json(bytes, "pairing")?;
    let bad = || fail("parser_failure", "pairing");
    let mut pairs = BTreeMap::<String, [Option<String>; 2]>::new();
    for (key, value) in object {
        let Some(stem) = key.strip_prefix("example_") else {
            continue;
        };
        let (digits, side) = if let Some(digits) = stem.strip_suffix(".in") {
            (digits, 0)
        } else if let Some(digits) = stem.strip_suffix(".out") {
            (digits, 1)
        } else {
            continue;
        };
        if digits.len() < 2 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        // Digests may use either case; compare them lowercased.
        let hash = value
            .as_str()
            .map(str::to_ascii_lowercase)
            .filter(|v| hex(v))
            .ok_or_else(bad)?;
        pairs.entry(digits.into()).or_default()[side] = Some(hash);
        if pairs.len() > 64 {
            return Err(bad());
        }
    }
    let mut result = Vec::new();
    for (digits, [input, answer]) in pairs {
        result.push(Example {
            digits,
            hashes: [input.ok_or_else(bad)?, answer.ok_or_else(bad)?],
        });
    }
    // Arbitrarily many leading zeroes are legal; compare decimal strings without overflow.
    result.sort_by(|a, b| {
        let x = a.digits.trim_start_matches('0');
        let y = b.digits.trim_start_matches('0');
        x.len()
            .cmp(&y.len())
            .then_with(|| x.cmp(y))
            .then_with(|| a.digits.cmp(&b.digits))
    });
    Ok(result)
}
pub(crate) async fn fetch(
    http: &mut CachedDispatcher,
    reference: &ProblemRef,
    cancel: &CancelToken,
) -> Result<Fetched<Box<ParsedProblem>>, Failure> {
    let name = reference.identity.native();
    let api = format!("https://v3.api.judge.yosupo.jp/problems/{name}");
    let response = get(http, Host::LibraryCheckerApi, &api, true, cancel).await?;
    let provenance = provenance(&api, &response)?;
    let data = metadata(&response.body)?;
    let mut warnings = data.warnings;
    let files = format!("{BUCKET}/v4/files/{name}/{}/{name}", data.overall);
    let hashes = get(
        http,
        Host::LibraryCheckerBucket,
        &format!("{files}/hash.json"),
        false,
        cancel,
    )
    .await?;
    let examples = examples(&hashes.body)?;
    if examples.is_empty() {
        warnings.push("no_samples".into());
    }
    let mut samples = Vec::new();
    for example in examples {
        let mut pair = [Vec::new(), Vec::new()];
        for (side, kind, ext) in [(0, "in", "in"), (1, "out", "out")] {
            let url = format!(
                "{BUCKET}/v4/examples/{name}/{}/{kind}/example_{}.{ext}",
                data.testcases, example.digits
            );
            let response = get(http, Host::LibraryCheckerBucket, &url, false, cancel)
                .await
                .map_err(|e| {
                    if e.class == "not_found" {
                        fail("parser_failure", "integrity")
                    } else {
                        e
                    }
                })?;
            if format!("{:x}", Sha256::digest(&response.body)) != example.hashes[side] {
                return Err(fail("parser_failure", "integrity"));
            }
            pair[side] = response.body;
        }
        samples.push(pair);
    }
    let checker = match get(
        http,
        Host::LibraryCheckerBucket,
        &format!("{files}/checker.cpp"),
        false,
        cancel,
    )
    .await
    {
        Ok(response)
            if response.body.len() <= 1 << 20 && std::str::from_utf8(&response.body).is_ok() =>
        {
            Some(response.body)
        }
        Ok(_) => {
            warnings.push("checker_unavailable".into());
            None
        }
        Err(e) if e.class == "not_found" => {
            warnings.push("checker_unavailable".into());
            None
        }
        Err(e) => return Err(e),
    };
    let availability = Availability {
        title: data.title.is_some(),
        kind: true,
        time_ms: data.time_ms.is_some(),
        memory_bytes: false,
    };
    Ok(Fetched {
        parsed: Box::new(ParsedProblem {
            io: Some(crate::report::FileIo::default()),
            identity: reference.identity.to_string(),
            url: reference.url.clone(),
            title: data.title,
            kind: Some("batch".into()),
            time_ms: data.time_ms,
            memory_bytes: None,
            samples,
            checker,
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
    #[test]
    fn grammar_and_urls() {
        for name in ["a".into(), "0_a".into(), "a".repeat(48)] {
            let super::super::Resolved::Problem(p) = super::super::resolve(&format!(
                "http://judge.yosupo.jp/problem/{name}/?query#fragment"
            ))
            .unwrap() else {
                panic!("problem")
            };
            assert_eq!(p.url, format!("https://judge.yosupo.jp/problem/{name}"));
            assert_eq!(
                p.identity.directory().as_str(),
                format!("librarychecker-{name}")
            );
        }
        for name in [
            "".into(),
            "_a".into(),
            "A".into(),
            "a-b".into(),
            "a".repeat(49),
        ] {
            assert!(
                super::super::resolve(&format!("https://judge.yosupo.jp/problem/{name}")).is_err()
            );
        }
        for path in ["/", "/problems", "/contest/a", "/problem/a/other"] {
            assert_eq!(
                super::super::resolve(&format!("https://judge.yosupo.jp{path}"))
                    .unwrap_err()
                    .class,
                "unsupported"
            );
        }
    }
    #[test]
    fn metadata_types_limits_and_versions() {
        let version = "a".repeat(64);
        let body = format!(
            r#"{{"title":" A  Sum ","time_limit":0.5,"overall_version":"{version}","testcases_version":"{version}"}}"#
        );
        let parsed = metadata(body.as_bytes()).unwrap();
        assert_eq!(parsed.title.as_deref(), Some("A Sum"));
        assert_eq!(parsed.time_ms, Some(500));
        assert!(parsed.warnings.is_empty());
        for invalid in [
            "{".into(),
            "{}".into(),
            body.replace(&version, "BAD"),
            body.replace("0.5", "\"0.5\""),
        ] {
            assert_eq!(
                metadata(invalid.as_bytes()).err().unwrap().reason,
                "metadata"
            );
        }
    }

    #[test]
    fn pairing_order_bounds_and_non_example_members() {
        let hash = "a".repeat(64);
        let mut object = serde_json::Map::new();
        for digits in ["09", "010", "02", "000001"] {
            for ext in ["in", "out"] {
                object.insert(
                    format!("example_{digits}.{ext}"),
                    Value::String(hash.clone()),
                );
            }
        }
        object.insert("random_00.in".into(), Value::Null);
        let encode = |object| serde_json::to_vec(&Value::Object(object)).unwrap();
        let parsed = examples(&encode(object.clone())).unwrap();
        assert_eq!(
            parsed.iter().map(|e| e.digits.as_str()).collect::<Vec<_>>(),
            ["000001", "02", "09", "010"]
        );
        object.remove("example_09.out");
        assert_eq!(examples(&encode(object)).err().unwrap().reason, "pairing");
        let mut object = serde_json::Map::new();
        for i in 0..65 {
            if i == 64 {
                assert_eq!(examples(&encode(object.clone())).unwrap().len(), 64);
            }
            for ext in ["in", "out"] {
                object.insert(format!("example_{i:02}.{ext}"), Value::String(hash.clone()));
            }
        }
        assert_eq!(examples(&encode(object)).err().unwrap().reason, "pairing");
    }
}
