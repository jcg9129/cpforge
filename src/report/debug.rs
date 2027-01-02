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
            self.location.as_ref().map_or(String::new(), |s| format!(
                " at {}",
                s.trim_end_matches(':')
            ))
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
impl DebugReport {
    /// Advisory findings precede any comparison in both test and stress output.
    pub fn human_lines(&self, runtime_failure: impl Fn(&SanitizerFinding) -> bool) -> Vec<String> {
        let mut lines = vec![
            "debug build: time and memory limits are off, including judge limits (explicit profile limits still apply)"
                .into(),
        ];
        for finding in &self.findings {
            let prefix = if runtime_failure(finding) {
                "RE"
            } else {
                "sanitizer finding"
            };
            lines.push(format!("{prefix}  {}", finding.human()));
        }
        lines
    }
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
    let mut lines = prefix.lines();
    while let Some(line) = lines.next() {
        let line = line.trim();
        let candidate = if let Some((_, message)) = line.split_once("ERROR: AddressSanitizer: ") {
            Some((
                Sanitizer::AddressSanitizer,
                message
                    .split_whitespace()
                    .next()
                    .unwrap_or(message)
                    .to_owned(),
            ))
        } else if let Some((_, message)) = line.split_once("runtime error: ") {
            Some((Sanitizer::UndefinedBehaviorSanitizer, message.to_owned()))
        } else if let Some(message) = line.strip_prefix("Error: ") {
            // libstdc++ debug diagnostics have a header from its debug headers.
            if prefix.contains("/debug/") || prefix.contains("\\debug\\") {
                let mut message = message.to_owned();
                for continuation in lines.by_ref() {
                    let text = continuation.trim();
                    // GCC can wrap Error text without indentation. A blank
                    // line or a new block heading ends the diagnostic.
                    if text.is_empty()
                        || text.starts_with("Objects involved")
                        || text.starts_with("Error: ")
                        || text.ends_with(':')
                    {
                        break;
                    }
                    message.push(' ');
                    message.push_str(text);
                }
                Some((Sanitizer::Libstdcxx, message))
            } else {
                None
            }
        } else if line.to_ascii_lowercase().contains("assertion")
            && line.to_ascii_lowercase().contains("failed")
        {
            Some((Sanitizer::Libcxx, line.to_owned()))
        } else {
            None
        };
        if let Some((sanitizer, message)) = candidate {
            found = Some((sanitizer, bounded_text(&message)));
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
    fn libstdcxx_multiline_error_stops_before_the_next_block() {
        // Recorded from GCC 15 with -D_GLIBCXX_DEBUG (the wrap is unindented).
        let error = "/usr/include/c++/15/debug/vector:523:\n\
In function:\n\
    std::debug::vector<_Tp, _Allocator>::reference std::debug::vector<_Tp, \n\
    _Allocator>::operator[](size_type) [with _Tp = int; _Allocator = \n\
    std::allocator<int>; reference = int&; size_type = long unsigned int]\n\n\
Error: attempt to subscript container with out-of-bounds index 3, but \ncontainer only holds 1 elements.\n";
        for next_block in [
            "\nObjects involved in the operation:",
            "Objects involved in the operation:",
            "    Objects involved in the operation:",
            "In function:",
            "Error: another diagnostic",
        ] {
            let stderr = format!(
                "{error}{next_block}\n    sequence \"this\" @ 0x7ffc1234 {{\n      type = std::debug::vector<int>;\n    }}\n"
            );
            let finding = detect(stderr.as_bytes(), &[], 0).unwrap();
            assert_eq!(finding.sanitizer, Sanitizer::Libstdcxx);
            assert_eq!(
                finding.message,
                "attempt to subscript container with out-of-bounds index 3, but container only holds 1 elements."
            );
        }
    }

    #[test]
    fn libstdcxx_joined_message_keeps_the_utf8_byte_bound() {
        let stderr = format!(
            "/usr/include/c++/14/debug/vector:442:\nError: short\n    {}\n",
            "é".repeat(400)
        );
        let finding = detect(stderr.as_bytes(), &[], 0).unwrap();
        assert_eq!(finding.message.len(), 512);
        assert!(finding.message.starts_with("short éé"));
    }

    #[test]
    fn asan_keeps_the_kind_and_ubsan_keeps_one_line() {
        let asan = detect(
            b"==1==ERROR: AddressSanitizer: heap-buffer-overflow on address 0x1\n    stack detail\n",
            &[],
            0,
        ).unwrap();
        assert_eq!(asan.message, "heap-buffer-overflow");
        let ubsan = detect(
            b"main.cpp:3:15: runtime error: signed integer overflow: 2147483647 + 1\n    stack detail\n",
            &[],
            0,
        ).unwrap();
        assert_eq!(ubsan.message, "signed integer overflow: 2147483647 + 1");
    }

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
