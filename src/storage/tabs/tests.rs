use super::*;

fn entry(name: &str) -> Entry {
    Entry {
        kind: Kind::Problem,
        reference: format!("local:{name}"),
    }
}

#[test]
fn round_trip_and_version_first_validation() {
    let source = b"version=1\ncurrent=2\n[[tab]]\nkind='problem'\nref='local:A'\n[[tab]]\nkind='contest'\nref='round'\n";
    let record = decode(source).unwrap();
    assert_eq!(record.current(), Some(2));
    assert_eq!(record.entries()[0], entry("A"));
    assert_eq!(decode(b"version=1\n").unwrap(), Tabs::default());
    for invalid in [
        "version=2\ntab='bad'",
        "version=0",
        "version='1'",
        "current=1",
        "version=1\ncurrent=1",
        "version=1\ncurrent=0",
        "version=1\ncurrent='1'",
        "version=1\ntab=3",
        "version=1\n[[tab]]\nkind='other'\nref='local:A'",
        "version=1\n[[tab]]\nkind='problem'\nref='A'",
        "[invalid",
    ] {
        assert!(decode(invalid.as_bytes()).is_err(), "{invalid}");
    }
    assert!(
        decode(b"version=99\ntab=3")
            .unwrap_err()
            .contains("unknown version 99")
    );
    let duplicate =
        "version=1\n[[tab]]\nkind='problem'\nref='local:A'\n[[tab]]\nkind='problem'\nref='local:A'";
    assert!(
        decode(duplicate.as_bytes())
            .unwrap_err()
            .contains("duplicate")
    );
}

#[test]
fn cap_duplicates_remove_move_and_current_follow_identity() {
    let mut record = Tabs::default();
    for i in 1..=9 {
        assert_eq!(record.add(entry(&format!("p{i}"))).unwrap(), (i, true));
    }
    assert_eq!(record.add(entry("p1")).unwrap(), (1, false));
    let before = record.clone();
    let error = record.add(entry("p10")).unwrap_err();
    assert_eq!(error.exit_code(), crate::exit::ExitCode::Usage);
    assert_eq!(record, before);
    record.set_current(3).unwrap();
    record.move_tab(3, 8).unwrap();
    assert_eq!(record.current(), Some(8));
    assert_eq!(record.entry(8).unwrap(), &entry("p3"));
    record.move_tab(1, 9).unwrap();
    assert_eq!(record.current(), Some(7));
    record.remove(7).unwrap();
    assert_eq!(record.current(), Some(7));
    record.set_current(8).unwrap();
    record.remove(8).unwrap();
    assert_eq!(record.current(), Some(7));
    while !record.entries().is_empty() {
        record.remove(1).unwrap();
    }
    assert_eq!(record.current(), None);
    assert!(record.set_current(0).is_err());
    assert!(record.move_tab(1, 1).is_err());
}

#[test]
fn no_current_is_preserved_until_a_new_entry_is_added() {
    let mut record = decode(b"version=1\n[[tab]]\nkind='problem'\nref='local:A'").unwrap();
    assert_eq!(record.add(entry("A")).unwrap(), (1, false));
    assert_eq!(record.current(), None);
    record.add(entry("B")).unwrap();
    assert_eq!(record.current(), Some(2));
}

#[test]
fn decoding_refuses_a_tenth_tab_and_invalid_contest_names() {
    let mut source = "version=1\n".to_owned();
    for i in 1..=10 {
        source.push_str(&format!("[[tab]]\nkind='problem'\nref='local:p{i}'\n"));
    }
    assert!(
        decode(source.as_bytes())
            .unwrap_err()
            .contains("limit is 9")
    );
    assert!(decode(b"version=1\n[[tab]]\nkind='contest'\nref='../outside'").is_err());
}
