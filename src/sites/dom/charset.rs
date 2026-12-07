use super::{ParseFailure, is_html_space, sink};

pub(super) fn validate(source: &str, content_type: Option<&str>) -> Result<(), ParseFailure> {
    if let Some(label) = content_type.and_then(parameter) {
        return validate_label(&label);
    }

    // Never split a UTF-8 code point at the byte boundary. An incomplete tag
    // at EOF is discarded by the HTML5 tokenizer, not used as a declaration.
    let mut end = source.len().min(1024);
    while !source.is_char_boundary(end) {
        end -= 1;
    }
    let prefix = sink::parse(&source[..end]);
    // Creation order preserves declaration order even if tree construction
    // reparents nodes, and includes declarations in template fragments.
    for meta in prefix
        .nodes
        .iter()
        .filter_map(|node| prefix.element(node.id))
        .filter(|element| element.is_tag("meta"))
    {
        if let Some(label) = meta.attr("charset") {
            return validate_label(&label);
        }
        let pragma_content = meta
            .attr("http-equiv")
            .filter(|value| value.eq_ignore_ascii_case("content-type"))
            .and_then(|_| meta.attr("content"));
        if let Some(label) = pragma_content.as_deref().and_then(parameter) {
            return validate_label(&label);
        }
    }
    Ok(())
}

fn validate_label(label: &str) -> Result<(), ParseFailure> {
    let label = label.trim_matches(is_html_space);
    if [
        "utf-8",
        "utf8",
        "unicode-1-1-utf-8",
        "unicode11utf8",
        "unicode20utf8",
        "x-unicode20utf8",
    ]
    .iter()
    .any(|accepted| label.eq_ignore_ascii_case(accepted))
    {
        Ok(())
    } else {
        Err(ParseFailure::UnsupportedCharset)
    }
}

/// Read a charset parameter without treating semicolons inside quoted values
/// as separators. Used for both HTTP Content-Type and legacy meta content.
fn parameter(value: &str) -> Option<String> {
    let mut rest = value;
    while let Some(separator) = rest.find(';') {
        rest = rest[separator + 1..].trim_start_matches(is_html_space);
        let name_end = rest.find(['=', ';']).unwrap_or(rest.len());
        let name = rest[..name_end].trim_end_matches(is_html_space);
        rest = &rest[name_end..];
        let Some(after_equals) = rest.strip_prefix('=') else {
            continue;
        };
        rest = after_equals.trim_start_matches(is_html_space);
        let (parameter_value, remaining) =
            if let Some(quote) = rest.chars().next().filter(|&c| c == '"' || c == '\'') {
                let quoted = &rest[1..];
                let end = quoted.find(quote).unwrap_or(quoted.len());
                (&quoted[..end], &quoted[(end + 1).min(quoted.len())..])
            } else {
                let end = rest.find(';').unwrap_or(rest.len());
                (rest[..end].trim_end_matches(is_html_space), &rest[end..])
            };
        if name.eq_ignore_ascii_case("charset") {
            return Some(parameter_value.to_owned());
        }
        rest = remaining;
    }
    None
}
