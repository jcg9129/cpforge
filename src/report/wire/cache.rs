use super::value::*;

/// The complete bounded non-job cache maintenance document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheClear {
    pub removed: u64,
    pub bytes: u64,
    pub busy: u64,
    pub errors: u64,
    pub exit: u32,
}

pub fn encode_cache_clear(platform: &str, value: CacheClear) -> Result<Vec<u8>> {
    if !matches!(value.exit, 0 | 6 | 8) {
        return Err(Error("invalid cache clear exit"));
    }
    bounded(
        &document(
            "cache_clear",
            platform,
            vec![
                ("removed", u(value.removed)),
                ("bytes", u(value.bytes)),
                ("busy", u(value.busy)),
                ("errors", u(value.errors)),
                ("exit", n(value.exit)),
            ],
        )?,
        256,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maximum_counts_fit_and_round_trip() {
        let value = CacheClear {
            removed: u64::MAX,
            bytes: u64::MAX,
            busy: u64::MAX,
            errors: u64::MAX,
            exit: 8,
        };
        for platform in ["unix", "windows"] {
            let bytes = encode_cache_clear(platform, value).unwrap();
            assert!(bytes.len() <= 256);
            assert_eq!(super::super::read::read_cache_clear(&bytes).unwrap(), value);
            assert_eq!(
                super::super::read::read_document_kind(&bytes).unwrap(),
                crate::report::DocumentKind::CacheClear
            );
        }
        assert_eq!(
            encode_cache_clear("windows", value).unwrap(),
            include_bytes!("fixtures/cache_clear.json")
        );
    }

    #[test]
    fn reader_rejects_missing_duplicate_noncanonical_and_out_of_range_fields() {
        let bytes = encode_cache_clear("unix", CacheClear::default()).unwrap();
        let value = super::super::read::read_json(&bytes).unwrap();
        for (field, bad) in [
            ("schema", serde_json::json!(true)),
            ("removed", serde_json::json!(1)),
            ("bytes", serde_json::json!("01")),
            ("busy", serde_json::json!("18446744073709551616")),
            ("errors", serde_json::json!("-1")),
            ("exit", serde_json::json!(11)),
            ("platform", serde_json::json!("linux")),
        ] {
            let mut invalid = value.clone();
            invalid[field] = bad;
            assert!(
                super::super::read::read_cache_clear(&serde_json::to_vec(&invalid).unwrap())
                    .is_err()
            );
        }
        let mut missing = value;
        missing.as_object_mut().unwrap().remove("errors");
        assert!(
            super::super::read::read_cache_clear(&serde_json::to_vec(&missing).unwrap()).is_err()
        );
        let text = String::from_utf8(bytes)
            .unwrap()
            .replace("\"schema\":1", "\"schema\":1,\"schema\":1");
        assert!(super::super::read::read_cache_clear(text.as_bytes()).is_err());
    }
}
