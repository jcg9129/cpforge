//! Pure encoding over copied bytes and composed, unexpanded role settings.
//! Freezing and status are responsible for supplying the corresponding inputs.
use super::{HashWriter, bytes, count, encode_build, path_bytes};
use crate::config::StagePlan;
use crate::report::{CheckConfig, JudgeProfile, SeedMode, wire};
use sha2::{Digest, Sha256};
use std::io::{self, Write};
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct JudgeFingerprintFile {
    pub path: PathBuf,
    pub copied_bytes: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct JudgeFingerprintBuilt {
    pub sources: Vec<PathBuf>,
    pub support_files: Vec<PathBuf>,
    pub assets: Vec<PathBuf>,
    pub language: String,
    pub entry: Option<String>,
    pub build: Option<StagePlan>,
    pub run: StagePlan,
}

#[derive(Clone, Debug)]
pub enum JudgeFingerprintOrigin {
    Built(Box<JudgeFingerprintBuilt>),
    Prebuilt {
        program: PathBuf,
        assets: Vec<PathBuf>,
    },
}

#[derive(Clone, Debug)]
pub struct JudgeFingerprintRole {
    pub profile: JudgeProfile,
    pub files: Vec<JudgeFingerprintFile>,
    pub origin: JudgeFingerprintOrigin,
    /// Declared overrides, distinct from defaults in the composed stages.
    pub deadline_us: Option<u64>,
    pub stdout_cap: Option<u64>,
    pub stderr_cap: Option<u64>,
    pub seed: SeedMode,
}

impl JudgeFingerprintRole {
    /// The same composed, unexpanded settings for freeze and read-only status.
    pub(crate) fn from_spec(spec: &crate::config::RoleSpec) -> Self {
        use crate::config::{RoleInput, Sourced, TargetPlan};
        let paths = |paths: &[Sourced<String>]| -> Vec<PathBuf> {
            paths.iter().map(|p| p.value.split('/').collect()).collect()
        };
        let origin = match &spec.input {
            RoleInput::Built(b) => {
                let target = Box::new(TargetPlan::for_role(spec));
                JudgeFingerprintOrigin::Built(Box::new(JudgeFingerprintBuilt {
                    sources: paths(&b.sources),
                    support_files: paths(&b.support_files),
                    assets: paths(&spec.assets),
                    language: b.language.value.clone(),
                    entry: b.entry.as_ref().map(|e| e.value.clone()),
                    build: target.build.clone(),
                    run: target.run.clone(),
                }))
            }
            RoleInput::Prebuilt(p) => JudgeFingerprintOrigin::Prebuilt {
                program: p.program.value.split('/').collect(),
                assets: paths(&spec.assets),
            },
        };
        Self {
            profile: spec.profile.value,
            files: Vec::new(),
            origin,
            deadline_us: spec.deadline_ms.as_ref().map(|d| d.value * 1000),
            stdout_cap: spec.stdout_cap.as_ref().map(|c| c.value),
            stderr_cap: spec.stderr_cap.as_ref().map(|c| c.value),
            seed: spec.seed.as_ref().map_or(SeedMode::None, |s| s.value),
        }
    }
}

/// Read current role files with no admission, tool resolution or filesystem writes.
/// The streaming encoder is also used for frozen job-owned copies.
pub(crate) fn current_judge_fingerprint(
    check: Option<&crate::config::CheckConfig>,
    dir: &std::path::Path,
    compare: &crate::config::Comparator,
) -> io::Result<Option<[u8; 32]>> {
    use crate::config::ProblemPath;
    use crate::storage::inputs::{CapturedSourceCopy, SourceRole};
    let Some(check) = check else { return Ok(None) };
    let mut roles = Vec::new();
    for (role, spec) in crate::storage::inputs::roles::declarations(check) {
        let name = crate::storage::inputs::roles::checker_name(check, spec);
        let mut files = Vec::new();
        for path in spec.captured_paths() {
            let problem_path = ProblemPath::from_role(path);
            let relative: PathBuf = problem_path.components().iter().collect();
            let content_path = crate::storage::checked_path(dir, &relative, false)
                .map_err(|e| io::Error::other(e.to_string()))?;
            let file = crate::tests_store::open_regular(&content_path)
                .map_err(|e| io::Error::other(format!("{}: {e}", relative.display())))?;
            files.push(CapturedSourceCopy {
                role: SourceRole::Asset,
                problem_path,
                copy_path: content_path,
                len: file.metadata()?.len(),
                sha256: [0; 32],
            });
        }
        roles.push((role, name, JudgeFingerprintRole::from_spec(spec), files));
    }
    selected_judge_fingerprint(
        check,
        compare,
        &roles
            .iter()
            .map(|(role, name, spec, files)| (*role, name.as_deref(), spec, files.iter().collect()))
            .collect::<Vec<_>>(),
    )
}

/// Slots are checker, validator, interactor, including absent-role tags.
/// A role-free problem has no judge fingerprint.
pub fn judge_fingerprint(
    check: &CheckConfig,
    roles: &[Option<JudgeFingerprintRole>; 3],
) -> io::Result<Option<[u8; 32]>> {
    if roles.iter().all(Option::is_none) {
        return Ok(None);
    }
    let mut hash = HashWriter(Sha256::new());
    encode_judge(&mut hash, check, roles)?;
    Ok(Some(hash.0.finalize().into()))
}

/// The complete config §9.1.3 input, without process resolution or expansion.
pub fn encode_judge(
    out: &mut impl Write,
    check: &CheckConfig,
    roles: &[Option<JudgeFingerprintRole>; 3],
) -> io::Result<()> {
    encode_judge_files(out, check, roles, None)
}

/// Stream regular role files: frozen copies for jobs, originals for status.
/// Large role files never enter a Vec of bytes.
pub fn judge_fingerprint_from_copies(
    check: &CheckConfig,
    roles: &[Option<JudgeFingerprintRole>; 3],
    copies: &[Vec<&crate::storage::inputs::CapturedSourceCopy>; 3],
) -> io::Result<Option<[u8; 32]>> {
    if roles.iter().all(Option::is_none) {
        return Ok(None);
    }
    let mut hash = HashWriter(Sha256::new());
    encode_judge_files(&mut hash, check, roles, Some(copies))?;
    Ok(Some(hash.0.finalize().into()))
}

fn encode_judge_files(
    out: &mut impl Write,
    check: &CheckConfig,
    roles: &[Option<JudgeFingerprintRole>; 3],
    copies: Option<&[Vec<&crate::storage::inputs::CapturedSourceCopy>; 3]>,
) -> io::Result<()> {
    let config = wire::encode_judge_fingerprint_config(check)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    bytes(out, b"cpf-fp-judge-v1")?;
    bytes(out, &config)?;
    for (index, (token, role)) in ["checker", "validator", "interactor"]
        .into_iter()
        .zip(roles)
        .enumerate()
    {
        let Some(role) = role else {
            out.write_all(&[0])?;
            continue;
        };
        encode_role(out, token, role, copies.map(|c| c[index].as_slice()))?;
    }
    Ok(())
}

fn encode_role(
    out: &mut impl Write,
    token: &str,
    role: &JudgeFingerprintRole,
    copies: Option<&[&crate::storage::inputs::CapturedSourceCopy]>,
) -> io::Result<()> {
    out.write_all(&[1])?;
    bytes(out, token.as_bytes())?;
    bytes(
        out,
        match role.profile {
            JudgeProfile::Testlib => b"testlib",
            JudgeProfile::Simple => b"simple",
        },
    )?;
    out.write_all(&[u8::from(matches!(
        role.origin,
        JudgeFingerprintOrigin::Prebuilt { .. }
    ))])?;
    if let Some(copies) = copies {
        let mut files: Vec<_> = copies
            .iter()
            .map(|file| {
                let path: PathBuf = file.problem_path.components().iter().collect();
                (path_bytes(&path), *file)
            })
            .collect();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        count(out, files.len() as u64)?;
        for (path, file) in files {
            bytes(out, &path)?;
            count(out, file.len)?;
            let reader = crate::tests_store::open_regular(&file.copy_path)
                .map_err(|e| io::Error::other(e.to_string()))?;
            let mut reader = std::io::Read::take(reader, file.len);
            if io::copy(&mut reader, out)? != file.len {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "captured role file changed",
                ));
            }
        }
    } else {
        let mut files: Vec<_> = role
            .files
            .iter()
            .map(|f| (path_bytes(&f.path), &f.copied_bytes))
            .collect();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        count(out, files.len() as u64)?;
        for (path, contents) in files {
            bytes(out, &path)?;
            bytes(out, contents)?;
        }
    }
    match &role.origin {
        JudgeFingerprintOrigin::Built(built) => {
            for list in [&built.sources, &built.support_files, &built.assets] {
                paths(out, list)?;
            }
            bytes(out, built.language.as_bytes())?;
            match &built.entry {
                None => out.write_all(&[0])?,
                Some(entry) => {
                    out.write_all(&[1])?;
                    bytes(out, entry.as_bytes())?;
                }
            }
            match &built.build {
                None => out.write_all(&[0])?,
                Some(stage) => {
                    out.write_all(&[1])?;
                    encode_build(out, stage)?;
                }
            }
            encode_build(out, &built.run)?;
        }
        JudgeFingerprintOrigin::Prebuilt { program, assets } => {
            paths(out, std::slice::from_ref(program))?;
            paths(out, assets)?;
        }
    }
    for value in [role.deadline_us, role.stdout_cap, role.stderr_cap] {
        match value {
            None => out.write_all(&[0])?,
            Some(value) => {
                out.write_all(&[1])?;
                count(out, value)?;
            }
        }
    }
    bytes(
        out,
        match role.seed {
            SeedMode::None => b"none",
            SeedMode::Env => b"env",
            SeedMode::Argv => b"argv",
        },
    )?;
    Ok(())
}

fn paths(out: &mut impl Write, paths: &[PathBuf]) -> io::Result<()> {
    count(out, paths.len() as u64)?;
    for path in paths {
        bytes(out, &path_bytes(path))?;
    }
    Ok(())
}

/// Frozen and current inputs share this encoder; callers supply only used roles.
#[allow(clippy::type_complexity)] // The tuple borrows role metadata and streamed copies without owning another file set.
pub(crate) fn selected_judge_fingerprint(
    check: &crate::config::CheckConfig,
    compare: &crate::config::Comparator,
    roles: &[(
        crate::report::RoleName,
        Option<&str>,
        &JudgeFingerprintRole,
        Vec<&crate::storage::inputs::CapturedSourceCopy>,
    )],
) -> io::Result<Option<[u8; 32]>> {
    use crate::report::RoleName;
    let selected: std::collections::BTreeSet<_> = check
        .selected
        .iter()
        .flatten()
        .map(String::as_str)
        .collect();
    let overrides: Vec<_> = check
        .catalog_order
        .iter()
        .filter(|id| selected.contains(id.as_str()))
        .map(|id| (id, check.overrides.get(id)))
        .collect();
    if roles.is_empty() && !check.judge_selection_dependent() {
        return Ok(None);
    }
    let mut hash = HashWriter(Sha256::new());
    let out = &mut hash;
    bytes(out, b"cpf-fp-judge-v1")?;
    let error = |e| io::Error::new(io::ErrorKind::InvalidInput, e);
    bytes(
        out,
        &wire::encode_judge_fingerprint_config(&check.report_config()).map_err(error)?,
    )?;
    for role in [RoleName::Checker, RoleName::Validator, RoleName::Interactor]
        .into_iter()
        .chain(check.run_twice.as_ref().map(|_| RoleName::Bridge))
    {
        if let Some((_, _, spec, files)) = roles
            .iter()
            .find(|(r, name, _, _)| *r == role && name.is_none())
        {
            encode_role(out, role.wire_token(), spec, Some(files))?;
        } else {
            out.write_all(&[0])?;
        }
    }
    // Ordinary problems retain the original role-only encoding, even when
    // their selected test list is empty.
    if !check.judge_selection_dependent() {
        return Ok(Some(hash.0.finalize().into()));
    }
    bytes(
        out,
        &wire::encode_fingerprint_comparator(compare).map_err(error)?,
    )?;
    let named: Vec<_> = roles
        .iter()
        .filter(|(_, name, _, _)| name.is_some())
        .collect();
    count(out, named.len() as u64)?;
    for (role, name, spec, files) in named {
        bytes(out, name.expect("named role").as_bytes())?;
        encode_role(out, role.wire_token(), spec, Some(files))?;
    }
    count(out, overrides.len() as u64)?;
    for (id, value) in overrides {
        bytes(out, id.as_bytes())?;
        bytes(out, &wire::encode_check_override(value).map_err(error)?)?;
    }
    count(out, check.groups.len() as u64)?;
    for group in &check.groups {
        bytes(out, group.name.as_bytes())?;
        count(out, group.points)?;
        bytes(out, group.policy.wire_token().as_bytes())?;
        for list in [&group.tests, &group.requires] {
            count(out, list.len() as u64)?;
            for value in list {
                bytes(out, value.as_bytes())?;
            }
        }
    }
    // Preserve catalog order, rather than group declaration order.
    let assignments = &check.assignments;
    count(out, assignments.len() as u64)?;
    for (id, name) in assignments {
        bytes(out, id.as_bytes())?;
        bytes(out, name.as_bytes())?;
    }
    Ok(Some(hash.0.finalize().into()))
}
