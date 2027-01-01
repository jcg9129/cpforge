//! Bounded, lazy retained-file reads and terminal-safe diff presentation.
use std::io::Read;
use std::path::{Component, Path};

use super::documents::Test;
use serde_json::Value;

pub const CAP: u64 = 1024 * 1024;
pub const TABS: [&str; 4] = ["Diff", "Input", "Stderr", "Checker"];

#[derive(Debug, Default)]
pub struct Capture {
    pub lines: Vec<Vec<u8>>,
    pub more: u64,
    pub retained: bool,
}
impl Capture {
    pub fn read(job: &Path, relative: Option<&Path>) -> Self {
        let Some(relative) = relative else {
            return Self::default();
        };
        // Only contract-relative normal components; never escape a retained job.
        if relative
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
        {
            return Self::default();
        }
        let mut path = job.to_owned();
        for component in relative.components() {
            path.push(component);
        }
        let Ok(file) = crate::tests_store::open_regular(&path) else {
            return Self::default();
        };
        let Ok(metadata) = file.metadata() else {
            return Self::default();
        };
        let mut bytes = Vec::new();
        if file.take(CAP).read_to_end(&mut bytes).is_err() {
            return Self::default();
        }
        let more = metadata.len().saturating_sub(bytes.len() as u64);
        Self::bytes(&bytes, more)
    }
    pub fn bytes(bytes: &[u8], more: u64) -> Self {
        let lines = bytes
            .split_inclusive(|b| *b == b'\n')
            .map(<[u8]>::to_vec)
            .collect();
        Self {
            lines,
            more,
            retained: true,
        }
    }
    pub fn notice(&self) -> String {
        if !self.retained {
            "not retained".into()
        } else if self.more > 0 {
            format!("... {} more", crate::human::size(self.more))
        } else {
            String::new()
        }
    }
}

/// Render controls and invalid UTF-8 as individual hexadecimal bytes. Captures
/// retain LF on each row so newline-only differences remain visible.
pub fn escape(bytes: &[u8], whitespace: bool) -> String {
    escape_with_glyphs(bytes, whitespace, super::theme::Glyphs::UNICODE)
}
pub fn escape_with_glyphs(bytes: &[u8], whitespace: bool, glyphs: super::theme::Glyphs) -> String {
    use std::fmt::Write;
    let mut result = String::new();
    let mut remaining = bytes;
    while !remaining.is_empty() {
        let valid = match std::str::from_utf8(remaining) {
            Ok(s) => s,
            Err(e) => std::str::from_utf8(&remaining[..e.valid_up_to()]).unwrap_or(""),
        };
        for c in valid.chars() {
            if c.is_control() {
                let mut encoded = [0; 4];
                for b in c.encode_utf8(&mut encoded).bytes() {
                    let _ = write!(result, "\\x{b:02X}");
                }
            } else if c == ' ' && whitespace {
                result.push(glyphs.whitespace);
            } else {
                result.push(c);
            }
        }
        remaining = &remaining[valid.len()..];
        if let Some((&b, rest)) = remaining.split_first() {
            let _ = write!(result, "\\x{b:02X}");
            remaining = rest;
        }
    }
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub expected: Option<usize>,
    pub received: Option<usize>,
}
#[derive(Debug, Default)]
pub struct Detail {
    pub expected: Capture,
    pub received: Capture,
    pub rows: Vec<Row>,
    pub focus: usize,
}
impl Detail {
    /// The second item identifies the received half of a unified substitution.
    pub fn display_rows(&self, unified: bool) -> impl Iterator<Item = (usize, bool)> + '_ {
        self.rows.iter().enumerate().flat_map(move |(i, row)| {
            if !unified {
                return [Some((i, false)), None].into_iter().flatten();
            }
            let a = row.expected.and_then(|n| self.expected.lines.get(n));
            let b = row.received.and_then(|n| self.received.lines.get(n));
            [
                row.expected.map(|_| (i, false)),
                (a != b && row.received.is_some()).then_some((i, true)),
            ]
            .into_iter()
            .flatten()
        })
    }
    pub fn display_offset(&self, row: usize, unified: bool) -> usize {
        self.display_rows(unified)
            .take_while(|(i, _)| *i < row)
            .count()
    }
    pub fn difference_column(&self, diag: &Value, whitespace: bool) -> Option<usize> {
        for (side, capture) in [("a", &self.expected), ("o", &self.received)] {
            let Some(index) = location(diag, side, &capture.lines) else {
                continue;
            };
            let Some(line) = capture.lines.get(index) else {
                continue;
            };
            let Some(column) = number(&diag[side]["col"])
                .or_else(|| number(&diag["first_extra"]["col"]))
                .or_else(|| number(&diag["col"]))
                .map(|column| column.saturating_sub(1))
                .or_else(|| {
                    // Byte-mismatch diagnostics carry an absolute offset only.
                    let offset =
                        number(&diag[side]["offset"]).or_else(|| number(&diag["offset"]))?;
                    let start: usize = capture.lines[..index].iter().map(Vec::len).sum();
                    Some(offset.saturating_sub(start))
                })
            else {
                continue;
            };
            // Diagnostic columns count bytes from one. Escaping controls or
            // displaying wide Unicode characters changes their screen position.
            let prefix = &line[..column.min(line.len())];
            return Some(ratatui::text::Span::raw(escape(prefix, whitespace)).width());
        }
        None
    }
    pub fn load(job: &Path, test: &Test, tab: usize) -> Self {
        let mut detail = Self::default();
        match tab {
            0 => {
                // S §6.1 and §7 define the frozen input/answer names. Captures
                // use the report's stream.file, never the execution index.
                let answer = Path::new("inputs").join(format!("{}.ans", test.id));
                detail.expected = Capture::read(job, Some(&answer));
                detail.received = Capture::read(job, test.stdout.as_deref());
                detail.rows = align(&detail.expected.lines, &detail.received.lines);
                let expected = location(&test.first_difference, "a", &detail.expected.lines);
                let received = location(&test.first_difference, "o", &detail.received.lines);
                detail.focus = detail
                    .rows
                    .iter()
                    .position(|row| {
                        expected.is_some_and(|n| row.expected == Some(n))
                            || received.is_some_and(|n| row.received == Some(n))
                    })
                    .or_else(|| {
                        detail.rows.iter().position(|row| {
                            row.expected.and_then(|i| detail.expected.lines.get(i))
                                != row.received.and_then(|i| detail.received.lines.get(i))
                        })
                    })
                    .unwrap_or(0);
            }
            1 => {
                let input = Path::new("inputs").join(format!("{}.in", test.id));
                detail.expected = Capture::read(job, Some(&input));
            }
            2 => detail.expected = Capture::read(job, test.stderr.as_deref()),
            _ if !test.message.is_empty() => {
                detail.expected = Capture::bytes(test.message.as_bytes(), 0)
            }
            _ => {}
        }
        detail
    }
}

fn number(v: &Value) -> Option<usize> {
    v.as_u64()
        .or_else(|| v.as_str()?.parse().ok())
        .and_then(|n| usize::try_from(n).ok())
}
fn location(diag: &Value, side: &str, lines: &[Vec<u8>]) -> Option<usize> {
    let extra_side = match (number(&diag["a"]), number(&diag["o"])) {
        (Some(a), Some(o)) => {
            if a > o {
                "a"
            } else {
                "o"
            }
        }
        _ => "",
    };
    if side == extra_side {
        if let Some(line) = number(&diag["first_extra"]["line"]) {
            return Some(line.saturating_sub(1));
        }
    }
    if let Some(line) = number(&diag[side]["line"]).or_else(|| number(&diag["line"])) {
        return Some(line.saturating_sub(1));
    }
    let offset = number(&diag[side]["offset"]).or_else(|| number(&diag["offset"]))?;
    let mut start = 0;
    for (i, line) in lines.iter().enumerate() {
        if offset < start + line.len() {
            return Some(i);
        }
        start += line.len();
    }
    Some(lines.len().saturating_sub(1))
}

/// Bounded lookahead aligns insertions/deletions without quadratic work on a
/// megabyte of short lines. Unmatched spans are paired as substitutions.
pub fn align(a: &[Vec<u8>], b: &[Vec<u8>]) -> Vec<Row> {
    let (mut i, mut j) = (0, 0);
    let mut rows = Vec::new();
    while i < a.len() || j < b.len() {
        if i == a.len() {
            rows.push(Row {
                expected: None,
                received: Some(j),
            });
            j += 1;
        } else if j == b.len() {
            rows.push(Row {
                expected: Some(i),
                received: None,
            });
            i += 1;
        } else if a[i] == b[j] {
            rows.push(Row {
                expected: Some(i),
                received: Some(j),
            });
            i += 1;
            j += 1;
        } else {
            let next_a = a.iter().skip(i + 1).take(32).position(|line| *line == b[j]);
            let next_b = b.iter().skip(j + 1).take(32).position(|line| *line == a[i]);
            if next_a.is_some() && (next_b.is_none() || next_a <= next_b) {
                rows.push(Row {
                    expected: Some(i),
                    received: None,
                });
                i += 1;
            } else if next_b.is_some() {
                rows.push(Row {
                    expected: None,
                    received: Some(j),
                });
                j += 1;
            } else {
                rows.push(Row {
                    expected: Some(i),
                    received: Some(j),
                });
                i += 1;
                j += 1;
            }
        }
    }
    rows
}

/// Highlight changed tokens on the focused row only; preserve whitespace.
pub fn tokens(
    bytes: &[u8],
    other: &[u8],
    visible: bool,
    glyphs: super::theme::Glyphs,
) -> Vec<(String, bool)> {
    let split = |bytes: &[u8]| {
        let mut chunks = Vec::new();
        let mut start = 0;
        for i in 1..bytes.len() {
            if bytes[i].is_ascii_whitespace() != bytes[i - 1].is_ascii_whitespace() {
                chunks.push(&bytes[start..i]);
                start = i;
            }
        }
        if start < bytes.len() {
            chunks.push(&bytes[start..]);
        }
        chunks.into_iter().map(<[u8]>::to_vec).collect::<Vec<_>>()
    };
    let other = split(other);
    split(bytes)
        .iter()
        .enumerate()
        .map(|(i, part)| {
            (
                escape_with_glyphs(part, visible, glyphs),
                other.get(i) != Some(part),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diagnostic_columns_use_display_cells_and_byte_offsets_use_their_line() {
        let mut detail = Detail {
            expected: Capture::bytes("\t界 word".as_bytes(), 0),
            received: Capture::bytes("\t界 ward".as_bytes(), 0),
            ..Detail::default()
        };
        let diag = serde_json::json!({"kind":"token_mismatch", "index":"2", "a":{"line":"1", "offset":"5", "col":"6", "excerpt":"word", "truncated":false}, "o":{"line":"1", "offset":"5", "col":"6", "excerpt":"ward", "truncated":false}});
        assert_eq!(detail.difference_column(&diag, false), Some(7));
        assert_eq!(detail.difference_column(&diag, true), Some(7));
        detail.expected = Capture::bytes(b"first\nxxxxxxxxE", 0);
        detail.received = Capture::bytes(b"first\nxxxxxxxxR", 0);
        let diag = serde_json::json!({"kind":"byte_mismatch", "offset":"14", "a":69, "o":82});
        assert_eq!(detail.difference_column(&diag, false), Some(8));
        detail.expected = Capture::bytes("\t界 word".as_bytes(), 0);
        detail.received = Capture::bytes("\t界".as_bytes(), 0);
        let diag = serde_json::json!({"kind":"count_mismatch", "unit":"tokens", "a":"2", "o":"1", "first_extra":{"line":"1", "offset":"5", "col":"6", "excerpt":"word", "truncated":false}});
        assert_eq!(detail.difference_column(&diag, false), Some(7));
    }

    #[test]
    fn frozen_files_report_capture_paths_and_diag_determine_the_detail() {
        let root = std::env::current_dir()
            .unwrap()
            .join(format!(".ui-detail-{}", std::process::id()));
        std::fs::create_dir_all(root.join("inputs")).unwrap();
        std::fs::create_dir_all(root.join("r00003").join("out")).unwrap();
        std::fs::write(
            root.join("inputs").join("a.ans"),
            b"same \nshared\nexpected\n",
        )
        .unwrap();
        std::fs::write(root.join("inputs").join("a.in"), b"input\x00\xff\n").unwrap();
        std::fs::write(
            root.join("r00003").join("out").join("stdout"),
            b"same\nshared\nwrong\n",
        )
        .unwrap();
        std::fs::write(
            root.join("r00003").join("out").join("stderr"),
            b"solution diagnostic\x1b",
        )
        .unwrap();
        let value = crate::report::wire::read::read_json(include_bytes!(
            "../report/wire/fixtures/passing.json"
        ))
        .unwrap();
        let mut report = super::super::documents::Report::parse(&value).unwrap();
        let test = &mut report.tests[0];
        test.stdout = Some(Path::new("r00003").join("out").join("stdout"));
        test.stderr = Some(Path::new("r00003").join("out").join("stderr"));
        test.first_difference = serde_json::json!({"kind":"token_mismatch", "index":"3", "a":{"line":"3", "offset":"13", "col":"1", "excerpt":"expected", "truncated":false}, "o":{"line":"3", "offset":"12", "col":"1", "excerpt":"wrong", "truncated":false}});
        // The supplied diagnostic is authoritative even if a raw byte diff is earlier.
        let detail = Detail::load(&root, test, 0);
        assert_eq!(detail.focus, 2);
        assert_eq!(detail.received.lines[2], b"wrong\n");
        assert_eq!(
            escape(&Detail::load(&root, test, 1).expected.lines[0], false),
            "input\\x00\\xFF\\x0A"
        );
        assert_eq!(
            escape(&Detail::load(&root, test, 2).expected.lines[0], false),
            "solution diagnostic\\x1B"
        );
        std::fs::remove_file(root.join("r00003").join("out").join("stdout")).unwrap();
        assert_eq!(
            Detail::load(&root, test, 0).received.notice(),
            "not retained"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn newline_differences_and_count_diagnostics_keep_original_positions() {
        let a = Capture::bytes(b"a\n", 0);
        let b = Capture::bytes(b"a", 0);
        assert_ne!(a.lines, b.lines);
        assert_eq!(escape(&a.lines[0], false), "a\\x0A");
        let diag = serde_json::json!({"kind":"count_mismatch", "unit":"tokens", "a":"3", "o":"2", "first_extra":{"offset":"4", "line":"2", "col":"1", "excerpt":"c", "truncated":false}});
        assert_eq!(
            location(&diag, "a", &Capture::bytes(b"a b\nc", 0).lines),
            Some(1)
        );
        assert_eq!(location(&diag, "o", &b.lines), None);
    }

    #[test]
    fn aligns_insertions_and_diagnostic_original_positions() {
        let lines = |s: &str| Capture::bytes(s.as_bytes(), 0).lines;
        let a = lines("same\nanswer\nlast");
        let b = lines("same\nextra\nwrong\nlast");
        assert_eq!(
            align(&a, &b),
            vec![
                Row {
                    expected: Some(0),
                    received: Some(0)
                },
                Row {
                    expected: Some(1),
                    received: Some(1)
                },
                Row {
                    expected: None,
                    received: Some(2)
                },
                Row {
                    expected: Some(2),
                    received: Some(3)
                }
            ]
        );
        assert_eq!(
            location(&serde_json::json!({"a":{"line":"2"}}), "a", &a),
            Some(1)
        );
        assert_eq!(
            location(&serde_json::json!({"offset":"12"}), "o", &b),
            Some(2)
        );
        assert_eq!(
            tokens(
                b"a 123",
                b"a 124",
                false,
                super::super::theme::Glyphs::UNICODE
            ),
            [
                ("a".into(), false),
                (" ".into(), false),
                ("123".into(), true)
            ]
        );
    }
    #[test]
    fn escapes_controls_invalid_utf8_and_visible_whitespace() {
        assert_eq!(
            escape(b"a\x1b\t\xff\xc3\xa9\xc2\x85 ", true),
            "a\\x1B\\x09\\xFFé\\xC2\\x85·"
        );
        assert_eq!(escape(b"\xf0\x80x", false), "\\xF0\\x80x");
    }
    #[test]
    fn missing_capture_and_capped_file() {
        let root = std::env::current_dir().unwrap();
        assert_eq!(Capture::read(&root, None).notice(), "not retained");
        assert_eq!(
            Capture::read(&root, Some(Path::new("../not-retained"))).notice(),
            "not retained"
        );
        // The temporary fixture stays inside the worktree.
        let path = root.join(format!(".ui-pane-{}", std::process::id()));
        std::fs::write(&path, vec![b'x'; CAP as usize + 17]).unwrap();
        let capture = Capture::read(&root, path.file_name().map(Path::new));
        std::fs::remove_file(path).unwrap();
        assert_eq!(capture.lines[0].len(), CAP as usize);
        assert_eq!(capture.notice(), "... 17 bytes more");
    }
}
