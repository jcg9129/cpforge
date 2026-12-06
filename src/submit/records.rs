//! Schema-first submission records and portable version names.
use std::path::{Path, PathBuf};

use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, value};

use crate::storage::{self, Record};

#[derive(Clone, Debug)]
pub(crate) struct File {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Debug)]
pub(crate) struct Manifest {
    pub id: String,
    pub problem: String,
    pub created_at: String,
    pub language: String,
    pub files: Vec<File>,
}

pub(crate) fn relative(root: &Path, path: &str) -> PathBuf {
    path.split('/').fold(root.to_owned(), |p, c| p.join(c))
}

pub(crate) fn version_id() -> Result<(String, String), crate::error::Error> {
    let time = crate::report::wire::timestamp(std::time::SystemTime::now())
        .map_err(|e| crate::error::Error::Workspace(e.to_string()))?;
    let mut random = [0; 4];
    getrandom::fill(&mut random).map_err(|e| crate::error::Error::Workspace(e.to_string()))?;
    let stamp: String = time
        .chars()
        .filter(|c| !matches!(c, '-' | ':' | '.'))
        .collect();
    let id = format!("v-{stamp}-{:08x}", u32::from_le_bytes(random));
    Ok((id, time))
}

pub(crate) fn valid_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    if bytes.len() != 30
        || !id.starts_with("v-")
        || bytes[20] != b'Z'
        || bytes[21] != b'-'
        || bytes[10] != b'T'
        || !bytes[2..10]
            .iter()
            .chain(&bytes[11..20])
            .all(u8::is_ascii_digit)
        || !bytes[22..]
            .iter()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c))
    {
        return false;
    }
    let stamp = format!(
        "{}-{}-{}T{}:{}:{}.{}Z",
        &id[2..6],
        &id[6..8],
        &id[8..10],
        &id[11..13],
        &id[13..15],
        &id[15..17],
        &id[17..20]
    );
    // The compact timestamp has 8 date, 6 time and 3 fractional digits.
    &id[15..17] <= "59" && stamp.parse::<jiff::Timestamp>().is_ok()
}

pub(crate) fn read_current(path: &Path) -> Record<String, String> {
    storage::read_tool_record(path, 1, |doc| {
        if doc
            .iter()
            .any(|(key, _)| !["schema", "version"].contains(&key))
        {
            return Err("unknown current key".into());
        }
        let id = doc
            .get("version")
            .and_then(Item::as_str)
            .ok_or("missing version")?;
        if !valid_id(id) {
            return Err("invalid version id".into());
        }
        Ok(id.to_owned())
    })
}

impl Manifest {
    pub fn render(&self) -> Vec<u8> {
        let mut doc = DocumentMut::new();
        doc["schema"] = value(1);
        doc["id"] = value(&self.id);
        doc["problem"] = value(&self.problem);
        doc["created_at"] = value(&self.created_at);
        doc["mode"] = value("source_copy");
        doc["tested"] = value(false);
        doc["language"] = value(&self.language);
        if let [file] = self.files.as_slice() {
            doc["primary"] = value(&file.path);
        }
        for key in ["input", "file"] {
            let mut entries = ArrayOfTables::new();
            for file in &self.files {
                let mut entry = Table::new();
                entry["path"] = value(&file.path);
                entry["sha256"] = value(&file.sha256);
                entry["bytes"] = value(file.bytes as i64);
                entries.push(entry);
            }
            doc[key] = Item::ArrayOfTables(entries);
        }
        doc.to_string().into_bytes()
    }
}

#[derive(Debug)]
pub(crate) struct Stored {
    pub id: String,
    pub problem: String,
    pub mode: String,
    pub tested: bool,
    pub inputs: Vec<File>,
    pub solutions: Vec<String>,
    pub files: Vec<File>,
}

pub(crate) fn read_manifest(directory: &Path) -> Record<Stored, String> {
    storage::read_tool_record(directory.join("manifest.toml"), 1, |doc| {
        let root = doc.as_table();
        keys(
            root,
            &[
                "schema",
                "id",
                "problem",
                "created_at",
                "mode",
                "tested",
                "language",
                "profile",
                "job",
                "judge",
                "tool",
                "input",
                "solution",
                "file",
                "primary",
                "test",
            ],
        )?;
        let id = string(root, "id")?;
        if !valid_id(&id) || directory.file_name().and_then(|s| s.to_str()) != Some(id.as_str()) {
            return Err("manifest id differs from directory name or is invalid".into());
        }
        let problem = string(root, "problem")?;
        crate::names::ProblemIdentity::parse(&problem).map_err(|e| e.to_string())?;
        let time = string(root, "created_at")?;
        if !valid_time(&time) {
            return Err("created_at must be a UTC millisecond timestamp".into());
        }
        crate::names::Identifier::new(string(root, "language")?).map_err(|e| e.to_string())?;
        let mode = string(root, "mode")?;
        let tested = root
            .get("tested")
            .and_then(Item::as_bool)
            .ok_or("missing tested boolean")?;
        let inputs = file_list(root, "input")?;
        let files = file_list(root, "file")?;
        if files.is_empty()
            || files.len() > 256
            || files
                .iter()
                .try_fold(0_u64, |a, f| a.checked_add(f.bytes))
                .is_none_or(|n| n > 64 * 1024 * 1024)
        {
            return Err("invalid artifact count or size".into());
        }
        if let Some(primary) = root.get("primary") {
            let primary = primary.as_str().ok_or("primary must be a string")?;
            if !files.iter().any(|f| f.path == primary) {
                return Err("primary is not an artifact".into());
            }
        }
        let mut solutions = Vec::new();
        match mode.as_str() {
            "source_copy" => {
                if tested
                    || ["profile", "job", "judge", "tool", "test", "solution"]
                        .iter()
                        .any(|k| root.contains_key(k))
                    || inputs.len() != files.len()
                    || inputs.iter().zip(&files).any(|(a, b)| {
                        a.path != b.path || a.sha256 != b.sha256 || a.bytes != b.bytes
                    })
                {
                    return Err("invalid source-copy manifest".into());
                }
                let primary = root.get("primary").and_then(Item::as_str);
                if primary
                    != match files.as_slice() {
                        [f] => Some(f.path.as_str()),
                        _ => None,
                    }
                {
                    return Err("invalid source-copy primary".into());
                }
            }
            "stage" => {
                crate::storage::job::JobId::parse(&string(root, "job")?)
                    .map_err(|e| e.to_string())?;
                for key in ["profile", "judge"] {
                    if root.contains_key(key) {
                        crate::names::Identifier::new(string(root, key)?)
                            .map_err(|e| e.to_string())?;
                    }
                }
                let tool = root
                    .get("tool")
                    .and_then(Item::as_table)
                    .ok_or("missing tool table")?;
                keys(
                    tool,
                    &["program", "spec_sha256", "version", "probe_program"],
                )?;
                digest(&string(tool, "spec_sha256")?)?;
                let version = string(tool, "version")?;
                if version.len() > 256 || version.contains(['\r', '\n']) {
                    return Err("invalid tool version".into());
                }
                for name in ["program", "probe_program"] {
                    if name == "probe_program" && version == "unpinned" {
                        if tool.contains_key(name) {
                            return Err("unpinned tool has a probe program".into());
                        }
                        continue;
                    }
                    let native = tool
                        .get(name)
                        .and_then(Item::as_table_like)
                        .ok_or("missing native tool path")?;
                    let text = native.get("text").and_then(Item::as_str);
                    let raw = native.get("bytes_b64").and_then(Item::as_str);
                    if native.len() != 1 || (text.is_none() == raw.is_none()) {
                        return Err("invalid native tool path".into());
                    }
                    if let Some(raw) = raw {
                        crate::report::wire::decode_base64(raw).map_err(|e| e.to_string())?;
                    }
                }
                let list = root
                    .get("solution")
                    .and_then(Item::as_array_of_tables)
                    .ok_or("missing solution list")?;
                for entry in list {
                    keys(entry, &["path"])?;
                    let path = string(entry, "path")?;
                    if !inputs.iter().any(|f| f.path == path) || solutions.contains(&path) {
                        return Err("invalid solution list".into());
                    }
                    solutions.push(path);
                }
                if tested {
                    let test = root
                        .get("test")
                        .and_then(Item::as_table)
                        .ok_or("missing test table")?;
                    keys(test, &["verdict", "tests", "score"])?;
                    if !["passed", "score"].contains(&string(test, "verdict")?.as_str()) {
                        return Err("ineligible test verdict".into());
                    }
                    if test
                        .get("tests")
                        .and_then(Item::as_integer)
                        .is_none_or(|n| n < 0)
                    {
                        return Err("invalid test count".into());
                    }
                    if let Some(score) = test.get("score") {
                        score.as_str().ok_or("score must be a string")?;
                    }
                } else if root.contains_key("test") {
                    return Err("untested manifest has test results".into());
                }
            }
            _ => return Err("invalid submission mode".into()),
        }
        Ok(Stored {
            id,
            problem,
            mode,
            tested,
            inputs,
            solutions,
            files,
        })
    })
}

fn keys(table: &Table, allowed: &[&str]) -> Result<(), String> {
    if table.iter().any(|(k, _)| !allowed.contains(&k)) {
        return Err("unknown manifest key".into());
    }
    Ok(())
}
fn string(table: &Table, key: &str) -> Result<String, String> {
    table
        .get(key)
        .and_then(Item::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("missing or invalid {key}"))
}
fn digest(text: &str) -> Result<(), String> {
    if text.len() != 64
        || !text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("invalid sha256".into());
    }
    Ok(())
}
fn file_list(table: &Table, key: &str) -> Result<Vec<File>, String> {
    let entries = table
        .get(key)
        .and_then(Item::as_array_of_tables)
        .ok_or_else(|| format!("missing {key} list"))?;
    let mut files: Vec<File> = Vec::with_capacity(entries.len());
    for entry in entries {
        keys(entry, &["path", "sha256", "bytes"])?;
        let path = string(entry, "path")?;
        if path
            .split('/')
            .any(|component| crate::names::PortableComponent::new(component).is_err())
            || files.iter().any(|f| f.path == path)
        {
            return Err("invalid or duplicate file path".into());
        }
        let sha256 = string(entry, "sha256")?;
        digest(&sha256)?;
        let bytes = entry
            .get("bytes")
            .and_then(Item::as_integer)
            .and_then(|n| u64::try_from(n).ok())
            .ok_or("invalid file size")?;
        files.push(File {
            path,
            sha256,
            bytes,
        });
    }
    Ok(files)
}

fn valid_time(time: &str) -> bool {
    let b = time.as_bytes();
    b.len() == 24
        && b.iter().enumerate().all(|(i, b)| match i {
            4 | 7 => *b == b'-',
            10 => *b == b'T',
            13 | 16 => *b == b':',
            19 => *b == b'.',
            23 => *b == b'Z',
            _ => b.is_ascii_digit(),
        })
        && &time[17..19] <= "59"
        && time.parse::<jiff::Timestamp>().is_ok()
}
