//! Build reuse policy is independent of stage existence and execution planning.
use super::{ComposedTarget, EffectiveNode, MergedConfig, TypedValue};

pub const POLICY_KEYS: [&str; 4] = ["cache", "cache_salt", "cache_bytes", "cache_env"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Policy {
    pub enabled: bool,
    pub salt: String,
    pub bytes: u64,
    pub environment: Vec<String>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            enabled: false,
            salt: String::new(),
            bytes: 1 << 30,
            environment: Vec::new(),
        }
    }
}

impl Policy {
    /// Read after phase-1/2 validation. Origins remain available on the global
    /// `build` leaves of `MergedConfig`; these leaves never enter a stage.
    pub fn from_config(config: &MergedConfig) -> Self {
        let mut policy = Self::default();
        let get = |name| config.at(&["build", name]);
        if let Some(enabled) = get("cache").and_then(EffectiveNode::boolean) {
            policy.enabled = enabled;
        }
        if let Some(salt) = get("cache_salt").and_then(EffectiveNode::string) {
            policy.salt = salt.into();
        }
        if let Some(TypedValue::Bytes(bytes)) = get("cache_bytes").and_then(|n| n.typed.as_ref()) {
            policy.bytes = *bytes;
        }
        if let Some(names) = get("cache_env").and_then(EffectiveNode::array) {
            policy.environment = names
                .iter()
                .filter_map(EffectiveNode::string)
                .map(str::to_owned)
                .collect();
        }
        policy
    }
}

/// Static eligibility only. Compiler identity and captured bytes are checked
/// later. Submit artifact-test builds must pass `external_artifact = true`;
/// independently planned judge builds pass false.
pub fn eligibility(target: &ComposedTarget, external_artifact: bool) -> Result<(), &'static str> {
    let Some(build) = &target.build else {
        return Err("no_build");
    };
    if external_artifact {
        return Err("external_artifact");
    }
    if build.node.get("shell").is_some() {
        return Err("shell");
    }
    if build.node.get("argv").is_none() {
        return Err("no_argv");
    }
    if build.node.at(&["cwd", "path"]).is_some()
        || build
            .node
            .at(&["cwd", "selector"])
            .and_then(EffectiveNode::string)
            != Some("run")
    {
        return Err("cwd");
    }
    let captured_inputs = target
        .settings
        .sources
        .iter()
        .chain([
            &target.settings.support_files,
            &target.settings.solution_files,
        ])
        .any(|node| node.array().is_some_and(|files| !files.is_empty()));
    if !captured_inputs {
        return Err("no_captured_inputs");
    }
    if target.settings.artifacts.is_none() {
        return Err("no_artifacts");
    }
    Ok(())
}

/// Static eligibility for owned solution/role plans. Callers supply capture
/// and declaration presence from their target/role; assets count as capture.
/// Prebuilt and build-free plans pass `None`. This does no filesystem work.
pub fn build_eligibility(
    build: Option<&super::StagePlan>,
    captured_inputs: bool,
    declared_artifacts: bool,
    external_artifact: bool,
) -> Result<(), &'static str> {
    let Some(build) = build else {
        return Err("no_build");
    };
    if external_artifact {
        return Err("external_artifact");
    }
    if matches!(build.command, super::StageCommand::Shell { .. }) {
        return Err("shell");
    }
    if !matches!(build.cwd.value, super::Cwd::Run) {
        return Err("cwd");
    }
    if !captured_inputs {
        return Err("no_captured_inputs");
    }
    if !declared_artifacts {
        return Err("no_artifacts");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::*;
    use clap::Parser;

    fn layer(text: &str, kind: LayerKind, platform: Platform) -> RawLayer {
        parse(
            text.as_bytes(),
            &LayerSource {
                kind,
                file: if platform == Platform::Windows {
                    r"C:\workspace\config.toml".into()
                } else {
                    "/workspace/config.toml".into()
                },
            },
            &Environment::default(),
            platform,
        )
    }
    fn target(config: &MergedConfig) -> ComposedTarget {
        check(
            config,
            &Selection {
                language: Some("cpp".into()),
                ..Selection::default()
            },
        )
        .universe
        .selected
        .unwrap()
    }
    #[test]
    fn defaults_layer_and_overlay_merge_without_creating_or_changing_stages() {
        for platform in [Platform::Linux, Platform::Macos, Platform::Windows] {
            assert_eq!(
                Policy::from_config(&compose(&[], platform)),
                Policy::default()
            );
            let user = layer(
                "[build]\ncache=true\ncache_salt='user'\ncache_bytes='2GiB'\ncache_env=['SDK']\n[build.unix]\ncache_salt='unix'",
                LayerKind::DefaultUser,
                platform,
            );
            let workspace = layer(
                "[build]\ncache=false\ncache_bytes=123\n[build.windows]\ncache_salt='windows'",
                LayerKind::Workspace,
                platform,
            );
            assert!(user.diagnostics.is_empty(), "{:?}", user.diagnostics);
            assert!(workspace.diagnostics.is_empty());
            let config = compose(&[user, workspace], platform);
            let policy = Policy::from_config(&config);
            assert!(!policy.enabled);
            assert_eq!(policy.bytes, 123);
            assert_eq!(policy.environment, ["SDK"]);
            assert_eq!(
                policy.salt,
                if platform == Platform::Windows {
                    "windows"
                } else {
                    "unix"
                }
            );
            let selected = target(&config);
            let build = selected.build.as_ref().unwrap();
            for key in POLICY_KEYS {
                assert!(build.node.get(key).is_none());
                assert!(!build.explicitly_set(key));
            }
            assert_eq!(eligibility(&selected, false), Ok(()));
            let python = check(
                &config,
                &Selection {
                    language: Some("python".into()),
                    ..Selection::default()
                },
            );
            // A policy-only global table cannot make an interpreted target build.
            assert!(python.universe.selected.unwrap().build.is_none());
        }
    }
    #[test]
    fn policy_placement_types_bounds_and_inactive_overlays_are_phase_one_errors() {
        for platform in [Platform::Linux, Platform::Macos, Platform::Windows] {
            for table in [
                "languages.cpp.build",
                "languages.cpp.profiles.fast.build",
                "run",
                "commands.custom",
                "languages.cpp.build.windows",
            ] {
                let parsed = layer(
                    &format!("[{table}]\ncache=true\ncache_salt='x'\ncache_bytes=1\ncache_env=[]"),
                    LayerKind::Workspace,
                    platform,
                );
                for key in POLICY_KEYS {
                    assert!(
                        parsed
                            .diagnostics
                            .iter()
                            .any(|d| d.origin.key_path.ends_with(key)),
                        "{table}.{key}: {:?}",
                        parsed.diagnostics
                    );
                }
            }
            let problem = layer(
                "[problem]\nid='local:p'\n[config.build]\ncache=true\ncache_salt='x'\ncache_bytes=1\ncache_env=[]",
                LayerKind::Problem,
                platform,
            );
            assert!(problem.diagnostics.len() >= 4);
            for table in ["build", "build.windows", "build.linux"] {
                for (key, value) in [
                    ("cache", "'true'"),
                    ("cache_salt", "42"),
                    ("cache_salt", "\"\\u0000\""),
                    ("cache_bytes", "0"),
                    ("cache_bytes", "'18446744073709551616KiB'"),
                    ("cache_env", "['CPF_JOB_ID']"),
                    ("cache_env", "['BAD=NAME']"),
                    ("cache_env", "[1]"),
                ] {
                    let parsed = layer(
                        &format!("[{table}]\n{key}={value}"),
                        LayerKind::Workspace,
                        platform,
                    );
                    assert!(!parsed.diagnostics.is_empty(), "{table}.{key}={value}");
                }
                let long_salt = format!("[{table}]\ncache_salt='{}'", "s".repeat(1025));
                assert!(
                    !layer(&long_salt, LayerKind::Workspace, platform)
                        .diagnostics
                        .is_empty()
                );
                let names = std::iter::repeat_n("'A'", 65).collect::<Vec<_>>().join(",");
                assert!(
                    !layer(
                        &format!("[{table}]\ncache_env=[{names}]"),
                        LayerKind::Workspace,
                        platform
                    )
                    .diagnostics
                    .is_empty()
                );
            }
        }
    }
    #[test]
    fn static_eligibility_distinguishes_shell_cwd_external_and_build_free() {
        let base = compose(&[], Platform::host());
        let selected = target(&base);
        assert_eq!(eligibility(&selected, false), Ok(()));
        assert_eq!(eligibility(&selected, true), Err("external_artifact"));
        for (modifiers, reason) in [
            (
                "[languages.cpp.build.shell]\ninterpreter=['sh','-c']\nscript='true'",
                "shell",
            ),
            ("[build.cwd]\nselector='problem'", "cwd"),
            ("[build.cwd]\npath='.'", "cwd"),
        ] {
            let l = layer(modifiers, LayerKind::Workspace, Platform::host());
            assert!(l.diagnostics.is_empty(), "{:?}", l.diagnostics);
            assert_eq!(
                eligibility(&target(&compose(&[l], Platform::host())), false),
                Err(reason)
            );
        }
        let mut no_build = selected;
        no_build.build = None;
        assert_eq!(eligibility(&no_build, false), Err("no_build"));
    }
    #[test]
    fn building_cli_commands_accept_both_flags_and_no_cache_wins() {
        use crate::cli::{CacheArgs, Cli};
        for command in [
            "build",
            "run",
            "test",
            "stress",
            "submit",
            "submit-prep",
            "interactor-test",
        ] {
            assert!(
                Cli::try_parse_from(["cpf", command, "--cache", "--no-cache"]).is_ok(),
                "{command}"
            );
        }
        assert!(Cli::try_parse_from(["cpf", "cmd", "custom", "--cache", "--no-cache"]).is_ok());
        for configured in [false, true] {
            assert!(
                !CacheArgs {
                    judge: Default::default(),
                    cache: true,
                    no_cache: true
                }
                .enabled(configured)
            );
            assert!(
                CacheArgs {
                    judge: Default::default(),
                    cache: true,
                    no_cache: false
                }
                .enabled(configured)
            );
            assert_eq!(CacheArgs::default().enabled(configured), configured);
        }
    }
}
