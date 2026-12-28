//! Bounded, advisory diagnostics. Findings never participate in verdict derivation.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sanitizer {
    AddressSanitizer,
    UndefinedBehaviorSanitizer,
    Libstdcxx,
    Libcxx,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanitizerFinding {
    pub execution: Option<u32>,
    pub iteration: Option<String>,
    pub sanitizer: Sanitizer,
    pub message: String,
    pub location: Option<String>,
}
impl SanitizerFinding {
    pub fn human(&self) -> String {
        let tool = match self.sanitizer {
            Sanitizer::AddressSanitizer => "AddressSanitizer",
            Sanitizer::UndefinedBehaviorSanitizer => "UBSan",
            Sanitizer::Libstdcxx => "libstdc++ debug",
            Sanitizer::Libcxx => "libc++ hardening",
        };
        format!(
            "{} ({tool}){}",
            self.message,
            self.location
                .as_ref()
                .map_or(String::new(), |s| format!(" at {s}"))
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DebugReport {
    pub unapplied_inherited_limits: Vec<String>,
    pub safety_deadline: bool,
    pub findings: Vec<SanitizerFinding>,
    pub findings_dropped: u32,
}
impl From<crate::config::DebugRun> for DebugReport {
    fn from(value: crate::config::DebugRun) -> Self {
        Self {
            unapplied_inherited_limits: value.unapplied_inherited_limits,
            safety_deadline: value.safety_deadline,
            findings: Vec::new(),
            findings_dropped: 0,
        }
    }
}

fn bounded_text(text: &str) -> String {
    let mut result = String::new();
    for c in text.chars().filter(|c| !c.is_control()) {
        if result.len() + c.len_utf8() > 512 {
            break;
        }
        result.push(c);
    }
    result
}

pub fn detect(stderr: &[u8], sources: &[String], execution: u32) -> Option<SanitizerFinding> {
    let prefix = String::from_utf8_lossy(&stderr[..stderr.len().min(64 * 1024)]);
    let mut found = None;
    for line in prefix.lines() {
        let line = line.trim();
        let candidate = if let Some((_, message)) = line.split_once("ERROR: AddressSanitizer: ") {
            Some((
                Sanitizer::AddressSanitizer,
                message.split_whitespace().next().unwrap_or(message),
            ))
        } else if let Some((_, message)) = line.split_once("runtime error: ") {
            Some((Sanitizer::UndefinedBehaviorSanitizer, message))
        } else if let Some(message) = line.strip_prefix("Error: ") {
            // libstdc++ debug diagnostics have a header from its debug headers.
            (prefix.contains("/debug/") || prefix.contains("\\debug\\"))
                .then_some((Sanitizer::Libstdcxx, message))
        } else if line.to_ascii_lowercase().contains("assertion")
            && line.to_ascii_lowercase().contains("failed")
        {
            Some((Sanitizer::Libcxx, line))
        } else {
            None
        };
        if let Some((sanitizer, message)) = candidate {
            found = Some((sanitizer, bounded_text(message)));
            break;
        }
    }
    let (sanitizer, message) = found?;
    // Match a captured source path followed by a line number, never a library header.
    let location = prefix.lines().find_map(|line| {
        sources.iter().find_map(|source| {
            let basename = std::path::Path::new(source).file_name()?.to_str()?;
            // The basename must start a path component: `domain.cpp:42` is
            // not `main.cpp:42`.
            let needle = format!("{basename}:");
            let start = line.match_indices(&needle).map(|(i, _)| i).find(|&i| {
                line[..i]
                    .chars()
                    .next_back()
                    .is_none_or(|c| matches!(c, '/' | '\\' | '(' | '\'' | '"') || c.is_whitespace())
            })?;
            let tail = &line[start..];
            let end = tail
                .find(|c: char| c.is_whitespace() || c == ')')
                .unwrap_or(tail.len());
            let location = &tail[..end];
            location
                .strip_prefix(basename)?
                .strip_prefix(':')?
                .chars()
                .next()?
                .is_ascii_digit()
                .then(|| bounded_text(location))
        })
    });
    Some(SanitizerFinding {
        execution: Some(execution),
        iteration: None,
        sanitizer,
        message,
        location,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn location_requires_a_whole_path_component() {
        let stderr = "==1==ERROR: AddressSanitizer: heap-buffer-overflow on address 0x1\n    #0 0x1 in f /w/src/domain.cpp:42:5\n    #1 0x2 in main /w/src/main.cpp:7:3\n";
        let finding = detect(stderr.as_bytes(), &["main.cpp".to_owned()], 1).unwrap();
        assert_eq!(finding.location.as_deref(), Some("main.cpp:7:3"));
    }
    #[test]
    fn recorded_diagnostics() {
        let samples = [
            (
                "==1==ERROR: AddressSanitizer: heap-buffer-overflow on address 0x1\n #0 main /tmp/main.cpp:8:2",
                Sanitizer::AddressSanitizer,
            ),
            (
                "main.cpp:3:15: runtime error: signed integer overflow: 2147483647 + 1",
                Sanitizer::UndefinedBehaviorSanitizer,
            ),
            (
                "/usr/include/c++/14/debug/vector:450:\nError: attempt to subscript container with out-of-bounds index 4,",
                Sanitizer::Libstdcxx,
            ),
            (
                "/include/c++/v1/vector: assertion __n < size() failed: vector[] index out of bounds",
                Sanitizer::Libcxx,
            ),
        ];
        for (sample, expected) in &samples {
            let finding = detect(sample.as_bytes(), &["main.cpp".into()], 7).unwrap();
            assert_eq!(&finding.sanitizer, expected);
            assert_eq!(finding.execution, Some(7));
        }
        assert_eq!(
            detect(samples[0].0.as_bytes(), &["main.cpp".into()], 0)
                .unwrap()
                .location
                .as_deref(),
            Some("main.cpp:8:2")
        );
        assert!(detect(b"ordinary stderr\nError: wrong input", &[], 0).is_none());
        let mut bounded = vec![b' '; 65536];
        bounded.extend_from_slice(samples[0].0.as_bytes());
        assert!(detect(&bounded, &[], 0).is_none());
    }
}
