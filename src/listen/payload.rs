//! Bounded, inert Competitive Companion data. Unknown fields are ignored.
use crate::{config::file_io, report::FileIo};
use serde::Deserialize;

pub(super) const MAX_TESTS: usize = 64;
const MAX_SAMPLE_SIDE: usize = 8 * 1024 * 1024;
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Payload {
    pub name: String,
    #[serde(default)]
    pub url: String,
    pub group: Option<String>,
    #[serde(default)]
    pub interactive: bool,
    pub memory_limit: Option<i64>,
    pub time_limit: Option<i64>,
    #[serde(default)]
    pub tests: Vec<Test>,
    pub input: Option<Input>,
    pub output: Option<Output>,
    pub test_type: Option<String>,
    pub batch: Option<Batch>,
}
#[derive(Debug, Deserialize)]
pub(super) struct Test {
    pub input: String,
    pub output: String,
}
#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
pub(super) enum Input {
    #[serde(rename = "stdin")]
    Stdin,
    #[serde(rename = "file")]
    File {
        #[serde(rename = "fileName")]
        file_name: String,
    },
    #[serde(rename = "regex")]
    Regex { pattern: String },
}
#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
pub(super) enum Output {
    #[serde(rename = "stdout")]
    Stdout,
    #[serde(rename = "file")]
    File {
        #[serde(rename = "fileName")]
        file_name: String,
    },
}
#[derive(Clone, Debug, Deserialize)]
pub(super) struct Batch {
    pub id: String,
    pub size: usize,
}

fn text(value: &str, max: usize) -> bool {
    value.len() <= max && !value.chars().any(char::is_control)
}
impl Payload {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let payload: Self =
            serde_json::from_slice(bytes).map_err(|_| "invalid Companion JSON".to_owned())?;
        if payload.name.trim().is_empty()
            || !text(&payload.name, 1024)
            || !text(&payload.url, 2048)
            || payload.group.as_ref().is_some_and(|s| !text(s, 1024))
            || payload.tests.len() > MAX_TESTS
            || payload
                .tests
                .iter()
                .any(|t| t.input.len() > MAX_SAMPLE_SIDE || t.output.len() > MAX_SAMPLE_SIDE)
            || payload
                .time_limit
                .is_some_and(|n| !(1..=9_007_199_254_740_992).contains(&n))
            || payload
                .memory_limit
                .is_some_and(|n| !(1..=9_007_199_254_740_992 / (1024 * 1024)).contains(&n))
            || payload
                .test_type
                .as_ref()
                .is_some_and(|s| !["single", "multiNumber"].contains(&s.as_str()))
            || payload.batch.as_ref().is_some_and(|b| {
                b.id.is_empty() || !text(&b.id, 128) || !(1..=10000).contains(&b.size)
            })
            || matches!(&payload.input, Some(Input::Regex { pattern }) if pattern.len() > 4096)
        {
            return Err("invalid Companion fields or test limits".into());
        }
        payload.io()?;
        Ok(payload)
    }
    pub fn io(&self) -> Result<Option<FileIo>, String> {
        let input = match &self.input {
            Some(Input::File { file_name }) => Some(file_name.as_str()),
            _ => None,
        };
        let output = match &self.output {
            Some(Output::File { file_name }) => Some(file_name.as_str()),
            _ => None,
        };
        let io = file_io::description(input, output)?;
        Ok(if matches!(self.input, Some(Input::Regex { .. })) {
            None
        } else {
            Some(io)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn defaults_unknown_fields_and_validation() {
        let p =
            Payload::parse(br#"{"name":"A", "languages":{"ignored":true},"unknown":1}"#).unwrap();
        assert!(p.tests.is_empty());
        assert!(p.io().unwrap().is_some());
        for value in [
            json!({}),
            json!({"name":""}),
            json!({"name":"A\nspoof"}),
            json!({"name":"A","memoryLimit":-1}),
            json!({"name":"A","timeLimit":0}),
            json!({"name":"A","interactive":"yes"}),
            json!({"name":"A","testType":"bad"}),
            json!({"name":"A","input":{"type":"file","fileName":"../x"}}),
            json!({"name":"A","input":{"type":"file","fileName":"CON"}}),
            json!({"name":"A","input":{"type":"file","fileName":"a"},"output":{"type":"file","fileName":"A"}}),
            json!({"name":"A","tests":vec![json!({"input":"","output":""});65]}),
            json!({"name":"A","batch":{"id":"b","size":0}}),
            json!({"name":"A","batch":{"id":"b","size":10001}}),
            json!({"name":"A","memoryLimit":i64::MAX}),
        ] {
            assert!(
                Payload::parse(&serde_json::to_vec(&value).unwrap()).is_err(),
                "{value}"
            );
        }
        assert!(Payload::parse(br#"{"name":"a","name":"b"}"#).is_err());
        assert!(
            Payload::parse(br#"{"name":"A","input":{"type":"regex","pattern":".*"}}"#)
                .unwrap()
                .io()
                .unwrap()
                .is_none()
        );
    }
    #[test]
    fn bounds_sample_sides_and_preserves_multi_number_bytes() {
        let huge = serde_json::json!({"name":"A","tests":[{"input":"x".repeat(MAX_SAMPLE_SIDE + 1),"output":""}]});
        assert!(Payload::parse(&serde_json::to_vec(&huge).unwrap()).is_err());
        let p = Payload::parse(br#"{"name":"A","testType":"multiNumber","tests":[{"input":"2\r\n1\r\n2","output":"3"}]}"#).unwrap();
        assert_eq!(p.tests[0].input.as_bytes(), b"2\r\n1\r\n2");
    }
}
