use std::fs;
use std::path::PathBuf;
use std::time::SystemTime;

use sha2::{Digest, Sha256};

use super::download::DownloadArea;
use super::journal::{Journal, classify_journal};
use super::status::Status;
use super::*;
use crate::names::{Identifier, ProblemIdentity};
use crate::storage::WorkspaceLock;
use crate::storage::job::{self, JobId, ProbeOutcome};

const TXN: &str = "20261123101500123-0123456789abcdef";
const OTHER: &str = "20261123101500124-0123456789abcdef";
const ID: &str = "atcoder:abc400_a";
const TIME: &str = "2026-11-23T10:15:00Z";

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn problem() -> Identifier {
    Identifier::new("atcoder-abc400_a").unwrap()
}

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let id = JobId::generate(SystemTime::now()).unwrap();
        let root = std::env::temp_dir().join(format!("cpforge-fetch-{id}"));
        fs::create_dir(&root).unwrap();
        Self(crate::storage::paths::plain(
            &fs::canonicalize(root).unwrap(),
        ))
    }
    fn write(&self, parts: &[&str], bytes: impl AsRef<[u8]>) {
        let path = self.path(parts);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fn path(&self, parts: &[&str]) -> PathBuf {
        parts
            .iter()
            .fold(self.0.clone(), |path, part| path.join(part))
    }
    fn journal(&self, bytes: impl AsRef<[u8]>) {
        self.write(
            &[".cpforge", "fetch", problem().as_str(), "journal.toml"],
            bytes,
        );
    }
    fn history(&self, bytes: impl AsRef<[u8]>) {
        self.write(
            &[
                ".cpforge",
                "fetch",
                problem().as_str(),
                &format!("txn-{TXN}.toml"),
            ],
            bytes,
        );
    }
    fn phase(&self) -> &'static str {
        incomplete(&self.0, &problem()).unwrap().phase
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn journal_text(files: bool) -> String {
    let mut text = format!(
        "schema=1\ntxn='{TXN}'\nidentity='{ID}'\ncreate=false\nphase='files'\n[base]\nproblem='{}'\ncatalog='absent'\n",
        sha(b"problem")
    );
    if files {
        for (side, ext, bytes) in [
            ("input", "in", &b"input\n"[..]),
            ("answer", "ans", &b"answer\n"[..]),
        ] {
            text.push_str(&format!("[[planned]]\npath='tests/sample-1.{ext}'\nsha256='{}'\nside='{side}'\nordinal=1\nrole='registered'\n", sha(bytes)));
        }
    }
    let count = i64::from(files);
    text.push_str(&format!(
        "[catalog]\nupstream_samples={count}\nmax_ordinal={count}\n"
    ));
    if files {
        text.push_str(&format!("[[catalog.op]]\nkind='add'\nid='sample-1'\ninput='tests/sample-1.in'\nanswer='tests/sample-1.ans'\ndownload={{input_sha256='{}',answer_sha256='{}',ordinal=1,fetched_at='{TIME}',txn='{TXN}'}}\n", sha(b"input\n"), sha(b"answer\n")));
    } else {
        text.push_str("[[metadata]]\nfield='title'\nold='Old'\nnew='New'\n");
    }
    text.push_str(&format!(
        "[history]\nfetched_at='{TIME}'\nurl='https://atcoder.jp/contests/abc400/tasks/abc400_a'\n"
    ));
    if files {
        text.push_str("[[history.pair]]\nordinal=1\noutcome='added'\n");
        for (side, ext, bytes) in [
            ("input", "in", &b"input\n"[..]),
            ("answer", "ans", &b"answer\n"[..]),
        ] {
            text.push_str(&format!("[[history.file]]\npath='tests/sample-1.{ext}'\nsha256='{}'\nside='{side}'\nordinal=1\nrole='registered'\n", sha(bytes)));
        }
    }
    text
}

fn journal(files: bool) -> Journal {
    match classify_journal(journal_text(files).as_bytes()) {
        Record::Valid(journal) => journal,
        other => panic!("{other:?}"),
    }
}

fn status_text() -> String {
    format!(
        "schema=1\nattempted_at='{TIME}'\noutcome='committed'\ntxn='{TXN}'\nrecovered=false\nreason=''\n"
    )
}

#[test]
fn schema_and_size_precede_fetch_field_decoding() {
    assert!(matches!(
        classify_journal(b"schema=3\ninvalid=true"),
        Record::TooNew { .. }
    ));
    for bytes in [
        &b"txn='x'"[..],
        &b"schema=0"[..],
        &b"schema='1'"[..],
        &b"schema=1\n\xff"[..],
    ] {
        assert!(matches!(classify_journal(bytes), Record::Malformed(_)));
    }
    assert!(matches!(
        classify_journal(&vec![b' '; crate::storage::RECORD_SIZE_LIMIT + 1]),
        Record::Malformed(_)
    ));
    assert!(matches!(
        classify_history(b"schema=3\nunknown=1"),
        Record::TooNew { .. }
    ));
    let fixture = Fixture::new();
    fixture.write(&["status.toml"], "schema=2\nunknown=1");
    assert!(matches!(
        read_status(&fixture.path(&["status.toml"])),
        Record::TooNew { .. }
    ));
}

#[test]
fn journal_rejects_unknown_fields_bad_encodings_and_incomplete_intent() {
    let original = journal_text(true);
    for text in [
        original.replacen("schema=1", "schema=1\nunknown=true", 1),
        original.replace("phase='files'", "phase='metadata'"),
        original.replace("create=false", "create='false'"),
        original.replace(TXN, "bad-txn"),
        original.replace("tests/sample-1.in", "tests/../sample-1.in"),
        original.replacen("ordinal=1", "ordinal=0", 1),
        original.replacen("ordinal=1", "ordinal=2", 1),
        original.replace("sample-1", "sample-2"),
        original.replacen("role='registered'", "role='superseded'", 1),
        original.replacen("side='input'", "side='other'", 1),
        original.replace("max_ordinal=1", "max_ordinal=0"),
        original.replace("kind='add'", "kind='replace'"),
        original.replacen(&sha(b"input\n"), &"A".repeat(64), 1),
        original.replacen("[base]", "[base]\nextra=1", 1),
    ] {
        assert!(
            matches!(classify_journal(text.as_bytes()), Record::Malformed(_)),
            "accepted {text}"
        );
    }
    let metadata = journal_text(false);
    for text in [
        metadata.replace("new='New'", "new='Old'"),
        metadata.replace("field='title'", "field='status'"),
        metadata.replace("new='New'", &format!("new='{}'", "x".repeat(1025))),
    ] {
        assert!(matches!(
            classify_journal(text.as_bytes()),
            Record::Malformed(_)
        ));
    }
    let prepared = metadata.replace("phase='files'", "phase='metadata'")
        + &format!("[metadata_step]\nafter_sha256='{}'\n", sha(b"prepared"));
    assert!(matches!(
        classify_journal(prepared.as_bytes()),
        Record::Valid(_)
    ));
}

#[test]
fn history_uses_only_journal_body_and_present_hashes() {
    let fixture = Fixture::new();
    let journal = journal(true);
    let directory = fixture.path(&["problems", problem().as_str()]);
    fixture.write(
        &["problems", problem().as_str(), "tests", "sample-1.in"],
        b"input\n",
    );
    fixture.write(
        &["problems", problem().as_str(), "tests", "sample-1.ans"],
        b"user content",
    );
    let present = journal.present(&directory);
    assert_eq!(present.len(), 1);
    let rollback = journal.history("rolled_back", &present).unwrap();
    assert_eq!(rollback.files.len(), 1);
    assert_eq!(rollback.files[0].role, "unreferenced");
    assert_eq!(rollback.files[0].path, "tests/sample-1.in");
    assert_eq!(
        fs::read(directory.join("tests").join("sample-1.ans")).unwrap(),
        b"user content"
    );
    let committed = journal.history("committed", &[]).unwrap();
    assert_eq!(committed.files.len(), 2);
    assert_eq!(committed.document["fetched_at"].as_str(), Some(TIME));
    assert_eq!(
        rollback.document["pair"]
            .as_array_of_tables()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        journal
            .history("rolled_back", &present)
            .unwrap()
            .document
            .to_string(),
        rollback.document.to_string()
    );
}

#[test]
fn publication_is_immutable_and_status_never_downgrades() {
    let fixture = Fixture::new();
    let lock = WorkspaceLock::new(&fixture.0).unwrap();
    let guard = lock.acquire("fetch records").unwrap();
    let journal = journal(true);
    assert!(journal.publish(&guard, &problem()).unwrap().committed);
    assert!(journal.publish(&guard, &problem()).is_err());
    let history = journal.history("committed", &[]).unwrap();
    history.publish(&guard, &problem()).unwrap();
    assert!(history.publish(&guard, &problem()).is_err());
    let path = super::directory(guard.root(), &problem()).join(format!("txn-{TXN}.toml"));
    assert!(matches!(read_history(&path), Record::Valid(h) if h.files.len() == 2));
    let status = Status::from_bytes(status_text().as_bytes()).unwrap();
    status.replace(&guard, &problem()).unwrap();
    let path = super::directory(guard.root(), &problem()).join("status.toml");
    fs::write(&path, "schema=2\nfuture=true\n").unwrap();
    assert!(status.replace(&guard, &problem()).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "schema=2\nfuture=true\n");
}

#[test]
fn status_findings_and_bounds_are_strict() {
    let valid = status_text();
    assert!(Status::from_bytes(valid.as_bytes()).is_ok());
    for text in [
        valid.replace("recovered=false", "recovered='false'"),
        valid.replace("reason=''", &format!("reason='{}'", "x".repeat(1025))),
        valid.replace("outcome='committed'", "outcome='pending'"),
        valid.clone() + "[[finding]]\nkind='base_changed'\nordinal=65\n",
        valid.clone() + &"[[finding]]\nkind='base_changed'\n".repeat(129),
    ] {
        assert!(Status::from_bytes(text.as_bytes()).is_err());
    }
    let mut document = journal(true).history("committed", &[]).unwrap().document;
    document["url"] = toml_edit::value("x".repeat(2049));
    assert!(matches!(
        classify_history(document.to_string().as_bytes()),
        Record::Malformed(_)
    ));
}

#[test]
fn metadata_phase_replace_is_validated_and_preserves_other_journals() {
    let fixture = Fixture::new();
    let lock = WorkspaceLock::new(&fixture.0).unwrap();
    let guard = lock.acquire("metadata journal").unwrap();
    let journal = journal(false);
    journal.publish(&guard, &problem()).unwrap();
    let path = super::directory(guard.root(), &problem()).join("journal.toml");
    assert!(
        journal
            .replace_metadata(&guard, &problem(), "bad hash")
            .is_err()
    );
    journal
        .replace_metadata(&guard, &problem(), &sha(b"prepared"))
        .unwrap();
    let doc: toml_edit::DocumentMut = fs::read_to_string(&path).unwrap().parse().unwrap();
    assert_eq!(doc["phase"].as_str(), Some("metadata"));
    assert_eq!(
        doc["metadata_step"]["after_sha256"].as_str(),
        Some(sha(b"prepared").as_str())
    );
    fs::write(&path, "schema=3\nfuture=true\n").unwrap();
    assert!(
        journal
            .replace_metadata(&guard, &problem(), &sha(b"prepared"))
            .is_err()
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "schema=3\nfuture=true\n");
    assert!(
        journal
            .publish(&guard, &Identifier::new("other").unwrap())
            .is_err()
    );
}

#[test]
fn incomplete_uses_history_before_marker_and_reports_inconsistency() {
    let fixture = Fixture::new();
    assert!(incomplete(&fixture.0, &problem()).is_none());
    fixture.journal(journal_text(true));
    assert_eq!(fixture.phase(), "pending");
    fixture.write(&["problems", problem().as_str(), "tests.toml"], "schema=2");
    assert_eq!(fixture.phase(), "undetermined");
    let history = journal(true).history("committed", &[]).unwrap();
    fixture.history(history.document.to_string());
    assert_eq!(fixture.phase(), "finished"); // Rule 1 even with an unreadable marker.
    let intent = journal(true);
    let history = intent.history("failed", &intent.planned[..1]).unwrap();
    fixture.history(history.document.to_string());
    assert_eq!(fixture.phase(), "finished"); // Rule 2 decides despite an unknown marker.
    let catalog = format!("schema=1\n[fetch]\ntxn='{TXN}'\nupstream_samples=1\nmax_ordinal=1\n");
    fixture.write(&["problems", problem().as_str(), "tests.toml"], catalog);
    let incomplete = incomplete(&fixture.0, &problem()).unwrap();
    assert_eq!(incomplete.phase, "undetermined");
    assert_eq!(incomplete.reason.as_deref(), Some("fetch_inconsistent"));
    fixture.history("schema=3\nfuture=true");
    assert!(incomplete_message(&fixture).contains("history_blocked"));
    let wrong = history.document.to_string().replace(TXN, OTHER);
    fixture.history(wrong);
    assert!(incomplete_message(&fixture).contains("history_blocked"));
}

fn incomplete_message(fixture: &Fixture) -> String {
    incomplete(&fixture.0, &problem()).unwrap().message()
}

#[test]
fn status_state_and_journal_phases_are_read_only() {
    let fixture = Fixture::new();
    fixture.journal(journal_text(false));
    fixture.write(
        &["problems", problem().as_str(), "tests.toml"],
        format!("schema=1\n[fetch]\ntxn='{TXN}'\nupstream_samples=0\nmax_ordinal=0\n"),
    );
    assert_eq!(fixture.phase(), "committed");
    fixture.write(
        &[".cpforge", "fetch", problem().as_str(), "status.toml"],
        status_text(),
    );
    let before =
        fs::read(fixture.path(&[".cpforge", "fetch", problem().as_str(), "journal.toml"])).unwrap();
    let state = inspect_status(&fixture.0, &ProblemIdentity::parse(ID).unwrap()).unwrap();
    assert_eq!(state.record, "valid");
    assert_eq!(state.incomplete.unwrap().phase, "committed");
    assert!(!state.status.unwrap().recovered);
    assert_eq!(
        before,
        fs::read(fixture.path(&[".cpforge", "fetch", problem().as_str(), "journal.toml"])).unwrap()
    );
    assert!(inspect_status(&fixture.0, &ProblemIdentity::parse("local:p").unwrap()).is_none());
    fixture.journal("schema=3\nfuture=true");
    assert_eq!(fixture.phase(), "undetermined");
}

#[test]
fn download_owner_survives_recovery_and_release_closes_handles() {
    let fixture = Fixture::new();
    let lock = WorkspaceLock::new(&fixture.0).unwrap();
    let guard = lock.acquire("prepare download").unwrap();
    let mut area = DownloadArea::create(&guard).unwrap();
    let original = area.path().to_path_buf();
    drop(guard);
    let hashes = area
        .write_pair(&mut &b"input\n"[..], &mut &b""[..])
        .unwrap();
    assert_eq!(hashes, [sha(b"input\n"), sha(b"")]);
    let other_lock = lock.clone();
    std::thread::spawn(move || {
        let guard = other_lock.acquire("maintenance during download").unwrap();
        assert!(guard.recovery_warning().is_none());
    })
    .join()
    .unwrap();
    assert_eq!(fs::read(original.join("1.in")).unwrap(), b"input\n");
    assert_eq!(fs::read(original.join("1.ans")).unwrap(), b"");
    assert!(matches!(job::probe(&original), ProbeOutcome::Held));
    let guard = lock.acquire("release download").unwrap();
    let released = area.release(&guard).unwrap();
    assert!(!original.exists());
    drop(guard);
    let report = released.remove().unwrap();
    assert!(report.errors.is_empty() && report.skipped.is_empty());
    assert_eq!(
        fs::read_dir(fixture.path(&[".cpforge", "downloads"]))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn recovery_reclaims_dead_missing_lease_and_renamed_downloads_only() {
    let fixture = Fixture::new();
    let lock = WorkspaceLock::new(&fixture.0).unwrap();
    let guard = lock.acquire("prepare").unwrap();
    let mut area = DownloadArea::create(&guard).unwrap();
    area.write_pair(&mut &b"in"[..], &mut &b"ans"[..]).unwrap();
    let dead = area.path().to_path_buf();
    drop(guard);
    drop(area); // Simulate process death: a free lease is never adopted.
    fixture.write(&[".cpforge", "downloads", TXN, "1.in"], b"no lease");
    fixture.write(
        &[
            ".cpforge",
            "downloads",
            &format!(".reclaim-{OTHER}"),
            "1.ans",
        ],
        b"leftover",
    );
    fixture.write(&[".cpforge", "downloads", "unknown", "keep"], b"user");
    fixture.journal(journal_text(true));
    let temp = ".cpf-tmp-0123456789abcdef0123456789abcdef";
    fixture.write(&[".cpforge", "fetch", problem().as_str(), temp], b"temp");
    let guard = lock.acquire("recover").unwrap();
    assert!(guard.recovery_warning().is_none());
    assert!(!dead.exists());
    assert!(!fixture.path(&[".cpforge", "downloads", TXN]).exists());
    assert!(
        !fixture
            .path(&[".cpforge", "downloads", &format!(".reclaim-{OTHER}")])
            .exists()
    );
    assert_eq!(
        fs::read(fixture.path(&[".cpforge", "downloads", "unknown", "keep"])).unwrap(),
        b"user"
    );
    assert!(
        !fixture
            .path(&[".cpforge", "fetch", problem().as_str(), temp])
            .exists()
    );
    assert!(
        fixture
            .path(&[".cpforge", "fetch", problem().as_str(), "journal.toml"])
            .exists()
    );
    assert!(matches!(
        read_status(&super::directory(guard.root(), &problem()).join("status.toml")),
        Record::Missing
    ));
    // Generic lock recovery only removes scratch; the selected fetch explicitly
    // reconciles its journal under the same guard.
    super::engine::reconcile(&guard, &problem()).unwrap();
    assert!(
        !fixture
            .path(&[".cpforge", "fetch", problem().as_str(), "journal.toml"])
            .exists()
    );
    assert!(
        matches!(read_status(&super::directory(guard.root(), &problem()).join("status.toml")), Record::Valid(s) if s.outcome == "rolled_back" && s.recovered)
    );
}

#[test]
fn unprobeable_download_is_preserved_with_recovery_warning() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.path(&[".cpforge", "downloads", TXN, "lease"])).unwrap();
    let lock = WorkspaceLock::new(&fixture.0).unwrap();
    let guard = lock.acquire("recover").unwrap();
    assert!(guard.recovery_warning().is_some());
    assert!(
        fixture
            .path(&[".cpforge", "downloads", TXN, "lease"])
            .is_dir()
    );
}

#[cfg(unix)]
#[test]
fn reclaim_does_not_follow_links_and_dangling_journal_is_incomplete() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new();
    fixture.write(&["keep", "file"], b"outside owned area");
    let reclaim = fixture.path(&[".cpforge", "downloads", &format!(".reclaim-{TXN}")]);
    fs::create_dir_all(reclaim.parent().unwrap()).unwrap();
    symlink(fixture.path(&["keep"]), &reclaim).unwrap();
    let lock = WorkspaceLock::new(&fixture.0).unwrap();
    let guard = lock.acquire("recover").unwrap();
    assert!(guard.recovery_warning().is_none());
    assert!(fs::symlink_metadata(&reclaim).is_err());
    assert_eq!(
        fs::read(fixture.path(&["keep", "file"])).unwrap(),
        b"outside owned area"
    );
    let journal = super::directory(guard.root(), &problem()).join("journal.toml");
    fs::create_dir_all(journal.parent().unwrap()).unwrap();
    symlink("missing", &journal).unwrap();
    assert_eq!(fixture.phase(), "undetermined");
}

#[test]
fn status_missing_is_distinct_from_malformed() {
    let fixture = Fixture::new();
    let path = fixture.path(&["status.toml"]);
    assert!(matches!(read_status(&path), Record::Missing));
    fixture.write(&["status.toml"], "schema=1");
    assert!(matches!(read_status(&path), Record::Malformed(_)));
}

#[test]
fn provenance_is_independent_of_order_clock_and_open_journal() {
    use std::collections::BTreeSet;
    let older = "20261121101500123-0123456789abcdef";
    for (winner, lower) in [
        ("superseded", "registered"),
        ("registered", "unregistered-upstream"),
        ("unregistered-upstream", "unreferenced"),
    ] {
        let records = [(OTHER, lower), (older, winner), (TXN, winner)];
        let mut observations = Vec::new();
        for reverse in [false, true] {
            let fixture = Fixture::new();
            fixture.write(
                &["problems", problem().as_str(), "tests", "sample-1.in"],
                b"input\n",
            );
            fixture.write(
                &["problems", problem().as_str(), "tests", "sample-1.ans"],
                b"answer\n",
            );
            let mut ordered = records;
            if reverse {
                ordered.reverse();
            }
            for (txn, role) in ordered {
                let mut doc = journal(true).history("committed", &[]).unwrap().document;
                doc["txn"] = toml_edit::value(txn);
                if role == "unreferenced" {
                    doc["outcome"] = toml_edit::value("failed");
                }
                // Later publication can carry an earlier clock and txn string.
                doc["fetched_at"] = toml_edit::value(if role == winner {
                    "2026-11-21T10:15:00Z"
                } else {
                    TIME
                });
                doc["pair"][0]["outcome"] = toml_edit::value(match role {
                    "superseded" => "updated",
                    "unregistered-upstream" => "kept_edited",
                    _ => "added",
                });
                for file in doc["file"].as_array_of_tables_mut().unwrap().iter_mut() {
                    file["role"] = toml_edit::value(role);
                }
                if role == "superseded" {
                    // An update also records the new pair it published. Those
                    // revision paths are now absent and confer no ownership.
                    for (index, extension) in ["in", "ans"].into_iter().enumerate() {
                        let mut file = doc["file"][index].as_table().unwrap().clone();
                        let revision = if txn == older { 2 } else { 3 };
                        file["path"] =
                            toml_edit::value(format!("tests/sample-1.r{revision}.{extension}"));
                        file["role"] = toml_edit::value("registered");
                        doc["file"].as_array_of_tables_mut().unwrap().push(file);
                    }
                }
                let text = doc.to_string();
                assert!(
                    matches!(classify_history(text.as_bytes()), Record::Valid(_)),
                    "{text}"
                );
                fixture.write(
                    &[
                        ".cpforge",
                        "fetch",
                        problem().as_str(),
                        &format!("txn-{txn}.toml"),
                    ],
                    text,
                );
            }
            let identity = ProblemIdentity::parse(ID).unwrap();
            let journal_states: &[bool] = if winner == "superseded" {
                &[false, true, false]
            } else {
                &[false]
            };
            for &open in journal_states {
                let path = fixture.path(&[".cpforge", "fetch", problem().as_str(), "journal.toml"]);
                if open {
                    fixture.journal(journal_text(true).replace(TXN, OTHER));
                    fixture.write(
                        &["problems", problem().as_str(), "tests.toml"],
                        format!(
                            "schema=1\n[fetch]\ntxn='{OTHER}'\nupstream_samples=1\nmax_ordinal=1\n"
                        ),
                    );
                    assert_eq!(fixture.phase(), "finished");
                } else if path.exists() {
                    fs::remove_file(path).unwrap();
                }
                let mut diagnostics = Vec::new();
                let owned = downloads(
                    &fixture.0,
                    &identity,
                    None,
                    &BTreeSet::new(),
                    &mut diagnostics,
                );
                assert_eq!(
                    owned,
                    BTreeSet::from([
                        PathBuf::from("tests").join("sample-1.in"),
                        PathBuf::from("tests").join("sample-1.ans")
                    ])
                );
                assert_eq!(
                    diagnostics,
                    [
                        format!("downloaded {winner}: tests/sample-1.ans (txn {TXN})"),
                        format!("downloaded {winner}: tests/sample-1.in (txn {TXN})"),
                        format!("downloads {winner}: 2 files; latest txn {TXN}"),
                    ]
                );
                observations.push((owned, diagnostics));
            }
        }
        assert!(observations.windows(2).all(|pair| pair[0] == pair[1]));
    }
}

#[test]
fn saved_page_journal_and_history_preserve_versioned_provenance() {
    let mut document: DocumentMut = journal_text(true).parse().unwrap();
    document["schema"] = toml_edit::value(2);
    let mut provenance = toml_edit::Table::new();
    provenance["source"] = toml_edit::value("file");
    provenance["url"] = document["history"]["url"].clone();
    provenance["final_url"] = document["history"]["url"].clone();
    provenance["fetched_at"] = toml_edit::value(TIME);
    provenance["body_sha256"] = toml_edit::value(sha(b"saved page bytes"));
    provenance["from_cache"] = toml_edit::value(false);
    document["history"]["provenance"] = Item::Table(provenance);
    let journal = match classify_journal(document.to_string().as_bytes()) {
        Record::Valid(journal) => journal,
        other => panic!("{other:?}"),
    };
    let history = journal.history("committed", &[]).unwrap();
    assert_eq!(history.document["schema"].as_integer(), Some(2));
    for key in ["source", "url", "final_url", "fetched_at", "body_sha256"] {
        assert_eq!(
            history.document["provenance"][key].as_str(),
            document["history"]["provenance"][key].as_str()
        );
    }
    assert_eq!(
        history.document["provenance"]["from_cache"].as_bool(),
        Some(false)
    );
    assert!(matches!(
        classify_history(history.document.to_string().as_bytes()),
        Record::Valid(_)
    ));
    document["schema"] = toml_edit::value(1);
    assert!(matches!(
        classify_journal(document.to_string().as_bytes()),
        Record::Malformed(_)
    ));
    document["schema"] = toml_edit::value(2);
    document["history"]["provenance"]["status"] = toml_edit::value(200);
    assert!(matches!(
        classify_journal(document.to_string().as_bytes()),
        Record::Malformed(_)
    ));
    document["history"]["provenance"]
        .as_table_mut()
        .unwrap()
        .remove("status");
    document["history"]
        .as_table_mut()
        .unwrap()
        .remove("provenance");
    assert!(matches!(
        classify_journal(document.to_string().as_bytes()),
        Record::Malformed(_)
    ));
}
