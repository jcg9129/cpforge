//! Role capture uses exactly the solution capture path and accounting rules.
use super::*;
use crate::config::{CheckConfig, RoleInput, RoleSpec};
use crate::report::RoleName;

#[derive(Debug)]
pub struct CapturedRole {
    pub role: RoleName,
    pub name: Option<String>,
    pub spec: Box<RoleSpec>,
    pub files: CapturedSources,
}

#[derive(Debug)]
pub struct FrozenJudging {
    pub check: Box<CheckConfig>,
    pub roles: Vec<CapturedRole>,
}

/// Stable role order, also used for builds and fingerprint slots.
pub(crate) fn declarations(check: &CheckConfig) -> impl Iterator<Item = (RoleName, &RoleSpec)> {
    [(
        RoleName::Checker,
        check.checker.as_deref().filter(|_| check.main_used()),
    )]
    .into_iter()
    .filter_map(|(role, spec)| spec.map(|spec| (role, spec)))
    .chain(
        check
            .checkers
            .iter()
            .filter(|(name, _)| check.named_used(name))
            .map(|(_, spec)| (RoleName::Checker, spec)),
    )
    .chain(
        [
            (RoleName::Validator, check.validator.as_deref()),
            (
                RoleName::Bridge,
                check.run_twice.as_ref().and_then(|r| r.bridge.as_deref()),
            ),
            (
                RoleName::Interactor,
                check.interactive.as_ref().map(|i| &i.interactor),
            ),
        ]
        .into_iter()
        .filter_map(|(role, spec)| spec.map(|spec| (role, spec))),
    )
}

pub(crate) fn checker_name(check: &CheckConfig, spec: &RoleSpec) -> Option<String> {
    check
        .checkers
        .iter()
        .find(|(_, r)| std::ptr::eq(*r, spec))
        .map(|(name, _)| name.clone())
}

pub(crate) fn files(spec: &RoleSpec) -> Vec<CapturedSource> {
    let mut files: Vec<_> = match &spec.input {
        RoleInput::Built(built) => built
            .sources
            .iter()
            .map(|f| (SourceRole::Source, f))
            .chain(built.support_files.iter().map(|f| (SourceRole::Support, f)))
            .collect(),
        RoleInput::Prebuilt(prebuilt) => vec![(SourceRole::Program, &prebuilt.program)],
    };
    files.extend(spec.assets.iter().map(|f| (SourceRole::Asset, f)));
    files
        .into_iter()
        .map(|(role, file)| CapturedSource {
            role,
            problem_path: ProblemPath::from_role(file),
        })
        .collect()
}

impl JobInputs<'_> {
    /// Freeze tests, solution files, then every declared role. No process starts.
    pub fn freeze_judged(
        &self,
        store: &TestStore,
        ids: &[TestId],
        target: &crate::config::TargetPlan,
        check: &CheckConfig,
        problem_dir: &Path,
    ) -> Result<FrozenInputs, FreezeInputsError> {
        self.freeze_roles(store, ids, target, check, None, problem_dir)
    }

    pub(crate) fn freeze_stress(
        &self,
        store: &TestStore,
        target: &crate::config::TargetPlan,
        check: &CheckConfig,
        stress: &crate::config::StressConfig,
        problem_dir: &Path,
    ) -> Result<FrozenInputs, FreezeInputsError> {
        self.freeze_roles(store, &[], target, check, Some(stress), problem_dir)
    }

    #[allow(clippy::too_many_arguments)] // Shared frozen declarations for test and stress jobs.
    fn freeze_roles(
        &self,
        store: &TestStore,
        ids: &[TestId],
        target: &crate::config::TargetPlan,
        check: &CheckConfig,
        stress: Option<&crate::config::StressConfig>,
        problem_dir: &Path,
    ) -> Result<FrozenInputs, FreezeInputsError> {
        let effective = if stress.is_some() {
            check.for_stress()
        } else {
            let mut effective = check.clone();
            let catalog = self.finish(
                store
                    .catalog()
                    .map_err(|e| FreezeInputsError::Tests(FreezeError::Catalog(e))),
            )?;
            self.finish(
                effective
                    .resolve_catalog(&catalog)
                    .map_err(|e| FreezeInputsError::Tests(FreezeError::Catalog(e))),
            )?;
            effective.selected(ids)
        };
        let check = &effective;
        let mut frozen = if check.interactive.is_some() {
            let manifest = store
                .freeze_repeated_into(ids, self)
                .map_err(FreezeInputsError::Tests)?;
            let sources = capture_sources(&CapturedSource::from_target(target), problem_dir, self)
                .map_err(FreezeInputsError::Sources)?;
            FrozenInputs {
                job_dir: self.job.dir.clone(),
                manifest,
                sources,
                judging: None,
            }
        } else {
            self.freeze(
                store,
                ids,
                &CapturedSource::from_target(target),
                problem_dir,
            )?
        };
        if target.output_only.is_some() {
            let catalog = store
                .catalog()
                .map_err(|e| FreezeInputsError::Tests(FreezeError::Catalog(e)))?;
            let mapping = crate::storage::outputs::mapping(target, &catalog)
                .map_err(|e| FreezeInputsError::Tests(FreezeError::Catalog(e.to_string())))?;
            let selected_ids: std::collections::BTreeSet<_> =
                ids.iter().map(|id| id.as_str()).collect();
            let selected: Vec<_> = mapping
                .into_iter()
                .filter(|(id, _)| selected_ids.contains(id.as_str()))
                .collect();
            frozen.sources.outputs = crate::storage::outputs::capture(
                problem_dir,
                &selected,
                target.run.stdout.bytes.value,
                Some(&self.job.dir.join("inputs").join("outputs")),
                Some(&self.job.budget),
            );
        }
        let result = (|| {
            for test in frozen.manifest.entries() {
                let parsed = test
                    .settings
                    .check
                    .as_deref()
                    .map(crate::config::parse_override)
                    .transpose()
                    .map_err(|e| {
                        CaptureError::from(StorageError::io(problem_dir, std::io::Error::other(e)))
                    })?;
                if parsed.as_ref() != check.effective_override(test.id.as_str()) {
                    return Err(CaptureError::from(StorageError::io(
                        problem_dir,
                        std::io::Error::other("test checker declaration changed during capture"),
                    )));
                }
            }
            let mut roles = Vec::new();
            let extra = stress
                .into_iter()
                .flat_map(|s| {
                    [
                        (RoleName::Generator, Some(s.generator.as_ref())),
                        (RoleName::Brute, s.brute.as_deref()),
                    ]
                })
                .filter_map(|(name, spec)| spec.map(|s| (name, s)));
            for (role, spec) in declarations(check).chain(extra) {
                let name = checker_name(check, spec);
                let prefix = if let Some(name) = &name {
                    Path::new("roles").join("checkers").join(name)
                } else {
                    Path::new("roles").join(role.wire_token())
                };
                let captured = sources::capture_at(&files(spec), problem_dir, self, &prefix)?;
                #[cfg(unix)]
                if matches!(spec.input, RoleInput::Prebuilt(_)) {
                    use std::os::unix::fs::PermissionsExt;
                    let path = &captured.files()[0].copy_path;
                    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
                        .map_err(|e| StorageError::io(path, e))?;
                }
                roles.push(CapturedRole {
                    role,
                    name,
                    spec: Box::new(spec.clone()),
                    files: captured,
                });
            }
            Ok::<_, CaptureError>(FrozenJudging {
                check: Box::new(check.clone()),
                roles,
            })
        })();
        frozen.judging = Some(Box::new(
            self.finish(result).map_err(FreezeInputsError::Sources)?,
        ));
        Ok(frozen)
    }
}
