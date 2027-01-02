//! Read-only native file navigation. Selecting a path never imports or writes it.
use crate::query::fuzzy::{Candidate, Pattern};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub label: String,
    pub directory: bool,
}
#[derive(Clone, Debug)]
pub struct Browser {
    pub root: PathBuf,
    pub directory: PathBuf,
    pub query: String,
    pub selected: usize,
    pub entries: Vec<Entry>,
    pub error: String,
}
impl Browser {
    pub fn new(root: PathBuf, directory: PathBuf) -> Self {
        let mut browser = Self {
            root,
            directory,
            query: String::new(),
            selected: 0,
            entries: Vec::new(),
            error: String::new(),
        };
        browser.refresh();
        browser
    }
    pub fn relative(&self, path: &Path) -> String {
        path.strip_prefix(&self.root)
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned()
    }
    pub fn refresh(&mut self) {
        self.entries.clear();
        self.error.clear();
        if let Some(parent) = self.directory.parent() {
            self.entries.push(Entry {
                path: parent.into(),
                label: "..".into(),
                directory: true,
            });
        }
        match std::fs::read_dir(&self.directory) {
            Ok(entries) => {
                let mut children = Vec::new();
                for entry in entries {
                    match entry {
                        Ok(entry) => {
                            let path = entry.path();
                            let directory = path.is_dir();
                            children.push(Entry {
                                path,
                                label: entry.file_name().to_string_lossy().into_owned(),
                                directory,
                            });
                        }
                        Err(error) => self.error = error.to_string(),
                    }
                }
                children.sort_by(|a, b| {
                    (!a.directory, a.label.to_lowercase(), &a.label).cmp(&(
                        !b.directory,
                        b.label.to_lowercase(),
                        &b.label,
                    ))
                });
                self.entries.extend(children);
            }
            Err(error) => self.error = error.to_string(),
        }
        self.selected = 0;
    }
    pub fn visible(&self) -> Vec<usize> {
        let pattern = Pattern::new(&self.query);
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| pattern.score(&Candidate::new(&e.label)).map(|_| i))
            .collect()
    }
    pub fn choose(&mut self) -> Option<PathBuf> {
        let entry = self
            .visible()
            .get(self.selected)
            .map(|i| &self.entries[*i])?;
        if entry.directory {
            self.directory = entry.path.clone();
            self.query.clear();
            self.refresh();
            None
        } else {
            Some(entry.path.clone())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directories_first_parent_navigation_fuzzy_filter_and_native_paths() {
        let root = std::env::temp_dir().join(format!("cpf-browser-{}", std::process::id()));
        std::fs::create_dir_all(root.join("nested")).unwrap();
        std::fs::write(root.join("alpha input.txt"), "x").unwrap();
        std::fs::write(root.join("nested/answer.txt"), "y").unwrap();
        let mut browser = Browser::new(root.clone(), root.clone());
        assert_eq!(browser.entries[0].label, "..");
        assert_eq!(browser.entries[1].label, "nested");
        browser.selected = 1;
        assert!(browser.choose().is_none());
        assert_eq!(browser.directory, root.join("nested"));
        browser.query = "awt".into();
        assert_eq!(browser.visible().len(), 1);
        assert_eq!(browser.choose().unwrap(), root.join("nested/answer.txt"));
        browser.query.clear();
        browser.selected = 0;
        browser.choose();
        assert_eq!(browser.directory, root);
        assert_eq!(
            browser.relative(&root.join("alpha input.txt")),
            "alpha input.txt"
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
