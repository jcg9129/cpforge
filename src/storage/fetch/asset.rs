//! One adapter-selected, downloaded problem-root asset; never executable configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RootAsset {
    Checker,
    Attachment,
}
impl RootAsset {
    pub(crate) const ALL: [Self; 2] = [Self::Checker, Self::Attachment];
    pub(crate) fn for_identity(identity: &str) -> Option<Self> {
        if identity.starts_with("librarychecker:") {
            Some(Self::Checker)
        } else if identity.starts_with("ojuz:") {
            Some(Self::Attachment)
        } else {
            None
        }
    }
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Checker => "checker",
            Self::Attachment => "attachment",
        }
    }
    pub(crate) fn path(self) -> &'static str {
        match self {
            Self::Checker => "checker.cpp",
            Self::Attachment => "attachments.zip",
        }
    }
    pub(crate) fn previous(self) -> &'static str {
        match self {
            Self::Checker => "checker_previous_txn",
            Self::Attachment => "attachment_previous_txn",
        }
    }
    pub(crate) fn kept(self) -> &'static str {
        match self {
            Self::Checker => "checker_kept_edited",
            Self::Attachment => "attachment_kept_edited",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{
        Record,
        fetch::{classify_history, journal::classify_journal},
    };
    use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, value};

    const TXN: &str = "20261123101500123-0123456789abcdef";
    const PREVIOUS: &str = "20261123101500124-0123456789abcdef";

    fn journal(asset: RootAsset, identity: &str, url: &str) -> DocumentMut {
        let mut doc = DocumentMut::new();
        doc["schema"] = value(1);
        doc["txn"] = value(TXN);
        doc["identity"] = value(identity);
        doc["create"] = value(true);
        doc["phase"] = value("files");
        let mut base = Table::new();
        base["problem"] = value("absent");
        base["catalog"] = value("absent");
        base[asset.key()] = value("missing");
        doc["base"] = Item::Table(base);
        let mut intent = Table::new();
        intent["base"] = value("missing");
        intent["sha256"] = value("a".repeat(64));
        doc[asset.key()] = Item::Table(intent);
        let mut catalog = Table::new();
        catalog["upstream_samples"] = value(0);
        catalog["max_ordinal"] = value(0);
        doc["catalog"] = Item::Table(catalog);
        let mut history = Table::new();
        history["fetched_at"] = value("2026-11-23T10:15:00Z");
        history["url"] = value(url);
        let mut files = ArrayOfTables::new();
        let mut file = Table::new();
        file["path"] = value(asset.path());
        file["sha256"] = value("a".repeat(64));
        file["side"] = value(asset.key());
        file["role"] = value(asset.key());
        files.push(file);
        history["file"] = Item::ArrayOfTables(files);
        doc["history"] = Item::Table(history);
        doc
    }

    #[test]
    fn asset_journal_history_and_abort_keep_legacy_checker_shape_and_bind_attachment() {
        for (asset, identity, url) in [
            (
                RootAsset::Checker,
                "librarychecker:a_plus_b",
                "https://judge.yosupo.jp/problem/a_plus_b",
            ),
            (
                RootAsset::Attachment,
                "ojuz:APIO14_lamps",
                "https://oj.uz/problem/view/APIO14_lamps",
            ),
        ] {
            let doc = journal(asset, identity, url);
            let Record::Valid(parsed) = classify_journal(doc.to_string().as_bytes()) else {
                panic!("valid asset journal")
            };
            assert_eq!(parsed.planned.len(), 1);
            assert_eq!(parsed.planned[0].path, asset.path());
            let history = parsed.history("committed", &[]).unwrap();
            assert_eq!(history.files[0].role, asset.key());
            let aborted = parsed.history("rolled_back", &parsed.planned).unwrap();
            assert_eq!(aborted.files[0].role, "unreferenced");
            assert!(matches!(
                classify_history(aborted.document.to_string().as_bytes()),
                Record::Valid(_)
            ));
            let mut linked = history.document.clone();
            linked[asset.previous()] = value(PREVIOUS);
            assert!(matches!(
                classify_history(linked.to_string().as_bytes()),
                Record::Valid(_)
            ));
            linked[asset.previous()] = value(TXN);
            assert!(!matches!(
                classify_history(linked.to_string().as_bytes()),
                Record::Valid(_)
            ));
            for (key, replacement) in [
                ("side", "input"),
                ("path", "other.zip"),
                ("role", "registered"),
            ] {
                let mut invalid = doc.clone();
                invalid["history"]["file"]
                    .as_array_of_tables_mut()
                    .unwrap()
                    .get_mut(0)
                    .unwrap()[key] = value(replacement);
                assert!(!matches!(
                    classify_journal(invalid.to_string().as_bytes()),
                    Record::Valid(_)
                ));
            }
            let mut wrong_site = doc.clone();
            wrong_site["identity"] = value("atcoder:abc400_a");
            assert!(!matches!(
                classify_journal(wrong_site.to_string().as_bytes()),
                Record::Valid(_)
            ));
        }
    }
}
