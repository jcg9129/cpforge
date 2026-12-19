use crate::http::body::DECODED_CAP;

use super::{ParseFailure, dom::Element};

/// Canonical test bytes for an already located sample element (sites §7).
///
/// Entity decoding, input-stream newline handling and the single LF dropped
/// after `<pre>` have already happened in HTML5 tree construction. This walk
/// inserts LF for `<br>`, normalizes reference-produced CR/CRLF and NBSP, keeps
/// all other characters and appends a final LF only when needed. Empty samples
/// remain empty. The returned bytes can be handed to storage unchanged.
pub fn canonical_sample(element: Element<'_>) -> Result<Vec<u8>, ParseFailure> {
    sample(element, false)
}

pub(crate) fn codeforces_sample(element: Element<'_>) -> Result<Vec<u8>, ParseFailure> {
    sample(element, true)
}

fn sample(element: Element<'_>, div_lines: bool) -> Result<Vec<u8>, ParseFailure> {
    let mut bytes = Vec::new();
    let mut previous_cr = false;
    let mut failure = None;
    element.visit_sample_text(
        |text| {
            if failure.is_some() {
                return;
            }
            for ch in text.chars() {
                if previous_cr && ch == '\n' {
                    previous_cr = false;
                    continue;
                }
                previous_cr = ch == '\r';
                let ch = match ch {
                    '\r' => '\n',
                    '\u{00a0}' => ' ',
                    other => other,
                };
                let mut encoded = [0; 4];
                let encoded = ch.encode_utf8(&mut encoded).as_bytes();
                if bytes.len() + encoded.len() > DECODED_CAP {
                    failure = Some(ParseFailure::SampleTooLarge);
                    break;
                }
                bytes.extend_from_slice(encoded);
            }
        },
        div_lines,
    );
    if let Some(failure) = failure {
        return Err(failure);
    }
    if !bytes.is_empty() && bytes.last() != Some(&b'\n') {
        if bytes.len() == DECODED_CAP {
            return Err(ParseFailure::SampleTooLarge);
        }
        bytes.push(b'\n');
    }
    Ok(bytes)
}
