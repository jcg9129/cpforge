//! Read-only inspection via the public CLI; doctor and paths have no JSON mode.
use std::sync::atomic::AtomicBool;

use super::{
    details, documents as doc,
    runner::{self, Captured, ProcessRunner, Request},
};

#[derive(Debug, Default)]
pub struct Sections {
    pub capabilities: Vec<String>,
    pub toolchains: Vec<String>,
    pub limits: Vec<String>,
}
impl Sections {
    pub fn parse(bytes: &[u8]) -> Self {
        let mut sections = Self::default();
        for line in bytes.split(|b| *b == b'\n').filter(|line| !line.is_empty()) {
            let line = details::escape(line, false);
            if line.starts_with("limit ")
                || line.starts_with("cgroup ")
                || line.starts_with("sampled memory")
                || line.starts_with("address space")
            {
                sections.limits.push(line);
            } else if line.contains(": found ")
                || line.contains(": not found ")
                || line.contains(": deferred ")
                || line.contains(": not checkable ")
            {
                sections.toolchains.push(line);
            } else {
                sections.capabilities.push(line);
            }
        }
        sections
    }
}

pub fn config(bytes: &[u8]) -> doc::Result<Vec<String>> {
    if bytes.len() as u64 > details::CAP {
        return Err("Configuration exceeds 1 MiB display cap".into());
    }
    let value = crate::report::wire::read::read_json(bytes).map_err(|e| e.to_string())?;
    if let Some(error) = super::flows::refusal(&value)? {
        return Err(error);
    }
    doc::envelope(&value, "config_show")?;
    let config = doc::member(&value, "config")?;
    if !config.is_object() {
        return Err("expected configuration object".into());
    }
    let text = serde_json::to_string_pretty(config).map_err(|e| e.to_string())?;
    Ok(text.lines().map(doc::clean).collect())
}
fn capture(runner: &ProcessRunner, args: &[&str], stop: &AtomicBool) -> doc::Result<Captured> {
    runner::capture_until(
        runner,
        Request {
            problem: None,
            args: args.iter().map(|arg| (*arg).into()).collect(),
        },
        stop,
    )
}
pub fn load(runner: &ProcessRunner, stop: &AtomicBool) -> Vec<String> {
    let mut result = Vec::new();
    match capture(runner, &["doctor"], stop) {
        Ok(output) => {
            let sections = Sections::parse(&output.stdout);
            for (title, lines) in [
                ("Capabilities", sections.capabilities),
                ("Toolchains", sections.toolchains),
                ("Limits support", sections.limits),
            ] {
                result.push(format!("[{title}]"));
                if lines.is_empty() {
                    result.push("No entries reported".into());
                }
                result.extend(lines);
            }
            result.extend(super::flows::diagnostics(&output));
        }
        Err(error) => result.push(format!("Doctor: {error}")),
    }
    result.push("[Configuration files in effect]".into());
    match capture(runner, &["config", "paths"], stop) {
        Ok(output) => result.extend(super::flows::captured_lines(&output)),
        Err(error) => result.push(error),
    }
    result.push("[Effective configuration]".into());
    match capture(runner, &["config", "show", "--json"], stop) {
        Ok(output) => {
            if output.stdout_truncated {
                result.push("Configuration truncated at 1 MiB".into());
            } else {
                match config(&output.stdout) {
                    Ok(lines) => result.extend(lines),
                    Err(error) => result.push(format!("Configuration: {}", doc::clean(&error))),
                }
            }
            result.extend(super::flows::diagnostics(&output));
        }
        Err(error) => result.push(error),
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn config_documents_and_doctor_text_are_read_without_inventing_a_schema() {
        let fixtures = crate::report::wire::read::read_json(include_bytes!(
            "../report/wire/fixtures/config_show_documents.json"
        ))
        .unwrap();
        for value in fixtures.as_array().unwrap() {
            assert!(
                !config(&serde_json::to_vec(value).unwrap())
                    .unwrap()
                    .is_empty()
            );
        }
        assert!(
            config(br#"{"schema":2,"document":"config_show","platform":"unix","config":{}}"#)
                .is_err()
        );
        let sections = Sections::parse(b"supervisor: supported\nlanguages.cpp.build: found /bin/c++\nlimit AddressSpace: compiled=true\nmetric\x1b\xff\n");
        assert_eq!(sections.toolchains.len(), 1);
        assert_eq!(sections.limits.len(), 1);
        assert!(sections.capabilities[1].contains(r"\x1B\xFF"));
    }
}
