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
    pub contest_layout: String,
    pub values: Vec<(&'static str, String)>,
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
                    .map(crate::human::diagnostic_message)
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
            roots.first().cloned().ok_or_else(|| {
                Error::Config(
                    "no archive folder is set; pass --to <dir> or set archive.roots in your config"
                        .into(),
                )
            })?
        };
        Ok(Self {
            roots,
            root,
            values: Vec::new(),
            contest_layout: get("contest_layout")
                .and_then(EffectiveNode::string)
                .unwrap_or("{site}/contests/{contest_id}")
                .into(),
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
    applying: bool,
) -> Result<(PathBuf, String), Error> {
    if matches!(std::fs::symlink_metadata(&settings.root), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
    {
        return Err(Error::Workspace(format!(
            "archive folder {} must exist; create it before running cpf archive",
            crate::human::path(&settings.root)
        )));
    }
    let root = storage::resolve_archive_root(workspace, &settings.root)?;
    // An interrupted first use is completed only by apply, under the root
    // lock. Both modes still refuse an existing malformed or newer record.
    storage::validate_archive_marker(&root, applying)?;
    let (site, native) = identity.split_once(':').expect("validated identity");
    let layout = render_values(&settings.layout, site, native, &settings.values)?;
    storage::check_archive_layout(&root, &layout)?;
    Ok((root, layout))
}

#[cfg(test)]
pub(super) fn render(template: &str, site: &str, native: &str) -> Result<String, Error> {
    render_values(template, site, native, &[])
}

fn render_values(
    template: &str,
    site: &str,
    native: &str,
    values: &[(&str, String)],
) -> Result<String, Error> {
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
                "contest_id" | "label" | "contest_date_year" => values
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.as_str())
                    .ok_or_else(|| Error::Config(format!("layout_value_missing: {name}")))?,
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
    if segments.len() > super::payload::LAYOUT_COMPONENTS
        || path.len() > super::payload::PATH_BYTES
        || template.len() > super::payload::PATH_BYTES
    {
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
