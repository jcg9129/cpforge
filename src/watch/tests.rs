use super::*;

#[derive(Debug)]
struct Fake {
    now: Instant,
    files: Snapshot,
    unreadable: Option<PathBuf>,
}
impl Fake {
    fn new() -> Self {
        Self {
            now: Instant::now(),
            files: Snapshot::new(),
            unreadable: None,
        }
    }
    fn put(&mut self, path: &str, kind: u8, revision: u64) {
        self.files.insert(
            path.split('/').collect(),
            Stamp {
                len: if kind == 1 { 0 } else { revision },
                modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(revision)),
                identity: Some((1, revision)),
                kind,
            },
        );
    }
    fn advance(&mut self, milliseconds: u64) {
        self.now += Duration::from_millis(milliseconds);
    }
}
impl Source for Fake {
    fn now(&self) -> Instant {
        self.now
    }
    fn metadata(&self, path: &Path) -> io::Result<Option<Stamp>> {
        if self.unreadable.as_deref() == Some(path) {
            return Err(io::Error::other("unreadable"));
        }
        Ok(self.files.get(path).cloned())
    }
    fn entries(
        &self,
        path: &Path,
        visit: &mut dyn FnMut(PathBuf) -> io::Result<()>,
    ) -> io::Result<()> {
        for child in self
            .files
            .keys()
            .filter(|child| child.parent() == Some(path))
        {
            visit(child.clone())?;
        }
        Ok(())
    }
}
fn watcher(source: Fake, paths: &[&str], excluded: &[&str]) -> Poller<Fake> {
    Poller::new(
        paths.iter().map(|path| path.split('/').collect()).collect(),
        excluded
            .iter()
            .map(|path| path.split('/').collect())
            .collect(),
        source,
    )
    .unwrap()
}
fn stable(watcher: &mut Poller<Fake>) -> Change {
    assert_eq!(watcher.poll().unwrap(), None);
    watcher.source.advance(200);
    watcher.poll().unwrap().unwrap()
}

#[test]
fn debounce_resets_until_metadata_is_stable_and_reports_only_once() {
    let mut source = Fake::new();
    source.put("main", 2, 1);
    let mut w = watcher(source, &["main"], &[]);
    w.source.put("main", 2, 2);
    assert_eq!(w.poll().unwrap(), None);
    w.source.advance(199);
    assert_eq!(w.poll().unwrap(), None);
    w.source.put("main", 2, 3);
    assert_eq!(w.poll().unwrap(), None);
    w.source.advance(199);
    assert_eq!(w.poll().unwrap(), None);
    w.source.advance(1);
    assert_eq!(
        w.poll().unwrap().unwrap(),
        Change {
            paths: vec!["main".into()],
            total: 1
        }
    );
    w.source.advance(1000);
    assert_eq!(w.poll().unwrap(), None);
}

#[test]
fn consuming_pending_rerun_acknowledges_debouncing_edits_but_preserves_later_edits() {
    for unpolled_edit in [false, true] {
        let mut source = Fake::new();
        source.put("main", 2, 1);
        let mut w = watcher(source, &["main"], &[]);
        // The first job is still running when this edit queues a rerun.
        w.source.put("main", 2, 2);
        let pending = stable(&mut w);
        assert_eq!(pending.paths, vec![PathBuf::from("main")]);

        // Another edit is still debouncing when that job finishes.
        w.source.put("main", 2, 3);
        assert_eq!(w.poll().unwrap(), None);
        w.source.advance(100);
        assert!(w.candidate.is_some());
        if unpolled_edit {
            w.source.put("main", 2, 4);
        }
        // Consuming the pending rerun must baseline the current snapshot,
        // including any edit newer than the debounce candidate.
        w.acknowledge().unwrap();
        assert!(w.candidate.is_none());
        assert_eq!(w.committed, w.source.files);
        w.source.advance(1000);
        assert_eq!(w.poll().unwrap(), None);
        w.source.advance(1000);
        assert_eq!(w.poll().unwrap(), None);

        // An edit after acknowledgement still queues the next rerun.
        w.source.put("main", 2, 5);
        assert_eq!(stable(&mut w).paths, vec![PathBuf::from("main")]);
        assert_eq!(w.poll().unwrap(), None);
    }
}

#[test]
fn atomic_rename_and_delete_create_are_one_path_change() {
    for missing_first in [false, true] {
        let mut source = Fake::new();
        source.put("main", 2, 1);
        let mut w = watcher(source, &["main"], &[]);
        if missing_first {
            w.source.files.remove(Path::new("main"));
            assert_eq!(w.poll().unwrap(), None);
            w.source.advance(100);
        }
        // Same size and timestamp, but a replacement inode.
        if let Some(stamp) = w.source.files.get_mut(Path::new("main")) {
            stamp.identity = Some((1, 2));
        }
        if missing_first {
            w.source.put("main", 2, 2);
        }
        assert_eq!(
            stable(&mut w),
            Change {
                paths: vec!["main".into()],
                total: 1
            }
        );
        assert_eq!(w.poll().unwrap(), None);
    }
}

#[test]
fn briefly_missing_restored_file_is_not_a_deletion_but_stable_missing_is() {
    let mut source = Fake::new();
    source.put("main", 2, 1);
    let mut w = watcher(source, &["main"], &[]);
    let stamp = w.source.files.remove(Path::new("main")).unwrap();
    assert_eq!(w.poll().unwrap(), None);
    w.source.advance(150);
    w.source.files.insert("main".into(), stamp);
    assert_eq!(w.poll().unwrap(), None);
    w.source.advance(1000);
    assert_eq!(w.poll().unwrap(), None);
    w.source.files.clear();
    assert_eq!(stable(&mut w).paths, vec![PathBuf::from("main")]);
}

#[test]
fn recursive_directories_new_files_and_type_changes_are_seen() {
    let mut source = Fake::new();
    source.put("src", 1, 1);
    source.put("src/nested", 1, 2);
    source.put("src/nested/main", 2, 3);
    let mut w = watcher(source, &["src"], &[]);
    w.source.put("src/nested/new", 2, 4);
    assert_eq!(
        stable(&mut w).paths,
        vec![Path::new("src").join("nested").join("new")]
    );
    w.source.put("src/nested/main", 3, 3);
    assert_eq!(stable(&mut w).total, 1);
    w.source.put("src/nested/main", 2, 4);
    assert_eq!(stable(&mut w).total, 1);
    w.source.put("absent", 2, 5);
    // A missing explicit path is watched too.
    let mut missing = watcher(Fake::new(), &["later"], &[]);
    missing.source.put("later", 2, 1);
    assert_eq!(stable(&mut missing).total, 1);
}

#[test]
fn storage_outputs_caches_and_all_editor_temporary_patterns_are_excluded() {
    let mut source = Fake::new();
    source.put("p", 1, 1);
    let mut w = watcher(source, &["p"], &["p/build", "p/cache"]);
    for path in [
        "p/a~",
        "p/.a.swp",
        "p/.a.swx",
        "p/4913",
        "p/#a#",
        "p/.#a",
        "p/.cpforge",
        "p/build",
        "p/cache",
    ] {
        w.source.put(path, 1, 2);
        w.source.put(&format!("{path}/ignored"), 2, 3);
    }
    assert_eq!(w.poll().unwrap(), None);
    w.source.advance(1000);
    assert_eq!(w.poll().unwrap(), None);
    w.source.put("p/kept.swp", 2, 4);
    assert_eq!(stable(&mut w).paths, vec![Path::new("p").join("kept.swp")]);
}

#[test]
fn scan_limit_and_changed_path_list_are_bounded() {
    let mut source = Fake::new();
    source.put("p", 1, 0);
    for index in 0..MAX_ENTRIES - 1 {
        // A bare numeric name would include the excluded editor file "4913".
        source.put(&format!("p/file-{index}"), 2, 1);
    }
    let mut w = watcher(source, &["p"], &[]);
    assert_eq!(w.committed.len(), MAX_ENTRIES); // Root plus its children.
    for index in 0..MAX_ENTRIES - 1 {
        w.source.put(&format!("p/file-{index}"), 2, 2);
    }
    let change = stable(&mut w);
    assert_eq!(change.total, MAX_ENTRIES - 1);
    assert_eq!(change.paths.len(), MAX_CHANGED_PATHS);
    w.source.put("p/overflow", 2, 2);
    assert!(
        w.poll()
            .unwrap_err()
            .to_string()
            .contains("watch set is too large")
    );
    let source = Fake::new();
    let roots = (0..=MAX_ENTRIES)
        .map(|i| PathBuf::from(i.to_string()))
        .collect();
    assert!(
        Poller::new(roots, Vec::new(), source)
            .unwrap_err()
            .to_string()
            .contains("too large")
    );
}

#[test]
fn incomplete_scan_is_an_error_and_never_a_deletion() {
    let mut source = Fake::new();
    source.put("main", 2, 1);
    let mut w = watcher(source, &["main"], &[]);
    w.source.unreadable = Some("main".into());
    assert!(w.poll().is_err());
    w.source.advance(1000);
    w.source.unreadable = None;
    assert_eq!(w.poll().unwrap(), None);
}

#[test]
fn changing_roots_preserves_pending_edits_and_baselines_new_declarations() {
    let mut source = Fake::new();
    source.put("main", 2, 1);
    let mut w = watcher(source, &["main"], &[]);
    w.source.put("main", 2, 2);
    assert_eq!(w.poll().unwrap(), None);
    w.source.put("new", 2, 3);
    w.set_paths(
        [PathBuf::from("main"), PathBuf::from("new")].into(),
        Vec::new(),
    )
    .unwrap();
    w.source.advance(200);
    assert_eq!(
        w.poll().unwrap().unwrap().paths,
        vec![PathBuf::from("main")]
    );
    assert_eq!(w.poll().unwrap(), None);
    w.source.put("new", 2, 4);
    assert_eq!(stable(&mut w).paths, vec![PathBuf::from("new")]);
}

#[test]
fn length_mtime_and_identity_independently_trigger_changes() {
    for field in 0..3 {
        let mut source = Fake::new();
        source.put("main", 2, 1);
        let mut w = watcher(source, &["main"], &[]);
        let stamp = w.source.files.get_mut(Path::new("main")).unwrap();
        match field {
            0 => stamp.len += 1,
            1 => stamp.modified = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(9)),
            _ => stamp.identity = Some((1, 9)),
        }
        assert_eq!(stable(&mut w).total, 1);
    }
}

#[test]
fn links_are_not_traversed_and_overlapping_roots_are_deduplicated() {
    let mut source = Fake::new();
    source.put("p", 1, 0);
    source.put("p/link", 3, 1);
    source.put("p/link/hidden", 2, 1);
    source.put("p/main", 2, 1);
    let mut w = watcher(source, &["p", "p/main"], &[]);
    w.source.put("p/link/hidden", 2, 2);
    assert_eq!(w.poll().unwrap(), None);
    w.source.put("p/main", 2, 2);
    assert_eq!(stable(&mut w).total, 1);
}
