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
            if let Err(error) = append_text(&mut bytes, &mut previous_cr, text) {
                failure = Some(error);
            }
        },
        div_lines,
    );
    if let Some(failure) = failure {
        return Err(failure);
    }
    finish(bytes)
}

fn append_text(
    bytes: &mut Vec<u8>,
    previous_cr: &mut bool,
    text: &str,
) -> Result<(), ParseFailure> {
    for ch in text.chars() {
        if *previous_cr && ch == '\n' {
            *previous_cr = false;
            continue;
        }
        *previous_cr = ch == '\r';
        let ch = match ch {
            '\r' => '\n',
            '\u{00a0}' => ' ',
            other => other,
        };
        let mut encoded = [0; 4];
        let encoded = ch.encode_utf8(&mut encoded).as_bytes();
        if bytes.len() + encoded.len() > DECODED_CAP {
            return Err(ParseFailure::SampleTooLarge);
        }
        bytes.extend_from_slice(encoded);
    }
    Ok(())
}

/// Text files use the same CR/NBSP/final-LF rules as HTML samples, without HTML decoding.
pub(crate) fn canonical_text(bytes: &[u8]) -> Result<Vec<u8>, ParseFailure> {
    let text = std::str::from_utf8(bytes).map_err(|_| ParseFailure::Utf8)?;
    let mut bytes = Vec::new();
    append_text(&mut bytes, &mut false, text)?;
    finish(bytes)
}
fn finish(mut bytes: Vec<u8>) -> Result<Vec<u8>, ParseFailure> {
    if !bytes.is_empty() && bytes.last() != Some(&b'\n') {
        if bytes.len() == DECODED_CAP {
            return Err(ParseFailure::SampleTooLarge);
        }
        bytes.push(b'\n');
    }
    Ok(bytes)
}
