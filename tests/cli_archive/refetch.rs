//! Archive classification after actual library transactions and a CLI restart.
use super::*;
use cpforge::storage::fetch_test::{Attempt, ParsedProblem};
use toml_edit::{DocumentMut, Item};

fn histories(f: &Fixture) -> BTreeMap<PathBuf, Vec<u8>> {
    fs::read_dir(f.path(".cpforge/fetch/p"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_str().unwrap().starts_with("txn-"))
        .map(|p| {
            let bytes = fs::read(&p).unwrap();
            (p, bytes)
        })
        .collect()
}

fn fetched(f: &Fixture, input: &str, answer: &str) -> DocumentMut {
    let before = histories_if_present(f);
    let lock = f.workspace.lock();
    let attempt = Attempt::prepare(&lock, f.identity, TIME).unwrap();
    let out = attempt.finish(
        &lock,
        Ok(Box::new(ParsedProblem {
            io: Some(cpforge::report::FileIo::default()),
            identity: f.identity.into(),
            url: "https://atcoder.jp/contests/abc400/tasks/abc400_a".into(),
            title: Some("Problem".into()),
            kind: Some("batch".into()),
            time_ms: Some(2000),
            memory_bytes: Some(1_073_741_824),
            checker: None,
            attachment: None,
            fetched_at: TIME.into(),
            samples: vec![[input.as_bytes().to_vec(), answer.as_bytes().to_vec()]],
        })),
        TIME,
    );
    assert_eq!(out.outcome, "committed", "{out:?}");
    let after = histories(f);
    assert_eq!(after.len(), before.len() + 1);
    for (p, bytes) in &before {
        assert_eq!(after.get(p), Some(bytes));
    }
    let txn = out.txn.unwrap();
    let doc: DocumentMut = fs::read_to_string(f.path(&format!(".cpforge/fetch/p/txn-{txn}.toml")))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(doc["outcome"].as_str(), Some("committed"));
    assert_eq!(doc["identity"].as_str(), Some(f.identity));
    assert!(!f.path(".cpforge/fetch/p/journal.toml").exists());
    doc
}
fn histories_if_present(f: &Fixture) -> BTreeMap<PathBuf, Vec<u8>> {
    if f.path(".cpforge/fetch/p").exists() {
        histories(f)
    } else {
        BTreeMap::new()
    }
}
fn assert_pair(doc: &DocumentMut, outcome: &str, roles: &[&str]) {
    let pairs = doc["pair"].as_array_of_tables().unwrap();
    assert_eq!(pairs.len(), 1);
    assert_eq!(pairs.get(0).unwrap()["ordinal"].as_integer(), Some(1));
    assert_eq!(pairs.get(0).unwrap()["outcome"].as_str(), Some(outcome));
    let actual: Vec<_> = doc["file"]
        .as_array_of_tables()
        .unwrap()
        .iter()
        .map(|f| f["role"].as_str().unwrap())
        .collect();
    assert_eq!(actual, roles);
}

#[test]
fn real_refetches_restart_register_and_archive_classify_each_downloaded_file() {
    let f = Fixture::with_identity("atcoder-abc400_a", "atcoder:abc400_a");
    let first = fetched(&f, "a\n", "A\n");
    assert_pair(&first, "added", &["registered", "registered"]);
    assert_eq!(f.classes(&[])["tests:sample"].0, 2);
    let update = fetched(&f, "b\n", "B\n");
    assert_pair(
        &update,
        "updated",
        &["registered", "registered", "superseded", "superseded"],
    );
    assert_eq!(f.classes(&[])["tests:sample"].0, 4);
    f.write("problems/p/tests/sample-1.r2.ans", b"edited answer\n");
    let edited = fetched(&f, "c\n", "C\n");
    assert_pair(
        &edited,
        "kept_edited",
        &["unregistered-upstream", "unregistered-upstream"],
    );
    assert_eq!(f.classes(&[])["tests:sample"].0, 2);
    assert_eq!(f.classes(&[])["tests:custom"].0, 4);
    let third = fetched(&f, "d\n", "D\n");
    assert_pair(
        &third,
        "kept_edited",
        &["unregistered-upstream", "unregistered-upstream"],
    );
    assert_eq!(f.classes(&[])["tests:custom"].0, 6);
    let before = histories(&f);
    // A fresh process reads durable records and registers a retained upstream pair.
    let out = f
        .command(&[
            "--problem",
            "p",
            "test",
            "register",
            "problems/p/tests/sample-1.r3.in",
            "--answer",
            "problems/p/tests/sample-1.r3.ans",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(histories(&f), before);
    assert_eq!(f.classes(&[])["tests:sample"].0, 2);
    assert_eq!(f.classes(&[])["tests:custom"].0, 6);
    let catalog: DocumentMut = fs::read_to_string(f.path("problems/p/tests.toml"))
        .unwrap()
        .parse()
        .unwrap();
    let registered = catalog["test"]
        .as_array_of_tables()
        .unwrap()
        .iter()
        .find(|e| e["input"].as_str() == Some("tests/sample-1.r3.in"))
        .unwrap();
    assert_eq!(registered["origin"].as_str(), Some("custom"));
    assert!(registered.get("download").is_none());

    // Derive every expected file class from the actual durable records, with
    // catalog references taking precedence, and compare the published manifest.
    let mut roles = BTreeMap::<(String, String), &str>::new();
    for doc in [&first, &update, &edited, &third] {
        for file in doc["file"].as_array_of_tables().unwrap() {
            let key = (
                file["path"].as_str().unwrap().to_owned(),
                file["sha256"].as_str().unwrap().to_owned(),
            );
            let role = file["role"].as_str().unwrap();
            let old = roles.entry(key).or_insert(role);
            if role == "superseded" {
                *old = role;
            }
        }
    }
    let mut expected = BTreeMap::new();
    for file in fs::read_dir(f.path("problems/p/tests")).unwrap() {
        let file = file.unwrap();
        let name = format!("tests/{}", file.file_name().to_str().unwrap());
        let hash = sha(&fs::read(file.path()).unwrap());
        let entry = catalog["test"]
            .as_array_of_tables()
            .unwrap()
            .iter()
            .find(|e| {
                ["input", "answer"]
                    .iter()
                    .any(|k| e[*k].as_str() == Some(name.as_str()))
            });
        let class = if let Some(entry) = entry {
            let download = entry.get("download");
            let unchanged = download.is_some_and(|d| {
                ["input", "answer"].iter().all(|side| {
                    let current =
                        fs::read(f.path(&format!("problems/p/{}", entry[*side].as_str().unwrap())))
                            .unwrap();
                    d.get(format!("{side}_sha256").as_str())
                        .and_then(Item::as_str)
                        == Some(sha(&current).as_str())
                })
            });
            if unchanged {
                "tests:sample"
            } else {
                "tests:custom"
            }
        } else if matches!(
            roles.get(&(name.clone(), hash)).copied(),
            Some("superseded" | "unreferenced")
        ) {
            "tests:sample"
        } else {
            "tests:custom"
        };
        expected.insert(name, class);
    }
    let mut command = f.command(&["archive", "p", "--apply", "--cleanup", "keep", "--json"]);
    command.arg("--to").arg(&f.archive.0);
    let (_, report) = publication::output(command, 0);
    let id = report["problems"][0]["snapshot"]["id"].as_str().unwrap();
    let snapshot = f.archive.0.join("atcoder").join("abc400_a").join(id);
    let manifest = cpforge::archive::manifest::decode(
        fs::File::open(snapshot.join("manifest.json")).unwrap(),
        id,
    )
    .unwrap();
    let actual: BTreeMap<_, _> = manifest["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| {
            e["tree"] == "problem"
                && e["kind"] == "file"
                && e["path"].as_str().unwrap().starts_with("tests/")
        })
        .map(|e| {
            (
                e["path"].as_str().unwrap().to_owned(),
                e["class"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(actual, expected);
    assert_eq!(histories(&f), before);
}

#[test]
fn downloaded_precedes_created_and_adopted() {
    let f = Fixture::with_identity("atcoder-abc400_a", "atcoder:abc400_a");
    fetched(&f, "a\n", "A\n");
    fetched(&f, "b\n", "B\n");
    let path = "problems/p/problem.toml";
    let mut record = fs::read_to_string(f.path(path)).unwrap();
    record.push_str("\n[files]\ncreated=[{path='tests/sample-1.in',command='fetch'},{path='tests/sample-1.ans',command='fetch'}]\nuser=['tests/sample-1.in','tests/sample-1.ans']\n");
    f.write(path, record);
    let before = histories(&f);
    assert_eq!(f.classes(&[])["tests:sample"].0, 4);
    let out = f
        .command(&[
            "--problem",
            "p",
            "test",
            "register",
            "problems/p/tests/sample-1.in",
            "--answer",
            "problems/p/tests/sample-1.ans",
            "--id",
            "superseded-sample-1",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(f.classes(&[])["tests:sample"].0, 2);
    assert_eq!(f.classes(&[])["tests:custom"].0, 2);
    let catalog: DocumentMut = fs::read_to_string(f.path("problems/p/tests.toml"))
        .unwrap()
        .parse()
        .unwrap();
    let entry = catalog["test"]
        .as_array_of_tables()
        .unwrap()
        .iter()
        .find(|e| e["input"].as_str() == Some("tests/sample-1.in"))
        .unwrap();
    assert_eq!(entry["origin"].as_str(), Some("custom"));
    assert_eq!(entry["id"].as_str(), Some("superseded-sample-1"));
    assert!(entry.get("download").is_none());
    assert_eq!(histories(&f), before);
    assert_eq!(
        fs::read(f.path("problems/p/tests/sample-1.in")).unwrap(),
        b"a\n"
    );
    assert_eq!(
        fs::read(f.path("problems/p/tests/sample-1.ans")).unwrap(),
        b"A\n"
    );
}
