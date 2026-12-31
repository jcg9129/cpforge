//! Schema-first submission records and portable version names.
use std::path::{Path, PathBuf};

use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, value};

use crate::storage::{self, Record};

pub(crate) use crate::jobs::engine::SubmissionFile as File;

#[derive(Debug)]
pub(crate) struct Manifest {
    pub files_pattern: Option<String>,
    pub mapping: Vec<crate::storage::outputs::Output>,
    pub mapping_cap: u64,
    pub id: String,
    pub problem: String,
    pub created_at: String,
    pub language: String,
    pub files: Vec<File>,
    pub stage: Option<Box<StageManifest>>,
}

#[derive(Debug)]
pub(crate) struct StageManifest {
    pub test: Option<ArtifactTest>,
    pub profile: Option<String>,
    pub job: String,
    pub judge: Option<String>,
    pub program: PathBuf,
    pub spec_sha256: String,
    pub version: String,
    pub probe_program: Option<PathBuf>,
    pub inputs: Vec<File>,
    pub solutions: Vec<String>,
    pub primary: Option<String>,
}

#[derive(Debug)]
pub(crate) struct ArtifactTest {
    pub verdict: &'static str,
    pub tests: u32,
    pub score: Option<String>,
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
    pub fn render_bounded(&self) -> Result<Vec<u8>, &'static str> {
        let bytes = self.render();
        if bytes.len() > 1024 * 1024 {
            Err("submission manifest too large")
        } else {
            Ok(bytes)
        }
    }

    pub fn primary(&self) -> Option<&str> {
        match &self.stage {
            Some(stage) => stage.primary.as_deref(),
            None => match self.files.as_slice() {
                [file] => Some(&file.path),
                _ => None,
            },
        }
    }

    pub fn render(&self) -> Vec<u8> {
        let mut doc = DocumentMut::new();
        doc["schema"] = value(1);
        doc["id"] = value(&self.id);
        doc["problem"] = value(&self.problem);
        doc["created_at"] = value(&self.created_at);
        doc["mode"] = value(if self.stage.is_some() {
            "stage"
        } else {
            "source_copy"
        });
        doc["tested"] = value(self.stage.as_ref().is_some_and(|s| s.test.is_some()));
        doc["target_kind"] = value(if self.files_pattern.is_some() {
            "files"
        } else {
            "program"
        });
        if let Some(pattern) = &self.files_pattern {
            doc["files_pattern"] = value(pattern);
            let fingerprint =
                crate::storage::outputs::fingerprint(pattern, self.mapping_cap, &self.mapping)
                    .expect("complete submission mapping");
            doc["inputs_sha256"] = value(super::copy::digest_hex(&fingerprint));
            let mut rows = ArrayOfTables::new();
            for output in &self.mapping {
                let crate::report::SubmittedOutput::Captured { bytes, sha256, .. } = &output.state
                else {
                    unreachable!("complete mapping")
                };
                let mut row = Table::new();
                row["test"] = value(output.test.as_str());
                row["path"] = value(&output.path);
                row["state"] = value("captured");
                row["bytes"] = value(*bytes as i64);
                row["sha256"] = value(super::copy::digest_hex(sha256));
                rows.push(row);
            }
            doc["mapping"] = if rows.is_empty() {
                value(toml_edit::Array::new())
            } else {
                Item::ArrayOfTables(rows)
            };
        } else {
            doc["language"] = value(&self.language);
        }
        if let Some(primary) = self.primary() {
            doc["primary"] = value(primary);
        }
        if let Some(stage) = &self.stage {
            for (key, text) in [
                ("profile", stage.profile.as_ref()),
                ("judge", stage.judge.as_ref()),
            ] {
                if let Some(text) = text {
                    doc[key] = value(text);
                }
            }
            doc["job"] = value(&stage.job);
            if let Some(test) = &stage.test {
                let mut table = Table::new();
                table["verdict"] = value(test.verdict);
                table["tests"] = value(i64::from(test.tests));
                if let Some(score) = &test.score {
                    table["score"] = value(score);
                }
                doc["test"] = Item::Table(table);
            }
            let mut tool = Table::new();
            tool["program"] = native(&stage.program);
            tool["spec_sha256"] = value(&stage.spec_sha256);
            tool["version"] = value(&stage.version);
            if let Some(program) = &stage.probe_program {
                tool["probe_program"] = native(program);
            }
            doc["tool"] = Item::Table(tool);
            let mut solutions = ArrayOfTables::new();
            for path in &stage.solutions {
                let mut entry = Table::new();
                entry["path"] = value(path);
                solutions.push(entry);
            }
            doc["solution"] = if solutions.is_empty() {
                value(toml_edit::Array::new())
            } else {
                Item::ArrayOfTables(solutions)
            };
        }
        if self.stage.is_none() && !self.files.is_empty() {
            // Keep the source-copy reference layout stable: spaced array
            // headings and a final blank line. Its exact byte count is part
            // of the manifest-cap vector, independent of table formatting
            // defaults in toml_edit. Scalar quoting still uses toml_edit.
            use std::fmt::Write as _;
            let mut rendered = doc.to_string();
            for key in ["input", "file"] {
                for file in &self.files {
                    writeln!(
                        rendered,
                        "\n[[ {key} ]]\npath = {}\nsha256 = {}\nbytes = {}",
                        toml_edit::Value::from(file.path.as_str()),
                        toml_edit::Value::from(file.sha256.as_str()),
                        file.bytes,
                    )
                    .expect("writing a manifest string");
                }
            }
            rendered.push('\n');
            return rendered.into_bytes();
        }
        for key in ["input", "file"] {
            let mut entries = ArrayOfTables::new();
            let files = if key == "input" {
                self.stage
                    .as_ref()
                    .map_or(&self.files, |stage| &stage.inputs)
            } else {
                &self.files
            };
            for file in files {
                let mut entry = Table::new();
                entry["path"] = value(&file.path);
                entry["sha256"] = value(&file.sha256);
                entry["bytes"] = value(file.bytes as i64);
                entries.push(entry);
            }
            doc[key] = if entries.is_empty() {
                value(toml_edit::Array::new())
            } else {
                Item::ArrayOfTables(entries)
            };
        }
        doc.to_string().into_bytes()
    }
}

pub(super) fn native(path: &Path) -> Item {
    let mut table = toml_edit::InlineTable::new();
    if let Some(text) = path.to_str() {
        table.insert("text", text.into());
    } else {
        #[cfg(unix)]
        let bytes = crate::report::wire::native_bytes(path.as_os_str());
        #[cfg(windows)]
        let bytes: Vec<_> = {
            use std::os::windows::ffi::OsStrExt;
            path.as_os_str()
                .encode_wide()
                .flat_map(u16::to_le_bytes)
                .collect()
        };
        table.insert("bytes_b64", crate::report::wire::base64(&bytes).into());
    }
    value(table)
}

#[derive(Debug)]
pub(crate) struct Stored {
    pub primary: Option<String>,
    pub files_pattern: Option<String>,
    pub mapping_hash: Option<String>,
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
                "target_kind",
                "files_pattern",
                "mapping",
                "inputs_sha256",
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
        let target_kind = match root.get("target_kind") {
            None => "program",
            Some(item) => item.as_str().ok_or("invalid target kind")?,
        };
        if !matches!(target_kind, "program" | "files") {
            return Err("invalid target kind".into());
        }
        let files_target = target_kind == "files";
        let files_pattern = if files_target {
            let pattern = string(root, "files_pattern")?;
            crate::config::output_only::validate_pattern(&pattern).map_err(str::to_owned)?;
            if root.contains_key("language") || root.contains_key("profile") {
                return Err("file target has a language/profile".into());
            }
            Some(pattern)
        } else {
            crate::names::Identifier::new(string(root, "language")?).map_err(|e| e.to_string())?;
            None
        };
        let mapping_hash = if files_target {
            let hash = string(root, "inputs_sha256")?;
            digest(&hash)?;
            Some(hash)
        } else {
            None
        };
        let mode = string(root, "mode")?;
        let tested = root
            .get("tested")
            .and_then(Item::as_bool)
            .ok_or("missing tested boolean")?;
        let inputs = file_list(root, "input")?;
        let files = file_list(root, "file")?;
        if files.is_empty()
            || files.len() > 256
            || (files_target && files.iter().any(|f| f.bytes > 64 * 1024 * 1024))
            || files
                .iter()
                .try_fold(0_u64, |a, f| a.checked_add(f.bytes))
                .is_none_or(|n| {
                    n > if files_target {
                        256 * 1024 * 1024
                    } else {
                        64 * 1024 * 1024
                    }
                })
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
                    if name == "probe_program" && !tool.contains_key(name) && version == "unpinned"
                    {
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
                let list = match root.get("solution") {
                    Some(Item::ArrayOfTables(list)) => Some(list),
                    Some(item) if item.as_array().is_some_and(|array| array.is_empty()) => None,
                    _ => return Err("missing solution list".into()),
                };
                for entry in list.into_iter().flatten() {
                    keys(entry, &["path"])?;
                    let path = string(entry, "path")?;
                    let equivalent = |a: &str, b: &str| {
                        if cfg!(target_os = "linux") {
                            a == b
                        } else {
                            a.eq_ignore_ascii_case(b)
                        }
                    };
                    if !inputs.iter().any(|f| equivalent(&f.path, &path))
                        || solutions.iter().any(|s: &String| equivalent(s, &path))
                    {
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
                    if !["passed", "scored"].contains(&string(test, "verdict")?.as_str()) {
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
        if files_target {
            if inputs.len() > 256
                || inputs.iter().any(|input| {
                    input.bytes > 64 * 1024 * 1024
                        || input.path.len() > 1024
                        || crate::config::output_only::reserved(&input.path)
                })
                || inputs
                    .iter()
                    .try_fold(0_u64, |total, input| total.checked_add(input.bytes))
                    .is_none_or(|total| total > 256 * 1024 * 1024)
            {
                return Err("invalid captured file-set limits".into());
            }
            let rows = match root.get("mapping") {
                Some(Item::ArrayOfTables(rows)) => Some(rows),
                Some(item) if item.as_array().is_some_and(|array| array.is_empty()) => None,
                _ => return Err("missing mapping".into()),
            };
            if rows.map_or(0, ArrayOfTables::len) != inputs.len() || tested || !solutions.is_empty()
            {
                return Err("invalid file-set manifest".into());
            }
            let mut seen = std::collections::BTreeSet::new();
            for (row, input) in rows.into_iter().flatten().zip(&inputs) {
                keys(row, &["test", "path", "state", "bytes", "sha256"])?;
                let test = string(row, "test")?;
                crate::names::Identifier::new(&test).map_err(|e| e.to_string())?;
                if !seen.insert(crate::names::collision_key(&input.path))
                    || string(row, "state")? != "captured"
                    || string(row, "path")?
                        != files_pattern
                            .as_ref()
                            .expect("files pattern")
                            .replace("{test}", &test)
                    || string(row, "path")? != input.path
                    || string(row, "sha256")? != input.sha256
                    || row
                        .get("bytes")
                        .and_then(Item::as_integer)
                        .and_then(|n| u64::try_from(n).ok())
                        != Some(input.bytes)
                {
                    return Err("invalid captured mapping row".into());
                }
            }
        }
        Ok(Stored {
            primary: root
                .get("primary")
                .and_then(Item::as_str)
                .map(str::to_owned),
            files_pattern,
            mapping_hash,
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
    if table
        .get(key)
        .and_then(Item::as_array)
        .is_some_and(|a| a.is_empty())
    {
        return Ok(Vec::new());
    }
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
