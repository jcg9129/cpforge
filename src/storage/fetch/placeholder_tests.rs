//! SG-79, SG-83, SG-86: publication and lock-free catalog state.
use super::*;
use crate::fetch::PlaceholderState;
use std::{fs, path::PathBuf};

#[derive(Debug)]
pub(crate) struct Directory(pub PathBuf);
impl Directory {
    pub(crate) fn new() -> Self {
        let mut bits = [0; 16];
        getrandom::fill(&mut bits).unwrap();
        let path = std::env::temp_dir().join(format!(
            "cpf-placeholder-{:032x}",
            u128::from_le_bytes(bits)
        ));
        fs::create_dir(&path).unwrap();
        Self(crate::storage::paths::plain(
            &fs::canonicalize(path).unwrap(),
        ))
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn sg86_catalog_classification_is_independent_of_the_attempt() {
    let root = Directory::new();
    let path = root.0.join("tests.toml");
    assert_eq!(fetch_state(&root.0), FetchStateToken::NotFetched);
    for (bytes, expected) in [
        ("schema=1\n", FetchStateToken::NotFetched),
        (
            "schema=1\n[fetch]\ntxn='20261123101500123-0123456789abcdef'\nupstream_samples=0\nmax_ordinal=0\n",
            FetchStateToken::Fetched,
        ),
        ("schema=[", FetchStateToken::Unknown),
        ("schema=2\n", FetchStateToken::Unknown),
    ] {
        fs::write(&path, bytes).unwrap();
        assert_eq!(fetch_state(&root.0), expected, "{bytes}");
        assert_eq!(fs::read_to_string(&path).unwrap(), bytes);
    }
}

#[test]
fn sg79_sg83_placeholder_is_a_complete_remote_record_and_rechecks_occupants() {
    let root = Directory::new();
    fs::write(root.0.join("cpforge.toml"), "schema=1\n").unwrap();
    let config = root.0.join("user.toml");
    fs::write(&config, "schema=1\n").unwrap();
    let lock = crate::storage::WorkspaceLock::new(&root.0).unwrap();
    let create = || {
        placeholder::create(
            &lock,
            "cses:1",
            "https://cses.fi/problemset/task/1",
            Some(config.clone()),
        )
    };
    assert_eq!(create().state, PlaceholderState::Created);
    let problem = root.0.join("problems/cses-1");
    let bytes = fs::read(problem.join("problem.toml")).unwrap();
    assert_eq!(fs::read_dir(&problem).unwrap().count(), 1);
    assert!(!root.0.join(".cpforge/fetch").exists());
    assert!(!root.0.join(".cpforge/downloads").exists());
    assert_eq!(create().state, PlaceholderState::Existing);
    assert_eq!(fs::read(problem.join("problem.toml")).unwrap(), bytes);
    fs::write(
        problem.join("problem.toml"),
        "schema=1\n[problem]\nid='local:cses-1'\n",
    )
    .unwrap();
    assert_eq!(create().state, PlaceholderState::Failed);
    assert_eq!(
        fs::read_dir(root.0.join(".cpforge/staging"))
            .unwrap()
            .count(),
        0
    );
}
