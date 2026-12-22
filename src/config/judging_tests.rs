//! Judging parsing is entirely in memory on every validation platform.
use super::*;
use crate::report::{AnswerPolicy, CheckMode, DisplayProfile, JudgeProfile, SeedMode};

const CHECKER: &str =
    "[check]\nkind = 'checker'\nchecker = { program = 'checker', profile = 'simple' }\n";
const INTERACTIVE: &str = "[check]\nkind = 'interactive'\n[check.interactive]\nchecking = 'interactor'\ninteractor = { program = 'interactor', profile = 'testlib' }\n";

fn raw(text: &str, kind: LayerKind, platform: Platform) -> RawLayer {
    parse(
        text.as_bytes(),
        &LayerSource {
            kind,
            file: match kind {
                LayerKind::Problem => "problem.toml",
                _ => "workspace.toml",
            }
            .into(),
        },
        &Environment::default(),
        platform,
    )
}
fn problem(text: &str, platform: Platform) -> MergedConfig {
    compose(
        &[raw(
            &format!("schema = 1\n[problem]\nid = 'local:p'\n{text}"),
            LayerKind::Problem,
            platform,
        )],
        platform,
    )
}
fn checked(text: &str, platform: Platform) -> CheckConfig {
    let config = problem(text, platform);
    let report = check(&config, &Selection::default());
    assert!(
        report.diagnostics().is_empty(),
        "{text}: {:?}",
        report.diagnostics()
    );
    report
        .universe()
        .check
        .as_deref()
        .cloned()
        .expect("typed judging config")
}
fn platforms() -> [Platform; 3] {
    [Platform::Linux, Platform::Macos, Platform::Windows]
}

#[test]
fn defaults_and_all_batch_fields_have_typed_values_and_provenance() {
    for platform in platforms() {
        let default = checked("", platform);
        assert_eq!(default.kind.value, CheckMode::Compare);
        assert_eq!(default.answer.value, AnswerPolicy::File);
        assert_eq!(default.display.value, DisplayProfile::Cpf);
        assert_eq!(default.scoring.value, ScoringConfig::PassFail);
        assert_eq!(default.kind.provenance, Provenance::BuiltIn);
        for profile in ["simple", "testlib"] {
            let text = format!(
                "[check]\nkind = 'checker'\nanswer = 'none'\ndisplay = 'judge-cf'\nscoring = {{ points = true, scale = 100, aggregation = 'min' }}\nchecker = {{ sources = ['judge.py'], support_files = ['helper.py'], language = 'python', entry = 'judge', profile = '{profile}', assets = ['dict/words'], deadline_s = '500ms', stdout_cap = '1MiB', stderr_cap = 23 }}\nvalidator = {{ program = 'validator', profile = '{profile}', assets = ['validation/data'] }}\n"
            );
            let config = problem(&text, platform);
            let report = check(&config, &Selection::default());
            assert!(
                report.diagnostics().is_empty(),
                "{:?}",
                report.diagnostics()
            );
            let check = report.universe().check.as_ref().unwrap();
            assert_eq!(check.kind.value, CheckMode::Checker);
            assert_eq!(check.answer.value, AnswerPolicy::None);
            assert_eq!(check.display.value, DisplayProfile::JudgeCf);
            let ScoringConfig::Points(points) = &check.scoring.value else {
                panic!("points")
            };
            assert_eq!(points.scale.value, 100);
            let role = check.checker.as_ref().unwrap();
            assert_eq!(
                role.profile.value,
                if profile == "simple" {
                    JudgeProfile::Simple
                } else {
                    JudgeProfile::Testlib
                }
            );
            assert_eq!(role.deadline_ms.as_ref().unwrap().value, 500);
            assert_eq!(role.stdout_cap.as_ref().unwrap().value, 1 << 20);
            assert_eq!(role.stderr_cap.as_ref().unwrap().value, 23);
            assert_eq!(
                role.captured_paths()
                    .iter()
                    .map(|p| p.value.as_str())
                    .collect::<Vec<_>>(),
                ["judge.py", "helper.py", "dict/words"]
            );
            assert_eq!(
                check
                    .validator
                    .as_ref()
                    .unwrap()
                    .captured_paths()
                    .iter()
                    .map(|p| p.value.as_str())
                    .collect::<Vec<_>>(),
                ["validator", "validation/data"]
            );
            let RoleInput::Built(built) = &role.input else {
                panic!("built")
            };
            assert!(built.build.is_none());
            assert_eq!(built.entry.as_ref().unwrap().value, "judge");
            assert_eq!(
                built.run.node.get("deadline_s").unwrap().typed,
                Some(TypedValue::Milliseconds(500))
            );
            fn origins(n: &EffectiveNode) {
                if let EffectiveValue::Table(t) = &n.value {
                    for n in t.values() {
                        origins(n);
                    }
                } else if let EffectiveValue::Array(a) = &n.value {
                    for n in a {
                        origins(n);
                    }
                } else if let Provenance::File { path, line, col } = &n.provenance {
                    assert_eq!(path, &std::path::PathBuf::from("problem.toml"));
                    assert!(line.is_some() && col.is_some(), "{n:?}");
                    assert!(n.origin.key_path.starts_with("check."));
                } else {
                    assert_eq!(n.provenance, Provenance::BuiltIn);
                }
            }
            origins(config.at(&["check"]).unwrap());
        }
    }
}

#[test]
fn interactive_defaults_seeds_and_solution_specs_are_inspectable() {
    for platform in platforms() {
        let config = checked(INTERACTIVE, platform);
        let interactive = config.interactive.unwrap();
        assert_eq!(interactive.idle_ms.value, 0);
        assert_eq!(interactive.interactor_allowance_ms.value, 1000);
        assert_eq!(interactive.peer_allowance_ms.value, 1000);
        assert!(!interactive.early_reader_close.value);
        assert!(!interactive.persistent.value);
        assert_eq!(interactive.persistent.provenance, Provenance::BuiltIn);
        assert_eq!(interactive.solution_seed.value, SeedMode::None);
        assert_eq!(interactive.interactor.seed.unwrap().value, SeedMode::None);
        for seed in ["none", "env", "argv"] {
            let document = format!(
                "[check]\nkind = 'interactive'\n[check.interactive]\nchecking = 'interactor'\ninteractor = {{ sources = ['i.cpp'], language = 'cpp', profile = 'testlib', seed = '{seed}', assets = ['data'], stderr_cap = 12 }}\nmode = 'relay'\nidle_s = '500ms'\nearly_reader_close = true\ninteractor_allowance_s = '2s'\npeer_allowance_s = '3s'\nsolution_seed = 'env'\n[check.interactor_test]\ngood = [{{ sources = ['ok.cpp'], support_files = ['lib.h'], language = 'cpp', entry = 'ok' }}]\nbad = [{{ sources = ['bad.cpp'], language = 'cpp' }}]\n"
            );
            let check = checked(&document, platform);
            assert_eq!(check.interactive.as_ref().unwrap().idle_ms.value, 500);
            assert_eq!(check.interactor_test.as_ref().unwrap().good.len(), 1);
            assert_eq!(check.interactor_test.as_ref().unwrap().bad.len(), 1);
        }
        for checking in ["checker", "interactor+checker"] {
            let text = INTERACTIVE
                .replace(
                    "checking = 'interactor'",
                    &format!("checking = '{checking}'"),
                )
                .replace(
                    "kind = 'interactive'",
                    "kind = 'interactive'\nchecker = { program = 'c', profile = 'simple' }",
                );
            checked(&text, platform);
        }
        checked(
            &INTERACTIVE.replace(
                "checking = 'interactor'",
                "checking = 'interactor'\nmode = 'direct'\nidle_s = 0",
            ),
            platform,
        );
    }
}

#[test]
fn persistent_is_a_boolean_with_an_inspectable_default_and_origin() {
    for platform in platforms() {
        for value in [false, true] {
            let config = checked(&format!("{INTERACTIVE}persistent = {value}\n"), platform);
            let persistent = &config.interactive.as_ref().unwrap().persistent;
            assert_eq!(persistent.value, value);
            assert_eq!(config.persistent(), value);
            assert!(matches!(persistent.provenance, Provenance::File { .. }));
            assert_eq!(persistent.origin.key_path, "check.interactive.persistent");
        }
        for value in ["1", "'true'", "[]", "{}"] {
            let config = problem(&format!("{INTERACTIVE}persistent = {value}\n"), platform);
            assert!(config.diagnostics.iter().any(|d| {
                d.origin.key_path == "check.interactive.persistent" && d.message.contains("boolean")
            }));
            assert!(check(&config, &Selection::default()).executable().is_none());
        }
    }
}

#[test]
fn persistent_cross_field_errors_name_the_key_and_conflicting_setting() {
    for platform in platforms() {
        for (text, other) in [
            (
                format!("{INTERACTIVE}mode = 'direct'\npersistent = true\n"),
                "check.interactive.mode",
            ),
            (
                format!("{INTERACTIVE}persistent = true\n")
                    .replace("checking = 'interactor'", "checking = 'checker'"),
                "check.interactive.checking",
            ),
            (
                format!("{INTERACTIVE}persistent = true\n")
                    .replace("checking = 'interactor'", "checking = 'interactor+checker'"),
                "check.interactive.checking",
            ),
            (
                format!("kind = 'run_twice'\n{INTERACTIVE}persistent = true\n"),
                "problem.kind",
            ),
            (
                format!("[config]\nio = {{ input = 'in' }}\n{INTERACTIVE}persistent = true\n"),
                "config.io",
            ),
        ] {
            let config = problem(&text, platform);
            assert!(config.diagnostics.is_empty(), "{:?}", config.diagnostics);
            let report = check(&config, &Selection::default());
            assert!(
                report.diagnostics().iter().any(|d| {
                    d.origin.key_path == "check.interactive.persistent"
                        && d.second_origin
                            .as_ref()
                            .is_some_and(|o| o.key_path == other)
                }),
                "{text}: {:?}",
                report.diagnostics()
            );
            assert!(report.executable().is_none());
        }
        // false imposes no extra mode or checking restrictions.
        checked(
            &format!("{INTERACTIVE}mode = 'direct'\npersistent = false\n"),
            platform,
        );
        let text = format!("{INTERACTIVE}persistent = false\n")
            .replace("checking = 'interactor'", "checking = 'checker'")
            .replace(
                "kind = 'interactive'",
                "kind = 'interactive'\nchecker = { program = 'c', profile = 'simple' }",
            );
        checked(&text, platform);
        let missing = problem(
            &format!("{INTERACTIVE}persistent = true\n").replace("checking = 'interactor'\n", ""),
            platform,
        );
        assert!(
            check(&missing, &Selection::default())
                .diagnostics()
                .iter()
                .any(|d| d.origin.key_path == "check.interactive.persistent")
        );
        for invalid in ["mode = 1", "checking = 1"] {
            let text = if invalid.starts_with("checking") {
                INTERACTIVE.replace("checking = 'interactor'", invalid)
            } else {
                format!("{INTERACTIVE}{invalid}\n")
            };
            let config = problem(&format!("{text}persistent = true\n"), platform);
            assert!(
                check(&config, &Selection::default())
                    .diagnostics()
                    .iter()
                    .all(|d| d.origin.key_path != "check.interactive.persistent")
            );
        }
    }
}

#[test]
fn persistent_cli_admission_and_internal_planning_use_one_solution() {
    use crate::jobs::plan::{self, PlanError};
    for platform in platforms() {
        let config = checked(&format!("{INTERACTIVE}persistent = true\n"), platform);
        let target = TargetPlan::for_role(&config.interactive.as_ref().unwrap().interactor);
        for tests in [0, 1, 3] {
            let bounds = plan::validate_test_plan(&target, Some(&config), tests, 0, false).unwrap();
            assert_eq!(bounds.planned, tests + usize::from(tests != 0));
        }
        for tests in [0, 1, 3] {
            let planned = plan::plan_test_job(
                &target,
                Some(&config),
                tests,
                0,
                false,
                std::path::Path::new("job"),
            )
            .unwrap();
            assert_eq!(planned.executions.len(), tests + usize::from(tests != 0));
            assert_eq!(
                planned
                    .executions
                    .iter()
                    .filter(|e| matches!(e.role, plan::ExecutionRole::Session(0)))
                    .count(),
                usize::from(tests != 0)
            );
            assert!(
                !planned
                    .executions
                    .iter()
                    .any(|e| e.role == plan::ExecutionRole::Solution)
            );
            for (position, interactor) in planned
                .executions
                .iter()
                .skip(usize::from(tests != 0))
                .enumerate()
            {
                assert_eq!(
                    interactor.role,
                    plan::ExecutionRole::Judge(crate::report::RoleName::Interactor)
                );
                assert_eq!(interactor.test, Some(position));
                assert_eq!(interactor.index, position as u32 + 1);
            }
        }
        let mut target = target;
        target.run.deadline.milliseconds.value = u64::MAX;
        assert_eq!(
            plan::validate_test_plan(&target, Some(&config), 3, 0, false).unwrap_err(),
            PlanError::PersistentLimitOverflow,
        );
    }
}

#[test]
fn phase_two_presence_completeness_and_cross_field_errors() {
    let cases = [
        ("[check]\nkind = 'checker'\n", "check.checker"),
        (
            "[check]\nchecker = { program = 'c', profile = 'simple' }\n",
            "check.checker",
        ),
        ("[check]\ninteractive = {}\n", "check.interactive"),
        ("[check]\ninteractor_test = {}\n", "check.interactor_test"),
        ("[check]\nanswer = 'none'\n", "check.answer"),
        (
            "[check]\nscoring = { points = true, scale = 100 }\n",
            "check.scoring",
        ),
        (
            "[check]\nkind = 'checker'\nchecker = {}\n",
            "check.checker.profile",
        ),
        (
            "[check]\nvalidator = { sources = [], language = 'cpp', profile = 'simple' }\n",
            "check.validator.sources",
        ),
        (
            "[check]\nvalidator = { sources = ['v'], profile = 'simple' }\n",
            "check.validator.language",
        ),
        (
            "[check]\nvalidator = { language = 'cpp', profile = 'simple' }\n",
            "check.validator.sources",
        ),
        (
            "[check]\nvalidator = { sources = ['v'], language = 'missing', profile = 'simple' }\n",
            "check.validator.language",
        ),
        (
            "[check]\nvalidator = { sources = ['v'], support_files = ['v'], language = 'cpp', profile = 'simple' }\n",
            "check.validator.support_files[0]",
        ),
        (
            "[check]\nvalidator = { program = 'v', assets = ['v'], profile = 'simple' }\n",
            "check.validator.assets[0]",
        ),
        (
            "[check]\nvalidator = { sources = ['v'], support_files = ['h'], assets = ['h'], language = 'cpp', profile = 'simple' }\n",
            "check.validator.assets[0]",
        ),
        (
            "[check]\nkind = 'interactive'\n[check.interactive]\ninteractor = { program = 'i', profile = 'testlib' }\n",
            "check.interactive.checking",
        ),
        (
            "[check]\nkind = 'interactive'\n[check.interactive]\nchecking = 'interactor'\n",
            "check.interactive.interactor",
        ),
        ("[check]\nkind = 'interactive'\n", "check.interactive"),
    ];
    for platform in platforms() {
        for (text, key) in cases {
            let config = problem(text, platform);
            assert!(
                config.diagnostics.is_empty(),
                "raw: {text}: {:?}",
                config.diagnostics
            );
            let report = check(&config, &Selection::default());
            assert!(
                report
                    .diagnostics()
                    .iter()
                    .any(|d| d.origin.key_path == key),
                "{text}: {:?}",
                report.diagnostics()
            );
            assert!(report.executable().is_none());
        }
        for reserved in ["input", "output", "answer", "tout", "report", "transcript"] {
            let config = problem(
                &format!(
                    "[check]\nvalidator = {{ program = 'v', profile = 'simple', assets = ['{reserved}/data'] }}"
                ),
                platform,
            );
            assert!(
                check(&config, &Selection::default())
                    .diagnostics()
                    .iter()
                    .any(|d| d.message.contains("reserved asset"))
            );
        }
        let config = problem(
            &INTERACTIVE.replace(
                "checking = 'interactor'",
                "checking = 'interactor'\nmode = 'direct'\nidle_s = 1",
            ),
            platform,
        );
        assert!(
            check(&config, &Selection::default())
                .diagnostics()
                .iter()
                .any(|d| d.origin.key_path == "check.interactive.idle_s")
        );
        let config = problem(
            &CHECKER.replace("checker =", "scoring = {}\nchecker ="),
            platform,
        );
        let report = check(&config, &Selection::default());
        for key in ["check.scoring.points", "check.scoring.scale"] {
            assert!(
                report
                    .diagnostics()
                    .iter()
                    .any(|d| d.origin.key_path == key)
            );
        }
    }
}

#[test]
fn invalid_fields_skip_only_dependent_phase_two_checks() {
    for platform in platforms() {
        let config = problem(
            "[check]\nkind = false\nvalidator = { sources = ['v'], language = 'unknown', profile = 'simple' }\n",
            platform,
        );
        let report = check(&config, &Selection::default());
        assert_eq!(report.diagnostics().len(), 2, "{:?}", report.diagnostics());
        assert!(
            report
                .diagnostics()
                .iter()
                .any(|d| d.origin.key_path == "check.kind")
        );
        assert!(
            report
                .diagnostics()
                .iter()
                .any(|d| d.origin.key_path == "check.validator.language")
        );
        let config = problem(
            "[check]\nkind = 'checker'\nchecker = { sources = false, language = false, profile = false }\n",
            platform,
        );
        let report = check(&config, &Selection::default());
        assert_eq!(report.diagnostics().len(), 3, "{:?}", report.diagnostics());
    }
}

#[test]
fn role_stages_use_rows_one_through_three_and_enforce_private_context() {
    for platform in platforms() {
        let workspace = raw(
            "[languages.cpp]\nentry = 'base'\n[languages.cpp.profiles.fast.run]\ncwd = { selector = 'problem' }\ndeadline_s = 2\n",
            LayerKind::Workspace,
            platform,
        );
        let problem = raw(
            "[problem]\nid = 'local:p'\n[config]\nlanguage = 'cpp'\nentry = 'solution'\n[config.run]\ncwd = { selector = 'problem' }\ndeadline_s = 9\n[check]\nvalidator = { sources = ['v.cpp'], language = 'cpp', profile = 'simple', deadline_s = '500ms' }\n",
            LayerKind::Problem,
            platform,
        );
        let config = compose(&[workspace, problem], platform);
        let report = check(
            &config,
            &Selection {
                profile: Some("fast".into()),
                ..Selection::default()
            },
        );
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        let RoleInput::Built(role) = &report
            .universe()
            .check
            .as_ref()
            .unwrap()
            .validator
            .as_ref()
            .unwrap()
            .input
        else {
            panic!("built")
        };
        assert_eq!(role.entry.as_ref().unwrap().value, "base");
        assert_eq!(
            role.run.node.at(&["cwd", "selector"]).unwrap().string(),
            Some("run")
        );
        assert_eq!(
            role.run.node.get("deadline_s").unwrap().typed,
            Some(TypedValue::Milliseconds(500))
        );
        for bad in [
            "cwd = { selector = 'problem' }",
            "cwd = { selector = 'workspace' }",
            "cwd = { path = 'private' }",
            "argv = ['judge', '{workspace}']",
            "argv = ['judge', '{problem_dir}']",
            "argv = ['judge', '{test_input}']",
            "argv = ['judge', '{test_answer}']",
            "argv = ['judge', '{iteration}']",
        ] {
            let workspace = raw(
                &format!("[languages.python.run]\n{bad}\n"),
                LayerKind::Workspace,
                platform,
            );
            let problem = raw(
                "[problem]\nid = 'local:p'\n[check]\nvalidator = { sources = ['v.py'], language = 'python', profile = 'simple' }",
                LayerKind::Problem,
                platform,
            );
            let config = compose(&[workspace, problem], platform);
            let report = check(&config, &Selection::default());
            assert!(
                report
                    .diagnostics()
                    .iter()
                    .any(|d| d.message.contains("role stage")),
                "{bad}: {:?}",
                report.diagnostics()
            );
        }
        let workspace = raw(
            "[languages.python.run]\nargv = ['judge', '{problem_id}']",
            LayerKind::Workspace,
            platform,
        );
        let problem = raw(
            "[problem]\nid = 'local:p'\n[check]\nvalidator = { sources = ['v.py'], language = 'python', profile = 'simple' }",
            LayerKind::Problem,
            platform,
        );
        assert!(
            check(
                &compose(&[workspace, problem], platform),
                &Selection::default()
            )
            .diagnostics()
            .is_empty()
        );
    }
}

#[test]
fn judged_test_cap_preserves_compare_only_jobs() {
    for platform in platforms() {
        for text in [
            CHECKER,
            INTERACTIVE,
            "[check]\nvalidator = { program = 'v', profile = 'simple' }",
        ] {
            let config = checked(text, platform);
            assert!(config.validate_test_count(1000).is_ok());
            assert!(
                config
                    .validate_test_count(1001)
                    .unwrap_err()
                    .contains("select fewer with --case")
            );
        }
        assert!(checked("", platform).validate_test_count(9999).is_ok());
    }
}

#[test]
fn metadata_never_supplies_role_specs_and_non_problem_layers_refuse_them() {
    for platform in platforms() {
        let config = checked(
            "[fetched]\nchecker = { program = 'untrusted', profile = 'simple' }\n[metadata]\nvalidator = { program = 'untrusted', profile = 'testlib' }",
            platform,
        );
        assert!(config.checker.is_none() && config.validator.is_none());
        for kind in [LayerKind::Workspace, LayerKind::DefaultUser] {
            let raw = raw(CHECKER, kind, platform);
            assert!(raw.diagnostics.iter().any(|d| d.origin.key_path == "check"));
            assert!(raw.problem_check.is_none());
        }
    }
}

#[test]
#[should_panic(expected = "judging comes only from local problem configuration")]
fn record_parser_rejects_non_problem_sources() {
    parse_problem_tables(
        b"[check]",
        &LayerSource {
            kind: LayerKind::Workspace,
            file: "fetched.toml".into(),
        },
        &Environment::default(),
        Platform::Linux,
        false,
    );
}

#[test]
fn prebuilt_roles_cannot_configure_size_arguments_or_other_run_fields() {
    for platform in platforms() {
        for role in [
            "stress.generator",
            "stress.brute",
            "check.checker",
            "check.checkers.named",
            "check.validator",
            "check.run_twice.bridge",
            "check.interactive.interactor",
        ] {
            for field in [
                "argv = ['tool', '{size}']",
                "args = ['{size}']",
                "shell = { interpreter = ['sh', '-c'], script = 'echo', args = ['{size}'] }",
                "env = { SIZE = '{size}' }",
                "cwd = { path = '{size}' }",
                "run = { argv = ['tool', '{size}'], env = { SIZE = '{size}' }, cwd = { path = '{size}' } }",
            ] {
                let text = format!("[{role}]\nprogram = 'tool'\n{field}\n");
                let config = problem(&text, platform);
                assert!(
                    config.diagnostics.iter().any(|d| {
                        d.origin.key_path.starts_with(role) && d.message.contains("unknown")
                    }),
                    "{platform:?}: {text}: {:?}",
                    config.diagnostics
                );
            }
        }
        // A prebuilt program path is literal, including braces. Language stages
        // cannot add arguments, environment or cwd to its synthesized run stage.
        let config = problem(
            "[languages.python.run]\nargv = ['python3', '{source}', '{size}']\nenv = { SIZE = '{size}' }\ncwd = { path = '{size}' }\n[check]\nvalidator = { program = 'bin/{size}', profile = 'simple' }\n",
            platform,
        );
        let report = check(&config, &Selection::default());
        let RoleInput::Prebuilt(role) = &report
            .universe()
            .check
            .as_ref()
            .unwrap()
            .validator
            .as_ref()
            .unwrap()
            .input
        else {
            panic!("prebuilt")
        };
        assert_eq!(role.program.value, "bin/{size}");
        assert_eq!(role.run.node.get("argv").unwrap().array().unwrap().len(), 1);
        assert!(role.run.node.get("shell").is_none());
        assert!(role.run.node.get("env").is_none());
        assert_eq!(
            role.run.node.at(&["cwd", "selector"]).unwrap().string(),
            Some("run")
        );
        assert_eq!(role.run.deferred.len(), 1);
        assert_eq!(role.run.deferred[0].placeholder, Placeholder::Source);

        let config = problem(
            "[stress]\nsize = { min = 1, max = 100 }\ngenerator = { program = 'bin/{size}' }\nbrute = { program = 'brute' }\n",
            platform,
        );
        let report = check(&config, &Selection::default());
        assert!(config.diagnostics.is_empty(), "{:?}", config.diagnostics);
        assert!(
            report
                .diagnostics()
                .iter()
                .any(|d| d.message == "stress.size requires {size} in generator run arguments")
        );
    }
}

#[test]
fn built_role_size_arguments_are_reserved_for_the_generator() {
    for platform in platforms() {
        for command in [
            "argv = ['python3', '{source}', '{size}']",
            "shell = { interpreter = ['sh', '-c'], script = 'echo', args = ['{source}', '{size}'] }",
        ] {
            for (role, prefix) in [
                ("stress.brute", ""),
                ("check.checker", "[check]\nkind = 'checker'"),
                ("check.checkers.named", ""),
                ("check.validator", ""),
                ("check.run_twice.bridge", "kind = 'run_twice'"),
                (
                    "check.interactive.interactor",
                    "[check]\nkind = 'interactive'\nanswer = 'none'\n[check.interactive]\nchecking = 'interactor'",
                ),
            ] {
                let brute = if role == "stress.brute" {
                    ""
                } else {
                    "brute = { program = 'brute' }"
                };
                let profile = if role == "stress.brute" {
                    ""
                } else {
                    "profile = 'testlib'"
                };
                let text = format!(
                    "{prefix}\n[stress]\nsize = {{ min = 1, max = 100 }}\ngenerator = {{ sources = ['gen.py'], language = 'sized' }}\n{brute}\n[{role}]\nsources = ['role.py']\nlanguage = 'sized'\n{profile}\n"
                );
                // Languages are workspace configuration, not problem layers.
                let language = format!(
                    "[languages.sized]\nsources = ['main.py']\nbuild = false\n[languages.sized.run]\n{command}\n"
                );
                let layered = |text: &str| {
                    compose(
                        &[
                            raw(&language, LayerKind::Workspace, platform),
                            raw(
                                &format!("schema = 1\n[problem]\nid = 'local:p'\n{text}"),
                                LayerKind::Problem,
                                platform,
                            ),
                        ],
                        platform,
                    )
                };
                // The same generator stage is valid with a prebuilt peer.
                let prebuilt = text.replace(
                    "sources = ['role.py']\nlanguage = 'sized'",
                    "program = 'peer'",
                );
                let config = layered(&prebuilt);
                let report = check(&config, &Selection::default());
                assert!(
                    report.diagnostics().is_empty(),
                    "{platform:?}: {prebuilt}: {:?}",
                    report.diagnostics()
                );

                let config = layered(&text);
                assert!(
                    config.diagnostics.is_empty(),
                    "{text}: {:?}",
                    config.diagnostics
                );
                let report = check(&config, &Selection::default());
                assert!(
                    report.diagnostics().iter().any(|d| {
                        d.origin.key_path == role
                            && d.message == "{size} is only available to the stress generator"
                    }),
                    "{platform:?}: {text}: {:?}",
                    report.diagnostics()
                );
            }
        }
    }
}

#[test]
fn phase_one_boundaries_unknown_keys_and_exclusive_role_forms() {
    for platform in platforms() {
        for (field, values) in [
            (
                "scoring",
                vec![
                    "{ points = true, scale = 0 }",
                    "{ points = true, scale = 1000000001 }",
                    "{ points = true, scale = 1.5 }",
                    "{ points = true, scale = '100' }",
                    "{ points = false, scale = 1 }",
                    "{ points = true, scale = 1, aggregation = 'max' }",
                ],
            ),
            (
                "checker",
                vec![
                    "{ program = 'c', sources = ['c.cpp'], profile = 'simple' }",
                    "{ program = 'c', language = 'cpp', profile = 'simple' }",
                    "{ program = 'c', entry = 'main', profile = 'simple' }",
                    "{ program = 'c', support_files = [], profile = 'simple' }",
                    "{ program = '../c', profile = 'simple' }",
                    "{ program = 'c', profile = 'custom' }",
                    "{ sources = ['c','c'], language = 'cpp', profile = 'simple' }",
                    "{ program = 'c', profile = 'simple', assets = ['a','a'] }",
                    "{ program = 'c', profile = 'simple', seed = 'env' }",
                    "{ program = 'c', profile = 'simple', extra = 1 }",
                ],
            ),
        ] {
            for value in values {
                let text = if field == "checker" {
                    format!("[check]\nkind = 'checker'\nchecker = {value}\n")
                } else {
                    CHECKER.replace(
                        "kind = 'checker'",
                        &format!("kind = 'checker'\n{field} = {value}"),
                    )
                };
                let config = problem(&text, platform);
                assert!(!config.diagnostics.is_empty(), "{text}");
                assert!(config.diagnostics.iter().all(|d| d.origin.file
                    == std::path::Path::new("problem.toml")
                    && d.origin.key_path.starts_with("check.")
                    && d.origin.line.is_some()
                    && d.origin.col.is_some()));
                assert!(check(&config, &Selection::default()).executable().is_none());
            }
        }
        for scale in [1, 1_000_000_000] {
            checked(
                &CHECKER.replace(
                    "kind = 'checker'",
                    &format!("kind = 'checker'\nscoring = {{ points = true, scale = {scale} }}"),
                ),
                platform,
            );
        }
        for field in [
            "deadline_s = 0",
            "deadline_s = '0.0004s'",
            "stdout_cap = 0",
            "stderr_cap = '1.5MiB'",
        ] {
            let text = CHECKER.replace(
                "profile = 'simple'",
                &format!("profile = 'simple', {field}"),
            );
            assert!(!problem(&text, platform).diagnostics.is_empty());
        }
        let config = checked(
            &CHECKER.replace(
                "profile = 'simple'",
                "profile = 'simple', deadline_s = '0.0005s'",
            ),
            platform,
        );
        assert_eq!(
            config
                .checker
                .as_ref()
                .unwrap()
                .deadline_ms
                .as_ref()
                .unwrap()
                .value,
            1
        );
        for (field, value) in [
            ("idle_s", "-1"),
            ("idle_s", "'0.0004s'"),
            ("checking", "'both'"),
            ("mode", "'other'"),
            ("solution_seed", "'argv'"),
        ] {
            let text = if field == "checking" {
                INTERACTIVE.replace("checking = 'interactor'", &format!("checking = {value}"))
            } else {
                INTERACTIVE.replace(
                    "checking = 'interactor'",
                    &format!("checking = 'interactor'\n{field} = {value}"),
                )
            };
            assert!(!problem(&text, platform).diagnostics.is_empty(), "{text}");
        }
        for field in [
            "deadline_s = 1",
            "stdout_cap = 1",
            "profile = 'simple'",
            "seed = 'random'",
        ] {
            let text = if field.starts_with("profile") {
                INTERACTIVE.replace("profile = 'testlib'", field)
            } else {
                INTERACTIVE.replace(
                    "profile = 'testlib'",
                    &format!("profile = 'testlib', {field}"),
                )
            };
            assert!(!problem(&text, platform).diagnostics.is_empty(), "{text}");
        }
    }
}

#[test]
fn solution_spec_fields_validate_types_and_keep_element_origins() {
    for platform in platforms() {
        for list in ["good", "bad"] {
            for (key, good) in [
                ("sources", "['ok.cpp']"),
                ("support_files", "['lib.h']"),
                ("language", "'cpp'"),
                ("entry", "'Main'"),
            ] {
                for (value, valid) in [(good, true), ("false", false)] {
                    let text = format!(
                        "{INTERACTIVE}[check.interactor_test]\n{list} = [{{ {key} = {value} }}]\n"
                    );
                    let config = problem(&text, platform);
                    assert_eq!(
                        config.diagnostics.is_empty(),
                        valid,
                        "{text}: {:?}",
                        config.diagnostics
                    );
                    let node = &config
                        .at(&["check", "interactor_test", list])
                        .unwrap()
                        .array()
                        .unwrap()[0];
                    let value = node.get(key).unwrap();
                    assert!(matches!(
                        value.provenance,
                        Provenance::File {
                            line: Some(_),
                            col: Some(_),
                            ..
                        }
                    ));
                }
            }
        }
    }
}

#[test]
fn problem_kind_rules_and_path_equality_follow_the_validation_platform() {
    for platform in platforms() {
        let document = "[problem]\nid = 'local:p'\nkind = 'interactive'\n";
        let config = compose(&[raw(document, LayerKind::Problem, platform)], platform);
        assert!(
            check(&config, &Selection::default())
                .diagnostics()
                .is_empty()
        );
        assert!(
            check(
                &config,
                &Selection {
                    operation: Operation::Test,
                    ..Selection::default()
                }
            )
            .diagnostics()
            .iter()
            .any(|d| d.message.contains("interactive problem needs"))
        );
        for text in [
            "[problem]\nid = 'local:p'\nkind = 'interactive'\n[config]\nio = { input = 'in' }\n"
                .to_owned(),
            format!("[problem]\nid = 'local:p'\n[config]\nio = {{ input = 'in' }}\n{INTERACTIVE}"),
        ] {
            let config = compose(&[raw(&text, LayerKind::Problem, platform)], platform);
            assert!(
                check(&config, &Selection::default())
                    .diagnostics()
                    .iter()
                    .any(|d| d
                        .message
                        .contains("file I/O is not allowed for interactive"))
            );
        }
        for assets in ["['INPUT/data']", "['V']"] {
            let config = problem(
                &format!(
                    "[check]\nvalidator = {{ program = 'v', profile = 'simple', assets = {assets} }}"
                ),
                platform,
            );
            assert_eq!(
                check(&config, &Selection::default())
                    .diagnostics()
                    .is_empty(),
                platform == Platform::Linux
            );
        }
    }
}

#[test]
fn invalid_inherited_role_entry_is_not_decoded_as_a_valid_string() {
    for platform in platforms() {
        let workspace = raw(
            "[languages.python]\nentry = false",
            LayerKind::Workspace,
            platform,
        );
        let problem = raw(
            "[problem]\nid = 'local:p'\n[check]\nvalidator = { sources = ['v.py'], language = 'python', profile = 'simple' }",
            LayerKind::Problem,
            platform,
        );
        let report = check(
            &compose(&[workspace, problem], platform),
            &Selection::default(),
        );
        assert_eq!(report.diagnostics().len(), 1, "{:?}", report.diagnostics());
        assert_eq!(
            report.diagnostics()[0].origin.key_path,
            "languages.python.entry"
        );
        assert!(report.executable().is_none());
    }
}

#[test]
fn invalid_inherited_artifacts_are_diagnosed_before_role_planning() {
    for platform in platforms() {
        for artifacts in ["{ file = false }", "{ dir = true, required = [false] }"] {
            let merged = compose(
                &[
                    raw(
                        &format!("schema = 1\n[languages.cpp]\nartifacts = {artifacts}"),
                        LayerKind::Workspace,
                        platform,
                    ),
                    raw(
                        "schema = 1\n[problem]\nid = 'local:p'\n[check]\nvalidator = { sources = ['v.cpp'], language = 'cpp', profile = 'simple' }",
                        LayerKind::Problem,
                        platform,
                    ),
                ],
                platform,
            );
            assert!(
                check(&merged, &Selection::default())
                    .diagnostics()
                    .iter()
                    .any(|d| d.severity == Severity::Error)
            );
        }
    }
}

fn catalog(entries: &[(&str, bool, &str)]) -> crate::tests_store::Catalog {
    let mut text = String::from("schema = 1\n");
    for (id, enabled, extra) in entries {
        use std::fmt::Write as _;
        writeln!(text, "[[test]]\nid = '{id}'\ninput = 'tests/{id}.in'\nanswer = 'tests/{id}.ans'\norigin = 'custom'\nenabled = {enabled}\n{extra}").unwrap();
    }
    match crate::tests_store::classify_catalog(text.as_bytes(), std::path::Path::new("tests.toml"))
    {
        crate::storage::Record::Valid(catalog) => catalog,
        other => panic!("invalid fixture catalog: {other:?}"),
    }
}

#[test]
fn groups_resolve_both_forms_deduplicate_and_keep_declaration_order() {
    let declarations = "[check]\nscoring = { groups = true }\n[[check.groups]]\nname = 'g1'\npoints = 0\ntests = ['sample-*', '*-1', 'sample-*']\nrequires = ['g2']\n[[check.groups]]\nname = 'g2'\npoints = 1000000000\npolicy = 'mean'\n";
    for platform in platforms() {
        let merged = problem(declarations, platform);
        let groups = merged.at(&["check", "groups"]).unwrap().array().unwrap();
        assert_eq!(groups[0].get("policy").unwrap().string(), Some("min"));
        for key in ["tests", "requires"] {
            assert!(groups[1].get(key).unwrap().array().unwrap().is_empty());
        }
        let mut check = checked(declarations, platform);
        check
            .resolve_catalog(&catalog(&[
                ("sample-1", true, ""),
                ("2", true, "group = 'g2'"),
                ("unused", false, ""),
            ]))
            .unwrap();
        assert_eq!(check.resolved_groups[0].tests, ["sample-1"]);
        assert_eq!(check.resolved_groups[1].tests, ["2"]);
        assert_eq!(
            check.resolved_groups[1].policy,
            crate::report::GroupPolicy::Mean
        );
        assert_eq!(
            check.assignments,
            [("sample-1".into(), "g1".into()), ("2".into(), "g2".into())]
        );
        assert!(check.grouped());
        let points = checked(
            &format!(
                "{CHECKER}scoring = {{ points = true, scale = 3, aggregation = 'groups' }}\n[[check.groups]]\nname = 'g'\npoints = 1\ntests = ['*']"
            ),
            platform,
        );
        assert!(points.grouped());
    }
}

#[test]
fn large_literal_and_prefixed_group_patterns_keep_catalog_order() {
    let ids: Vec<_> = (0..3000).map(|i| format!("t{i:04}")).collect();
    let entries: Vec<_> = ids.iter().rev().map(|id| (id.as_str(), true, "")).collect();
    let catalog = catalog(&entries);
    let mut check = checked(
        "[check]\nscoring={groups=true}\n[[check.groups]]\nname='g'\npoints=1\ntests=['*']\n",
        Platform::Linux,
    );
    check.groups[0].tests = ids
        .iter()
        .enumerate()
        .map(|(i, id)| {
            if i % 2 == 0 {
                id.clone()
            } else {
                format!("{id}*")
            }
        })
        .collect();
    check.resolve_catalog(&catalog).unwrap();
    assert!(check.resolved_groups[0].tests.iter().eq(ids.iter().rev()));
    assert!(
        check
            .assignments
            .iter()
            .map(|(id, _)| id)
            .eq(ids.iter().rev())
    );
    check.groups[0].tests.push("t9999*".into());
    assert!(
        check
            .resolve_catalog(&catalog)
            .unwrap_err()
            .contains("matches no enabled test")
    );
}

#[test]
fn group_catalog_errors_are_effective_errors_even_before_selection() {
    for platform in platforms() {
        for (patterns, entries) in [
            (
                "['a']",
                vec![("a", true, "group = 'g'"), ("b", true, "group = 'h'")],
            ),
            (
                "['a']",
                vec![("a", true, "group = 'h'"), ("b", true, "group = 'h'")],
            ),
            (
                "['missing*']",
                vec![("a", true, ""), ("b", true, "group = 'h'")],
            ),
            ("['a']", vec![("a", false, ""), ("b", true, "group = 'h'")]),
            ("[]", vec![("a", true, ""), ("b", true, "group = 'h'")]),
            ("['a']", vec![("a", true, ""), ("b", true, "")]),
            (
                "['a']",
                vec![("a", true, ""), ("b", true, "group = 'unknown'")],
            ),
        ] {
            let mut check = checked(
                &format!(
                    "[check]\nscoring = {{ groups = true }}\n[[check.groups]]\nname = 'g'\npoints = 1\ntests = {patterns}\n[[check.groups]]\nname = 'h'\npoints = 1"
                ),
                platform,
            );
            assert!(
                check.resolve_catalog(&catalog(&entries)).is_err(),
                "{patterns} {entries:?}"
            );
        }
        let mut check = checked("", platform);
        assert!(
            check
                .resolve_catalog(&catalog(&[("a", false, "group = 'g'")]))
                .is_err()
        );
    }
}

#[test]
fn group_dag_names_counts_and_schema_are_validated_on_every_platform() {
    for platform in platforms() {
        for invalid in [
            "requires = ['g']",
            "requires = ['missing']",
            "requires = ['h', 'h']",
        ] {
            let config = problem(
                &format!(
                    "[check]\nscoring = {{ groups = true }}\n[[check.groups]]\nname = 'g'\npoints = 0\n{invalid}\n[[check.groups]]\nname = 'h'\npoints = 0\nrequires = ['g']"
                ),
                platform,
            );
            assert!(check(&config, &Selection::default()).executable().is_none());
        }
        for count in [64, 65] {
            use std::fmt::Write as _;
            let mut declarations = String::from("[check]\nscoring = { groups = true }\n");
            for i in 0..count {
                writeln!(declarations, "[[check.groups]]\nname = 'g{i}'\npoints = 0").unwrap();
            }
            let config = problem(&declarations, platform);
            assert_eq!(
                check(&config, &Selection::default()).executable().is_some(),
                count == 64
            );
        }
        for declaration in [
            "scoring = { groups = false }",
            "scoring = { groups = true, points = true, scale = 3 }",
            "scoring = { points = true, scale = 3 }",
            "scoring = { groups = true }",
            "groups = [{ name = 'g', points = -1 }]",
            "groups = [{ name = 'g', points = 1000000001 }]",
            "groups = [{ name = 'g', points = 1, policy = 'sum' }]",
            "groups = [{ name = 'g', points = 1, tests = ['?'] }]",
        ] {
            let config = problem(&format!("[check]\n{declaration}"), platform);
            assert!(
                check(&config, &Selection::default()).executable().is_none(),
                "{declaration}"
            );
        }
    }
}

#[test]
fn override_grammar_references_selection_and_stress_normalization() {
    for platform in platforms() {
        for count in [16, 17] {
            use std::fmt::Write as _;
            let mut declaration = String::new();
            for i in 0..count {
                writeln!(
                    declaration,
                    "[check.checkers.c{i}]\nprogram = 'missing-{i}'\nprofile = 'simple'"
                )
                .unwrap();
            }
            let merged = problem(&declaration, platform);
            assert_eq!(
                check(&merged, &Selection::default()).executable().is_some(),
                count == 16
            );
        }
        let declaration = "[check.checkers.geometry]\nprogram = 'missing'\nprofile = 'testlib'\n";
        let mut config = checked(declaration, platform);
        config
            .resolve_catalog(&catalog(&[
                ("a", true, "check = { compare = { float = 0.001 } }"),
                ("b", true, "check = { checker = 'geometry' }"),
            ]))
            .unwrap();
        assert!(matches!(
            config.overrides["a"],
            CheckOverride::Compare(Comparator::Float(_))
        ));
        let selected = config.selected(&["a".parse().unwrap()]);
        assert!(!selected.has_roles());
        assert!(!selected.named_used("geometry"));
        assert!(selected.validate_test_count(1001).is_ok());
        let selected = config.selected(&["b".parse().unwrap()]);
        assert!(selected.has_roles());
        assert!(selected.named_used("geometry"));
        assert!(selected.validate_test_count(1001).is_err());
        assert!(!selected.main_used());
        let stress = config.for_stress();
        assert!(
            stress.overrides.is_empty() && stress.checkers.is_empty() && stress.groups.is_empty()
        );
        for raw in [
            "{}",
            "false",
            "{ checker = 'geometry', compare = { exact = true } }",
            "{ checker = 'geometry', extra = true }",
            "{ checker = 'unknown' }",
            "{ compare = {} }",
        ] {
            assert!(
                config
                    .resolve_catalog(&catalog(&[("a", false, &format!("check = {raw}"))]))
                    .is_err(),
                "{raw}"
            );
        }
        let mut interactive = checked(INTERACTIVE, platform);
        assert!(
            interactive
                .resolve_catalog(&catalog(&[(
                    "a",
                    false,
                    "check = { compare = { tokens = true } }"
                )]))
                .is_err()
        );
        for scoring in [
            "scoring = { groups = true }",
            "scoring = { points = true, scale = 3, aggregation = 'groups' }",
        ] {
            let prefix = if scoring.contains("points") {
                CHECKER
            } else {
                "[check]\n"
            };
            let config = checked(
                &format!("{prefix}{scoring}\n[[check.groups]]\nname = 'g'\npoints = 0"),
                platform,
            );
            assert!(config.for_stress().groups.is_empty());
            assert!(!config.for_stress().grouped());
        }
    }
}

#[test]
fn override_tables_and_inline_tables_ignore_value_comments() {
    for platform in platforms() {
        for declaration in [
            "check = { compare = { tokens = true } } # judge choice",
            "[test.check]\ncompare = { tokens = true } # judge choice",
            "[test.check.compare]\ntokens = true # judge choice",
        ] {
            let mut config = checked("", platform);
            config
                .resolve_catalog(&catalog(&[("a", true, declaration)]))
                .unwrap();
            assert_eq!(
                config.overrides["a"],
                CheckOverride::Compare(Comparator::Tokens)
            );
        }
    }
}

#[test]
fn two_pass_defaults_bridge_rules_and_reserved_assets_on_every_platform() {
    for platform in platforms() {
        let config = checked("kind = 'run_twice'\n", platform);
        let twice = config.run_twice.as_ref().unwrap();
        assert!(!twice.checker_run1 && twice.bridge.is_none());
        assert!(config.validate_test_count(1000).is_ok());
        assert!(config.validate_test_count(1001).is_err());
        let config = checked(
            "kind = 'run_twice'\n[check.run_twice]\nbridge = { program = 'bridge', profile = 'testlib' }\n",
            platform,
        );
        assert_eq!(
            config.run_twice.unwrap().bridge.unwrap().profile.value,
            JudgeProfile::Testlib
        );
        for declaration in [
            "kind = 'batch'\n[check.run_twice]\nchecker_run1 = false",
            "kind = 'run_twice'\n[check.run_twice]\nbridge = { program = 'b', profile = 'simple' }",
            "kind = 'run_twice'\n[check.run_twice]\nbridge = { program = 'b', profile = 'testlib', seed = 'none' }",
            "kind = 'run_twice'\n[config]\nio = {input = 'in'}",
            "kind = 'run_twice'\n[check]\nkind = 'interactive'\n[check.interactive]\nchecking = 'interactor'\ninteractor = {program = 'i', profile = 'testlib'}",
            "kind = 'run_twice'\n[check.interactor_test]\ngood = []",
            "kind = 'run_twice'\n[check.interactive]\npersistent = false",
            "kind = 'run_twice'\n[check.run_twice]\nunknown = true",
            "kind = 'run_twice'\n[config.run]\nargv = ['sh', '{run}']",
        ] {
            let merged = problem(declaration, platform);
            assert!(
                check(&merged, &Selection::default()).executable().is_none(),
                "{declaration}"
            );
        }
        for root in ["input", "output", "answer", "report", "run1", "transcript"] {
            for role in ["checker", "run_twice.bridge", "checkers.named"] {
                let declarations = format!(
                    "kind = 'run_twice'\n[check]\nkind = 'checker'\nchecker = {{program = 'c', profile = 'testlib'}}\n[check.{role}]\nprogram = 'b'\nprofile = 'testlib'\nassets = ['{root}/data']\n"
                );
                // Main checker uses its own table rather than redefining an inline table.
                let declarations = if role == "checker" {
                    declarations.replace("checker = {program = 'c', profile = 'testlib'}\n", "")
                } else {
                    declarations
                };
                let merged = problem(&declarations, platform);
                assert!(
                    check(&merged, &Selection::default()).executable().is_none(),
                    "{declarations}"
                );
            }
        }
        checked(
            "kind='run_twice'\n[check.validator]\nprogram='v'\nprofile='simple'\nassets=['run1/data']\n",
            platform,
        );
    }
}

#[test]
fn two_pass_run1_requires_an_enabled_catalog_checker_and_stress_uses_main() {
    for platform in platforms() {
        let main = "kind = 'run_twice'\n[check]\nkind = 'checker'\nchecker = {program = 'c', profile = 'simple'}\n[check.run_twice]\nchecker_run1 = true\n";
        for entries in [
            vec![],
            vec![("a", true, "check = {compare = {tokens = true}}")],
            vec![("a", false, "")],
        ] {
            let mut config = checked(main, platform);
            assert!(config.resolve_catalog(&catalog(&entries)).is_err());
        }
        let mut config = checked(main, platform);
        config
            .resolve_catalog(&catalog(&[
                ("a", true, ""),
                ("b", true, "check = {compare = {tokens = true}}"),
            ]))
            .unwrap();
        let named = "kind = 'run_twice'\n[check.checkers.named]\nprogram = 'c'\nprofile = 'simple'\n[check.run_twice]\nchecker_run1 = true\n";
        let mut config = checked(named, platform);
        config
            .resolve_catalog(&catalog(&[("a", true, "check = {checker = 'named'}")]))
            .unwrap();
        for (declaration, valid) in [(main, true), (named, false)] {
            let merged = problem(
                &format!(
                    "{declaration}\n[stress]\ngenerator = {{program = 'g'}}\nbrute = {{program = 'b'}}\n"
                ),
                platform,
            );
            let report = check(
                &merged,
                &Selection {
                    operation: Operation::Stress,
                    ..Default::default()
                },
            );
            assert_eq!(
                report.executable().is_some(),
                valid,
                "{:?}",
                report.diagnostics()
            );
        }
    }
}

#[test]
fn two_pass_plan_order_builds_caps_and_reservation() {
    use crate::jobs::plan::{ExecutionRole as E, PlanError, plan_test_job, validate_test_plan};
    use crate::report::RoleName as R;
    for platform in platforms() {
        let mut config = checked(
            "kind='run_twice'\n[check]\nkind='checker'\nchecker={sources=['checker.cpp'],language='cpp',profile='simple'}\nvalidator={sources=['validator.cpp'],language='cpp',profile='simple'}\n[check.run_twice]\nbridge={sources=['bridge.cpp'],language='cpp',profile='testlib'}\nchecker_run1=true\n",
            platform,
        );
        let target = TargetPlan::for_role(config.checker.as_deref().unwrap());
        config
            .resolve_catalog(&catalog(&[("a", true, "")]))
            .unwrap();
        let plan = plan_test_job(
            &target,
            Some(&config),
            1000,
            0,
            false,
            std::path::Path::new("job"),
        )
        .unwrap();
        assert_eq!(plan.executions.len(), 5004);
        assert_eq!(plan.shape.test_bound().unwrap(), 28672);
        assert_eq!(plan.report_bytes, 170401792);
        assert_eq!(
            plan.executions
                .iter()
                .take(9)
                .map(|e| e.role)
                .collect::<Vec<_>>(),
            [
                E::SolutionBuild,
                E::RoleBuild(R::Checker),
                E::RoleBuild(R::Validator),
                E::RoleBuild(R::Bridge),
                E::Judge(R::Validator),
                E::Pass(1),
                E::Judge(R::Bridge),
                E::Pass(2),
                E::Judge(R::Checker)
            ]
        );
        assert_eq!(
            validate_test_plan(&target, Some(&config), 1001, 0, false),
            Err(PlanError::JudgedTestCap)
        );
        assert_eq!(
            validate_test_plan(&target, Some(&config), 1001, 5000, false),
            Err(PlanError::ExecutionCap)
        );
        assert!(!config.judge_selection_dependent());
        config
            .checkers
            .insert("named".into(), *config.checker.clone().unwrap());
        config
            .resolve_catalog(&catalog(&[("a", true, "check={checker='named'}")]))
            .unwrap();
        let selected = config.selected(&["a".parse().unwrap()]);
        let named = plan_test_job(
            &target,
            Some(&selected),
            1,
            0,
            false,
            std::path::Path::new("job"),
        )
        .unwrap();
        assert_eq!(named.executions[1].role, E::RoleBuild(R::Checker));
        assert_eq!(named.executions[1].name.as_deref(), Some("named"));
        assert_eq!(named.executions[2].role, E::RoleBuild(R::Validator));
        assert_eq!(named.executions[3].role, E::RoleBuild(R::Bridge));
        assert_eq!(named.executions.len(), 9);
        let compare = checked("kind='run_twice'\n", platform);
        assert_eq!(
            validate_test_plan(&target, Some(&compare), 1001, 0, false),
            Err(PlanError::JudgedTestCap)
        );
        assert_eq!(
            validate_test_plan(&target, Some(&compare), 1000, 0, false)
                .unwrap()
                .planned,
            2001
        );
    }
}
