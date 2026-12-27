use super::*;

fn entry(id: &str, phase: Phase, title: &str) -> ContestEntry {
    ContestEntry {
        identity: format!("atcoder:{id}"),
        title: title.into(),
        url: format!("https://atcoder.jp/contests/{id}/tasks"),
        phase,
        start: Some("2026-12-27T12:00:00Z".into()),
        duration_seconds: Some(6000),
        fetchable: phase != Phase::Upcoming,
        score: None,
    }
}
#[test]
fn merge_preserves_ended_replaces_live_and_adds_once() {
    let mut index = Index::default();
    index.merge(vec![
        entry("ended", Phase::Ended, "Original"),
        entry("live", Phase::Upcoming, "Before"),
    ]);
    assert_eq!(
        index.merge(vec![
            entry("ended", Phase::Upcoming, "Changed"),
            entry("live", Phase::Ended, "After"),
            entry("new", Phase::Running, "New")
        ]),
        1
    );
    assert_eq!(index.entries[0], entry("ended", Phase::Ended, "Original"));
    assert_eq!(index.entries[1], entry("live", Phase::Ended, "After"));
    assert_eq!(
        index.merge(vec![entry("new", Phase::Running, "Updated")]),
        0
    );
    assert_eq!(index.entries.len(), 3);
}
#[test]
fn refresh_age_zero_six_force_offline_and_future_clock() {
    let now: jiff::Timestamp = "2026-12-27T12:00:00Z".parse().unwrap();
    let mut index = Index::default();
    assert!(index.needs_refresh(now, 6.0, false, false));
    assert!(!index.needs_refresh(now, 0.0, false, false));
    assert!(index.needs_refresh(now, 0.0, true, false));
    for (last, expected) in [
        ("2026-12-27T06:00:01Z", false),
        ("2026-12-27T06:00:00Z", false),
        ("2026-12-27T05:59:59Z", true),
        ("2026-12-28T00:00:00Z", false),
    ] {
        index.refreshed_at = Some(last.into());
        assert_eq!(
            index.needs_refresh(now, 6.0, false, false),
            expected,
            "{last}"
        );
        assert!(!index.needs_refresh(now, 0.0, false, false));
        assert!(index.needs_refresh(now, 6.0, true, false));
        assert!(!index.needs_refresh(now, 6.0, true, true));
        assert!(!index.needs_refresh(now, 6.0, false, true));
    }
    index.refreshed_at = Some("2026-12-27T11:30:00Z".into());
    assert!(!index.needs_refresh(now, 0.5, false, false));
    assert!(index.needs_refresh(now, 0.25, false, false));
    index.archive_pages_done.extend([1, 3]);
    assert_eq!(index.first_archive_page(), 2);
}

#[derive(Debug)]
struct Directory(std::path::PathBuf);
impl Directory {
    fn new() -> Self {
        let mut random = [0; 16];
        getrandom::fill(&mut random).unwrap();
        let path = std::env::temp_dir().join(format!(
            "cpf-contest-index-{:032x}",
            u128::from_le_bytes(random)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn atomic_replacements_are_whole_with_two_writers_and_leave_no_temps() {
    let dir = Directory::new();
    let path = dir.0.join("contests/atcoder-contest.json");
    assert!(
        Index::load(&path, "atcoder", "contest")
            .unwrap()
            .entries
            .is_empty()
    );
    let mut first = Index::default();
    first.merge(vec![entry("first", Phase::Ended, "First")]);
    first.save(&path).unwrap();
    let mut second = Index::default();
    second.merge(vec![entry("second", Phase::Ended, "Second")]);
    std::thread::scope(|scope| {
        for index in [&first, &second] {
            let path = &path;
            scope.spawn(move || {
                for _ in 0..20 {
                    index.save(path).unwrap();
                }
            });
        }
        for _ in 0..40 {
            let index = Index::load(&path, "atcoder", "contest").unwrap();
            assert_eq!(index.entries.len(), 1);
            assert!(
                ["atcoder:first", "atcoder:second"].contains(&index.entries[0].identity.as_str())
            );
        }
    });
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    assert!(Index::load(&path, "codeforces", "contest").is_err());
    fs::write(&path, b"{\"schema\":2}").unwrap();
    assert!(Index::load(&path, "atcoder", "contest").is_err());
}
