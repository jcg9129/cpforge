use std::path::{Path, PathBuf};

use crate::config::{EffectiveNode, LoadedConfig, TypedValue};
use crate::error::Error;
use crate::names::PortableComponent;
use crate::storage;

#[derive(Debug)]
pub(super) struct Settings {
    pub roots: Vec<PathBuf>,
    pub root: PathBuf,
    pub layout: String,
    pub keep: Vec<String>,
    pub discard: Vec<String>,
    pub profile: Option<String>,
    pub cleanup: String,
    pub on_existing: String,
}

fn strings(node: Option<&EffectiveNode>) -> Vec<String> {
    node.and_then(EffectiveNode::array)
        .unwrap_or_default()
        .iter()
        .filter_map(EffectiveNode::string)
        .map(str::to_owned)
        .collect()
}
fn path(node: &EffectiveNode) -> Result<PathBuf, Error> {
    match &node.typed {
        Some(TypedValue::Path(path)) => Ok(path.clone()),
        _ => Err(Error::Config("archive root has no resolved path".into())),
    }
}

/// CLI roots have the same grammar as configuration roots, and retain native home names.
pub(super) fn root_path(value: &Path, home: Option<&Path>) -> Result<PathBuf, Error> {
    if value.is_absolute() {
        return Ok(value.to_owned());
    }
    if let Ok(tail) = value.strip_prefix("~") {
        // Only the explicit ~/ form is accepted, never ~ or ~other.
        if value.as_os_str().as_encoded_bytes().starts_with(b"~/") {
            let home = home.filter(|p| p.is_absolute()).ok_or_else(|| {
                Error::Config("archive root needs an absolute home directory".into())
            })?;
            return Ok(home.join(tail));
        }
    }
    Err(Error::Config(
        "archive root must be absolute or start with ~/".into(),
    ))
}

impl Settings {
    pub fn load(
        loaded: &LoadedConfig,
        args: &crate::cli::ArchiveArgs,
        home: Option<&Path>,
    ) -> Result<Self, Error> {
        if loaded.has_errors() {
            return Err(Error::Config(
                loaded
                    .diagnostics()
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("\n"),
            ));
        }
        let base = loaded.merged().at(&["archive"]);
        let get = |key| base.and_then(|n| n.get(key));
        let profile = args
            .keep_profile
            .as_deref()
            .map(|name| {
                get("profiles")
                    .and_then(|n| n.get(name))
                    .ok_or_else(|| Error::Config(format!("unknown archive keep profile {name}")))
            })
            .transpose()?;
        let effective = |key| profile.and_then(|n| n.get(key)).or_else(|| get(key));
        let keep = strings(effective("keep"));
        let discard = strings(effective("discard"));
        // Lists can overlap after merging layers or after profile replacement too.
        if keep.iter().any(|c| discard.contains(c)) {
            return Err(Error::Config(
                "a class cannot appear in both keep and discard".into(),
            ));
        }
        let roots = get("roots")
            .and_then(EffectiveNode::array)
            .unwrap_or_default()
            .iter()
            .map(path)
            .collect::<Result<Vec<_>, _>>()?;
        let root = if let Some(to) = &args.to {
            root_path(to, home)?
        } else if let Some(default) = get("default_root") {
            path(default)?
        } else {
            roots
                .first()
                .cloned()
                .ok_or_else(|| Error::Config("no archive root".into()))?
        };
        Ok(Self {
            roots,
            root,
            keep,
            discard,
            profile: args.keep_profile.clone(),
            layout: get("layout")
                .and_then(EffectiveNode::string)
                .unwrap_or("{site}/{problem_id}")
                .into(),
            cleanup: args.cleanup.clone().unwrap_or_else(|| {
                effective("cleanup")
                    .and_then(EffectiveNode::string)
                    .unwrap_or("trash")
                    .into()
            }),
            on_existing: args.on_existing.clone().unwrap_or_else(|| {
                get("on_existing")
                    .and_then(EffectiveNode::string)
                    .unwrap_or("error")
                    .into()
            }),
        })
    }
    pub fn decision(&self, class: &str) -> &'static str {
        match class {
            "metadata" | "fetch" | "other" => "keep",
            "submit" if !self.keep.iter().any(|c| c == "submit") => "omit",
            _ if self.discard.iter().any(|c| c == class) => "discard",
            _ => "keep",
        }
    }
}

pub(super) fn destination(
    workspace: &Path,
    settings: &Settings,
    identity: &str,
) -> Result<(PathBuf, String), Error> {
    let root = std::fs::canonicalize(&settings.root)
        .map(|p| storage::paths::plain(&p))
        .map_err(|e| Error::Workspace(format!("{}: {e}", settings.root.display())))?;
    if !root.is_dir() {
        return Err(Error::Workspace("archive root is not a directory".into()));
    }
    if root.starts_with(workspace) || workspace.starts_with(&root) {
        return Err(Error::Workspace("root_overlap".into()));
    }
    let marker = root.join(".cpforge-archive");
    let marker_exists = match std::fs::symlink_metadata(&marker) {
        Ok(_) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(Error::Workspace(e.to_string())),
    };
    if marker_exists {
        storage::checked_path(&root, &marker, false)?;
        let record = storage::checked_path(&root, &marker.join("root.toml"), false)?;
        if !matches!(
            storage::read_tool_record(record, 1, |doc| {
                if doc.iter().any(|(key, _)| key != "schema") {
                    return Err("unknown root field");
                }
                Ok(())
            }),
            storage::Record::Valid(())
        ) {
            return Err(Error::Workspace("invalid archive root.toml".into()));
        }
    }
    let (site, native) = identity.split_once(':').expect("validated identity");
    let layout = render(&settings.layout, site, native)?;
    let mut parent = root.clone();
    for segment in layout.split('/') {
        match std::fs::read_dir(&parent) {
            Ok(entries) => {
                for entry in entries {
                    let entry = entry.map_err(|e| Error::Workspace(e.to_string()))?;
                    if crate::names::collides_with_native(segment, &entry.file_name())
                        && entry.file_name() != segment
                    {
                        return Err(Error::Workspace(format!(
                            "layout_collision: {}",
                            entry.path().display()
                        )));
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(Error::Workspace(format!("{}: {e}", parent.display()))),
        }
        parent.push(segment);
        match std::fs::symlink_metadata(&parent) {
            Ok(meta) if storage::is_link(&meta) || !meta.is_dir() => {
                return Err(Error::Workspace(format!(
                    "link_in_destination: {}",
                    parent.display()
                )));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(Error::Workspace(e.to_string())),
        }
    }
    Ok((root, layout))
}

pub(super) fn render(template: &str, site: &str, native: &str) -> Result<String, Error> {
    let mut segments = Vec::new();
    for segment in template.split('/') {
        let mut expanded = String::new();
        let mut rest = segment;
        while let Some((literal, tail)) = rest.split_once('{') {
            expanded.push_str(literal);
            let (name, tail) = tail
                .split_once('}')
                .ok_or_else(|| Error::Config("invalid archive layout".into()))?;
            expanded.push_str(match name {
                "site" => site,
                "problem_id" => native,
                "contest_id" | "label" | "contest_date_year" => {
                    return Err(Error::Config(format!("layout_value_missing: {name}")));
                }
                _ => {
                    return Err(Error::Config(format!(
                        "invalid archive layout placeholder: {name}"
                    )));
                }
            });
            rest = tail;
        }
        expanded.push_str(rest);
        PortableComponent::new(expanded.clone())
            .map_err(|e| Error::Config(format!("invalid archive layout: {e}")))?;
        if expanded.starts_with('.') {
            return Err(Error::Config("invalid archive layout: leading dot".into()));
        }
        segments.push(expanded);
    }
    let path = segments.join("/");
    if segments.len() > 8 || path.len() > 1024 || template.len() > 1024 {
        return Err(Error::Config(
            "invalid archive layout: path too long".into(),
        ));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layout_vectors_validate_values_without_rewriting() {
        assert_eq!(
            render("{site}/{problem_id}", "atcoder", "abc400_a").unwrap(),
            "atcoder/abc400_a"
        );
        for value in [
            "CON", "con.txt", "a.", "a ", "a/b", "a\\b", "a:b", "C:", "\\\\x", ".hidden", "\u{1}",
        ] {
            assert!(
                render("{site}/{problem_id}", "atcoder", value).is_err(),
                "{value:?}"
            );
        }
        assert!(render("{site}/{problem_id}", "atcoder", &"x".repeat(256)).is_err());
        for layout in [
            "{snapshot_id}",
            "{tags}",
            "{title}",
            "a//b",
            "a/b/c/d/e/f/g/h/i",
            "{label}",
        ] {
            assert!(render(layout, "atcoder", "abc400_a").is_err(), "{layout}");
        }
    }
}
