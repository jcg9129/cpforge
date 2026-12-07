//! Live trash settlement. The durable result always precedes fallback moves.
use super::*;

fn present(path: &Path, object: &str) -> Result<bool, Error> {
    match storage::cleanup_inspect(path) {
        Ok(actual) => Ok(actual.object == object),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(io(path, e)),
    }
}

fn result_item(item: &Item, outcome: &str, reason: Option<&str>) -> Value {
    obj([
        ("pass", s(&item.pass)),
        ("tree", s(item.tree)),
        ("path", s(&item.entry.path)),
        ("kind", s(item.entry.kind)),
        ("object", s(&item.entry.object)),
        ("size", u(item.entry.size)),
        ("sha256", opt(item.entry.sha256.as_deref(), s)),
        ("outcome", s(outcome)),
        ("reason", opt(reason, s)),
    ])
}

impl Cleanup<'_> {
    pub(super) fn settle_trash(&mut self, manifest: &serde_json::Value) -> Result<(), Error> {
        self.reconcile_trash(manifest, None)
    }

    pub(super) fn reconcile_trash(
        &mut self,
        manifest: &serde_json::Value,
        marked: Option<String>,
    ) -> Result<(), Error> {
        let items = std::mem::take(&mut self.trash_items);
        if items.is_empty() {
            return Ok(());
        }
        let recovering = marked.is_some();
        let bundle_object = match marked {
            Some(object) => object,
            None => {
                storage::cleanup_inspect(&self.bundle)
                    .map_err(|e| io(&self.bundle, e))?
                    .object
            }
        };
        if !recovering {
            let started = document(
                "archive_trash_started",
                transport::platform(),
                vec![
                    ("created_at", s(&self.time)),
                    ("bundle", native(&self.bundle)),
                    ("object", s(&bundle_object)),
                    ("items", u(items.len() as u64)),
                ],
            )
            .map_err(|e| Error::Internal(e.to_string()))?;
            record(
                self.workspace,
                &self.path.join("trash-started"),
                &encode(&started),
            )?;
            storage::crash::point("archive.trash_marked");
            storage::crash::barrier("archive.trash_marked");
        }

        // Recheck after the marker: a mount or a permission may have changed
        // since the pass's decisions. A failed check never calls the backend.
        let unavailable = storage::trash::available(&self.bundle).err();
        let paths: Vec<_> = items
            .iter()
            .map(|item| child(&self.bundle.join(item.tree), &item.entry.path))
            .collect();
        let mut called = false;
        let mut backend_error = None;
        let mut intact = present(&self.bundle, &bundle_object)?;
        for (item, path) in items.iter().zip(&paths) {
            intact &= present(path, &item.entry.object)?;
        }
        if intact {
            // The backend receives a directory, so every non-directory inside
            // it must be one of the recorded objects before it can be sent.
            let entries = storage::cleanup_inventory(&self.bundle, FIRST_LIMIT)
                .map_err(|e| io(&self.bundle, e))?;
            for entry in entries.iter().filter(|e| e.kind != "dir") {
                intact &= items
                    .iter()
                    .any(|item| entry.path == item.label() && entry.object == item.entry.object);
            }
        }
        if unavailable.is_none() && intact {
            called = true;
            storage::crash::fsync_trace("trash-call", &self.bundle);
            let mut result = storage::trash::delete(&self.bundle, &paths);
            storage::crash::point("archive.trash_called");
            storage::crash::barrier("archive.trash_called");
            // Retry only an intact bundle after a sharing violation. Partial
            // moves, even with this error, must be reconciled first.
            if cfg!(windows)
                && result.as_ref().is_err_and(|e| e.sharing)
                && present(&self.bundle, &bundle_object)?
            {
                let mut intact = true;
                for (item, path) in items.iter().zip(&paths) {
                    intact &= present(path, &item.entry.object)?;
                }
                if intact {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                    // Availability can change during the backoff too.
                    if storage::trash::available(&self.bundle).is_ok() {
                        storage::crash::fsync_trace("trash-call", &self.bundle);
                        result = storage::trash::delete(&self.bundle, &paths);
                        storage::crash::point("archive.trash_called");
                    }
                }
            }
            if let Err(error) = result {
                eprintln!("cpf: trash backend: {}", error.message);
                backend_error = Some(error);
            }
        }

        // Only NotFound means absent. A permission error or another bundle
        // generation cannot establish that the recorded objects reached trash.
        let bundle = match storage::cleanup_inspect(&self.bundle) {
            Ok(actual) => Some(actual),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(io(&self.bundle, e)),
        };
        let moved = bundle.is_none() && (called || recovering);
        let own_bundle = bundle
            .as_ref()
            .is_some_and(|b| b.object == bundle_object && b.kind == "dir");
        if moved && backend_error.is_some() {
            eprintln!("cpf: trash_error_after_move");
        }
        let retained: BTreeSet<_> = manifest["entries"]
            .as_array()
            .expect("validated entries")
            .iter()
            .map(|entry| {
                (
                    entry["tree"].as_str().expect("validated tree"),
                    entry["path"].as_str().expect("validated path"),
                )
            })
            .collect();
        let mut outcomes = Vec::with_capacity(items.len());
        for (item, path) in items.iter().zip(&paths) {
            let fate = if moved {
                (
                    "trash",
                    backend_error.as_ref().map(|_| "trash_error_after_move"),
                )
            } else if own_bundle && present(path, &item.entry.object)? {
                (
                    "fallback",
                    Some(if unavailable.is_some() {
                        "trash_unavailable"
                    } else {
                        "trash_fallback"
                    }),
                )
            } else if bundle.is_some() && !own_bundle {
                ("unsettled", Some("replaced"))
            } else if retained.contains(&(item.tree, item.entry.path.as_str())) {
                ("snapshot_only", Some("trash_unverified"))
            } else {
                ("unsettled", Some("absent_after_trash"))
            };
            outcomes.push(fate);
        }
        let values: Vec<_> = items
            .iter()
            .zip(&outcomes)
            .map(|(item, (outcome, reason))| result_item(item, outcome, *reason))
            .collect();
        if values.iter().any(|v| encode(v).len() > 1_600) {
            return Err(Error::Workspace("trash result item exceeds bound".into()));
        }
        let result = document(
            "archive_trash_result",
            transport::platform(),
            vec![
                ("created_at", s(&self.time)),
                ("bundle", native(&self.bundle)),
                ("cause", opt(unavailable, s)),
                ("items", Value::Array(values)),
            ],
        )
        .map_err(|e| Error::Internal(e.to_string()))?;
        let bytes = encode(&result);
        if bytes.len() > 1_048_576 + FIRST_LIMIT * 1_600 {
            return Err(Error::Workspace("trash result exceeds bound".into()));
        }
        record(self.workspace, &self.path.join("trash-result.json"), &bytes)?;
        storage::crash::point("archive.trash_result");
        storage::crash::barrier("archive.trash_result");
        self.trash_outcomes(items, outcomes)?;
        prune(&self.path.join("trash"))?;
        Ok(())
    }
}
