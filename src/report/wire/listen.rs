//! Schema-1 Companion receipt summary; events use the same receipt rows.
use super::value::{Error, Result};
use crate::report::DocumentKind;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListenDocument {
    pub schema: u32,
    pub document: DocumentKind,
    pub platform: String,
    pub port: u16,
    pub cancelled: bool,
    pub problems: Vec<ListenProblem>,
    pub batches: Vec<ListenBatch>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListenProblem {
    pub identity: String,
    pub title: String,
    pub tests: usize,
    pub outcome: String,
    pub warnings: Vec<String>,
    pub batch: Option<ListenBatch>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListenBatch {
    pub id: String,
    pub received: usize,
    pub size: usize,
}
pub(super) fn validate(value: &ListenDocument) -> Result<()> {
    let batch_valid = |b: &ListenBatch| {
        !b.id.is_empty()
            && b.id.len() <= 128
            && (1..=10000).contains(&b.size)
            && b.received <= b.size
    };
    if value.schema != 1
        || value.document != DocumentKind::Listen
        || value.port == 0
        || !["unix", "windows"].contains(&value.platform.as_str())
        || value.batches.iter().any(|b| !batch_valid(b))
        || value.problems.iter().any(|p| {
            !crate::names::ProblemIdentity::parse(&p.identity)
                .is_ok_and(|id| id.to_string() == p.identity)
                || p.title.is_empty()
                || p.title.len() > 1024
                || p.tests > 64
                || !["committed", "unchanged", "failed"].contains(&p.outcome.as_str())
                || p.batch
                    .as_ref()
                    .is_some_and(|b| !batch_valid(b) || b.received == 0)
        })
    {
        return Err(Error("invalid listen document"));
    }
    let mut ids = std::collections::BTreeSet::new();
    if value.batches.iter().any(|b| !ids.insert(&b.id)) {
        return Err(Error("duplicate listen batch"));
    }
    Ok(())
}
pub fn encode_listen(value: &ListenDocument) -> Result<Vec<u8>> {
    validate(value)?;
    serde_json::to_vec(value).map_err(|_| Error("cannot encode listen"))
}

/// Non-job stream framing uses the same canonical field order as job streams.
pub(crate) fn encode_listen_header(platform: &str) -> Result<Vec<u8>> {
    #[derive(Serialize)]
    struct Header<'a> {
        schema: u32,
        document: DocumentKind,
        platform: &'a str,
        command: &'a str,
        cpf_version: &'a str,
        output: bool,
    }
    if !["unix", "windows"].contains(&platform) {
        return Err(Error("invalid listen platform"));
    }
    serde_json::to_vec(&Header {
        schema: 1,
        document: DocumentKind::EventStream,
        platform,
        command: "listen",
        cpf_version: env!("CARGO_PKG_VERSION"),
        output: false,
    })
    .map_err(|_| Error("cannot encode listen header"))
}
pub(crate) fn encode_listen_receipt(seq: usize, problem: &ListenProblem) -> Result<Vec<u8>> {
    #[derive(Serialize)]
    struct Receipt<'a> {
        event: &'a str,
        seq: usize,
        problem: &'a ListenProblem,
    }
    if seq == 0 {
        return Err(Error("invalid listen sequence"));
    }
    serde_json::to_vec(&Receipt {
        event: "problem_received",
        seq,
        problem,
    })
    .map_err(|_| Error("cannot encode listen receipt"))
}
pub(crate) fn encode_listen_final(report: &ListenDocument) -> Result<Vec<u8>> {
    #[derive(Serialize)]
    struct Final<'a> {
        event: &'a str,
        report: &'a ListenDocument,
    }
    validate(report)?;
    serde_json::to_vec(&Final {
        event: "report",
        report,
    })
    .map_err(|_| Error("cannot encode listen final"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn fixtures_roundtrip_and_reject_invalid_vectors() {
        let values: Vec<serde_json::Value> =
            serde_json::from_slice(include_bytes!("fixtures/listen_documents.json")).unwrap();
        let mut encoded = Vec::new();
        for value in &values {
            let bytes = serde_json::to_vec(value).unwrap();
            let doc = crate::report::wire::read::read_listen(&bytes).unwrap();
            assert_eq!(
                crate::report::wire::read::read_document_kind(&bytes).unwrap(),
                DocumentKind::Listen
            );
            let bytes = encode_listen(&doc).unwrap();
            encoded.push(serde_json::from_slice::<serde_json::Value>(&bytes).unwrap());
        }
        assert_eq!(encoded, values);
        let docs: Vec<ListenDocument> = values
            .iter()
            .map(|v| serde_json::from_value(v.clone()).unwrap())
            .collect();
        assert_eq!(
            serde_json::to_vec(&docs).unwrap(),
            include_bytes!("fixtures/listen_documents.json")
        );
        let stream = [
            encode_listen_header("unix").unwrap(),
            encode_listen_receipt(1, &docs[1].problems[0]).unwrap(),
            encode_listen_final(&docs[1]).unwrap(),
        ];
        let mut canonical = vec![b'['];
        for (n, line) in stream.iter().enumerate() {
            if n > 0 {
                canonical.push(b',');
            }
            canonical.extend_from_slice(line);
        }
        canonical.push(b']');
        // The fixture uses the neutral version 0.1.0; the header carries the crate's own.
        let expected = std::str::from_utf8(include_bytes!("fixtures/listen_events.json"))
            .unwrap()
            .replacen(
                r#""cpf_version":"0.1.0""#,
                &format!(r#""cpf_version":"{}""#, env!("CARGO_PKG_VERSION")),
                1,
            );
        assert_eq!(String::from_utf8(canonical).unwrap(), expected);
        for (field, bad) in [
            ("schema", json!(2)),
            ("document", json!("tabs")),
            ("platform", json!("linux")),
            ("port", json!(0)),
            ("port", json!(65536)),
            ("cancelled", json!(1)),
        ] {
            let mut value = values[1].clone();
            value[field] = bad;
            assert!(
                crate::report::wire::read::read_listen(&serde_json::to_vec(&value).unwrap())
                    .is_err()
            );
        }
        for (field, bad) in [
            ("identity", json!("bad")),
            ("tests", json!(65)),
            ("outcome", json!("refused")),
            ("batch", json!({"id":"round","size":3,"received":4})),
        ] {
            let mut value = values[1].clone();
            value["problems"][0][field] = bad;
            assert!(
                crate::report::wire::read::read_listen(&serde_json::to_vec(&value).unwrap())
                    .is_err()
            );
        }
        for field in ["port", "cancelled", "problems", "batches"] {
            let mut value = values[1].clone();
            value.as_object_mut().unwrap().remove(field);
            assert!(
                crate::report::wire::read::read_listen(&serde_json::to_vec(&value).unwrap())
                    .is_err()
            );
        }
    }
}
