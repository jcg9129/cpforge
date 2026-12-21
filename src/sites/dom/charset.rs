use super::{ParseFailure, is_html_space, sink};

pub(super) fn resolve(
    body: &[u8],
    content_type: Option<&str>,
    extra: &[&'static encoding_rs::Encoding],
) -> Result<&'static encoding_rs::Encoding, ParseFailure> {
    if let Some(label) = content_type.and_then(parameter) {
        return resolve_label(&label, extra);
    }

    // Latin-1 maps every byte to one scalar, preserving ASCII markup even in
    // non-UTF-8 bodies. An incomplete tag at byte 1024 is discarded by HTML5.
    let prefix: String = body[..body.len().min(1024)]
        .iter()
        .map(|&byte| char::from(byte))
        .collect();
    let prefix = sink::parse(&prefix);
    // Creation order preserves declaration order even if tree construction
    // reparents nodes, and includes declarations in template fragments.
    for meta in prefix
        .nodes
        .iter()
        .filter_map(|node| prefix.element(node.id))
        .filter(|element| element.is_tag("meta"))
    {
        if let Some(label) = meta.attr("charset") {
            return resolve_label(&label, extra);
        }
        let pragma_content = meta
            .attr("http-equiv")
            .filter(|value| value.eq_ignore_ascii_case("content-type"))
            .and_then(|_| meta.attr("content"));
        if let Some(label) = pragma_content.as_deref().and_then(parameter) {
            return resolve_label(&label, extra);
        }
    }
    Ok(encoding_rs::UTF_8)
}

fn resolve_label(
    label: &str,
    extra: &[&'static encoding_rs::Encoding],
) -> Result<&'static encoding_rs::Encoding, ParseFailure> {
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
        Ok(encoding_rs::UTF_8)
    } else {
        encoding_rs::Encoding::for_label(label.as_bytes())
            .filter(|encoding| extra.contains(encoding))
            .ok_or(ParseFailure::UnsupportedCharset)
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

#[cfg(test)]
mod tests {
    use crate::sites::{Document, canonical_sample};
    use encoding_rs::{SHIFT_JIS, WINDOWS_1251};

    use super::*;

    fn cp1251(text: &str) -> Vec<u8> {
        let (bytes, _, errors) = WINDOWS_1251.encode(text);
        assert!(!errors);
        bytes.into_owned()
    }

    fn sample(body: &[u8], content_type: Option<&str>) -> Vec<u8> {
        let doc = Document::parse_legacy(body, content_type, &[WINDOWS_1251]).unwrap();
        canonical_sample(doc.elements().find(|e| e.is_tag("pre")).unwrap()).unwrap()
    }

    #[test]
    fn legacy_labels_headers_and_both_meta_forms_decode_cyrillic_and_references() {
        for label in ["cp1251", "x-cp1251", "WINDOWS-1251"] {
            for declaration in [
                format!("<meta charset=' {label} '>"),
                format!("<meta http-equiv=Content-Type content='text/html; charset={label}'>"),
                String::new(),
            ] {
                let header = format!("text/html; charset=\" {label} \"");
                let content_type = declaration.is_empty().then_some(header.as_str());
                let body = cp1251(&format!(
                    "{declaration}<pre>Привет &amp;&#x42;&nbsp;мир<br>Я</pre>"
                ));
                assert_eq!(sample(&body, content_type), "Привет &B мир\nЯ\n".as_bytes());
            }
        }
    }

    #[test]
    fn bom_overrides_declarations_and_still_requires_strict_utf8() {
        let body = "\u{feff}<meta charset=windows-1251><pre>Привет</pre>".as_bytes();
        assert_eq!(
            sample(body, Some("text/html; charset=koi8-r")),
            "Привет\n".as_bytes()
        );
        assert!(Document::parse(body, None).is_ok());
        assert_eq!(
            Document::parse_legacy(b"\xef\xbb\xbf\xff", None, &[WINDOWS_1251]).unwrap_err(),
            ParseFailure::Utf8
        );
    }

    #[test]
    fn only_explicit_extra_encodings_are_accepted() {
        assert_eq!(
            Document::parse(b"<meta charset=windows-1251>", None).unwrap_err(),
            ParseFailure::UnsupportedCharset
        );
        // Existing adapters keep their historical UTF-8 error precedence.
        assert_eq!(
            Document::parse(&cp1251("<meta charset=windows-1251>Я"), None).unwrap_err(),
            ParseFailure::Utf8
        );
        for label in ["utf-16", "koi8-r", "unknown"] {
            let body = cp1251(&format!("<meta charset={label}>Я"));
            assert_eq!(
                Document::parse_legacy(&body, None, &[WINDOWS_1251]).unwrap_err(),
                ParseFailure::UnsupportedCharset
            );
        }
        assert_eq!(
            Document::parse_legacy(&cp1251("<pre>Я</pre>"), None, &[WINDOWS_1251]).unwrap_err(),
            ParseFailure::Utf8
        );
    }

    #[test]
    fn byte_prescan_boundary_declaration_order_and_templates() {
        let body = cp1251(&format!(
            "{}<meta charset=windows-1251><pre>Я</pre>",
            " ".repeat(1024)
        ));
        assert_eq!(
            Document::parse_legacy(&body, None, &[WINDOWS_1251]).unwrap_err(),
            ParseFailure::Utf8
        );
        // Every Cyrillic character is one byte here; prescan counts raw bytes.
        let body = cp1251(&format!(
            "<!--{}--><meta charset=windows-1251><pre>Я</pre>",
            "я".repeat(970)
        ));
        assert_eq!(sample(&body, None), "Я\n".as_bytes());
        for body in [
            "<template><meta charset=windows-1251></template><meta charset=koi8-r><pre>Я</pre>",
            "<meta http-equiv=Content-Type content='text/html; charset=windows-1251'><meta charset=koi8-r><pre>Я</pre>",
        ] {
            assert_eq!(sample(&cp1251(body), None), "Я\n".as_bytes());
        }
        assert_eq!(
            sample(
                b"<meta charset=koi8-r><pre>ok</pre>",
                Some("text/html; charset=cp1251")
            ),
            b"ok\n"
        );
    }

    #[test]
    fn unmappable_extra_encoding_bytes_are_classified_without_replacement() {
        let body = b"<meta charset=shift_jis><pre>\x82\x20</pre>";
        let error = Document::parse_legacy(body, None, &[SHIFT_JIS]).unwrap_err();
        assert_eq!(error, ParseFailure::Encoding);
        assert_eq!(
            (error.class(), error.reason()),
            ("parser_failure", "encoding")
        );
        assert_eq!(error.to_string(), "parser_failure{encoding}");
    }
}
