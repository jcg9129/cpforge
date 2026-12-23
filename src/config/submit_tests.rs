use super::*;

fn layer(text: &str, kind: LayerKind, platform: Platform) -> RawLayer {
    parse(
        text.as_bytes(),
        &LayerSource {
            kind,
            file: if platform == Platform::Windows {
                r"C:\config\submit.toml".into()
            } else {
                "/config/submit.toml".into()
            },
        },
        &Environment::default(),
        platform,
    )
}

fn report(text: &str, platform: Platform) -> CheckReport {
    check(
        &compose(&[layer(text, LayerKind::Workspace, platform)], platform),
        &Selection {
            language: Some("cpp".into()),
            ..Selection::default()
        },
    )
}

fn platforms() -> [Platform; 3] {
    [Platform::Linux, Platform::Macos, Platform::Windows]
}

#[test]
fn submit_table_has_typed_placeholders_defaults_and_provenance() {
    let text = "[languages.cpp.submit]\nargv=['distill','--judge','{judge}','-o','{submit_file}','g++','{solution_sources}']\n";
    for platform in platforms() {
        let report = report(text, platform);
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        let target = report.universe().selected.as_ref().unwrap();
        let submit = target.submit.as_ref().unwrap();
        assert_eq!(submit.kind, StageKind::Submit);
        assert_eq!(submit.node.get("test").unwrap().boolean(), Some(true));
        assert_eq!(
            submit.node.get("deadline_s").unwrap().typed,
            Some(TypedValue::Milliseconds(60_000))
        );
        for key in ["stdout_cap", "stderr_cap"] {
            assert_eq!(
                submit.node.get(key).unwrap().typed,
                Some(TypedValue::Bytes(1 << 20))
            );
        }
        assert_eq!(submit.stdout_policy, CapPolicy::Discard);
        assert_eq!(submit.stderr_policy, CapPolicy::Discard);
        assert!(submit.explicitly_set("argv"));
        assert!(!submit.explicitly_set("deadline_s"));
        assert_eq!(
            submit
                .deferred
                .iter()
                .map(|v| v.placeholder)
                .collect::<Vec<_>>(),
            [
                Placeholder::Judge,
                Placeholder::SubmitFile,
                Placeholder::SolutionSources
            ]
        );
        for value in &submit.deferred {
            assert_eq!(value.origin.line, Some(2));
            assert!(matches!(value.provenance, Provenance::File { .. }));
        }
    }
}

#[test]
fn submission_placeholder_declarations_are_effective_errors() {
    for platform in platforms() {
        for placeholder in [
            "workspace",
            "problem_dir",
            "artifact",
            "artifact_dir",
            "test_input",
            "test_answer",
            "iteration",
        ] {
            let text = format!("[languages.cpp.submit]\nargv=['distill','{{{placeholder}}}']\n");
            let raw = layer(&text, LayerKind::Workspace, platform);
            assert!(
                raw.diagnostics.is_empty(),
                "{placeholder}: {:?}",
                raw.diagnostics
            );
            let report = check(&compose(&[raw], platform), &Selection::default());
            assert_eq!(
                report.diagnostics().len(),
                1,
                "{placeholder}: {:?}",
                report.diagnostics()
            );
            let diagnostic = &report.diagnostics()[0];
            assert!(diagnostic.message.contains(&format!("{{{placeholder}}}")));
            assert_eq!(diagnostic.origin.key_path, "languages.cpp.submit.argv[1]");
            assert!(report.executable().is_none());
        }
        for stage in [
            "languages.cpp.build",
            "languages.cpp.run",
            "commands.bundle",
        ] {
            for placeholder in ["submit_dir", "submit_file", "judge", "solution_sources"] {
                let text = format!("[{stage}]\nargv=['program','{{{placeholder}}}']\n");
                let raw = layer(&text, LayerKind::Workspace, platform);
                assert!(raw.diagnostics.is_empty());
                let report = check(&compose(&[raw], platform), &Selection::default());
                assert!(
                    report
                        .diagnostics()
                        .iter()
                        .any(|d| d.message.contains(&format!("{{{placeholder}}}"))),
                    "{text}: {:?}",
                    report.diagnostics()
                );
                assert!(report.executable().is_none());
            }
        }
    }
}

#[test]
fn absent_and_empty_submit_tables_are_distinct() {
    for platform in platforms() {
        for (text, exists) in [
            (
                "[languages.cpp.submit.windows]\nargv=['distill']\n",
                platform == Platform::Windows,
            ),
            (
                "[languages.cpp.submit.unix]\nargv=['distill']\n",
                platform != Platform::Windows,
            ),
        ] {
            let report = report(text, platform);
            assert!(
                report.diagnostics().is_empty(),
                "{:?}",
                report.diagnostics()
            );
            assert_eq!(
                report
                    .universe()
                    .selected
                    .as_ref()
                    .unwrap()
                    .submit
                    .is_some(),
                exists
            );
        }
        let report = report("[languages.cpp.submit]\ntest=false\n", platform);
        assert_eq!(report.diagnostics().len(), 1);
        assert_eq!(
            report.diagnostics()[0].message,
            "submit stage has no command"
        );
        assert!(report.executable().is_none());
    }
}

#[test]
fn submit_merges_fields_but_replaces_command_and_probe_as_units() {
    for platform in platforms() {
        let lower = layer(
            "[languages.cpp.submit]\nargv=['lower','{submit_file}']\njudge='atcoder'\ntest=false\ndeadline_s=3\nversion={argv=['lower','--version'],expect='lower'}\n",
            LayerKind::OverrideUser,
            platform,
        );
        let higher = layer(
            "[languages.cpp.submit]\nshell={interpreter=['sh','-c'],script='literal {judge}',args=['{judge}']}\nversion={argv=['higher','--version'],expect='higher'}\n",
            LayerKind::Workspace,
            platform,
        );
        let merged = compose(&[lower, higher], platform);
        let report = check(
            &merged,
            &Selection {
                language: Some("cpp".into()),
                ..Selection::default()
            },
        );
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        let submit = report
            .universe()
            .selected
            .as_ref()
            .unwrap()
            .submit
            .as_ref()
            .unwrap();
        assert!(submit.node.get("argv").is_none());
        assert_eq!(submit.node.get("judge").unwrap().string(), Some("atcoder"));
        assert_eq!(submit.node.get("test").unwrap().boolean(), Some(false));
        assert_eq!(
            submit.node.get("deadline_s").unwrap().typed,
            Some(TypedValue::Milliseconds(3000))
        );
        assert_eq!(
            submit.node.at(&["version", "expect"]).unwrap().string(),
            Some("higher")
        );
        assert_eq!(submit.deferred.len(), 1); // scripts and env are literal
        assert_eq!(submit.deferred[0].placeholder, Placeholder::Judge);
        let incomplete = layer(
            "[languages.cpp.submit]\nversion={argv=['higher','--version']}\n",
            LayerKind::Workspace,
            platform,
        );
        let raw = incomplete.diagnostics;
        assert!(raw.iter().any(|d| d.message.contains("expect")));
    }
}

#[test]
fn version_argv_never_accepts_braces_and_problem_submit_is_unknown() {
    for platform in platforms() {
        for argument in ["{sources}", "{{sources}}", "x}", "{x", "{}"] {
            let text = format!(
                "[languages.cpp.submit]\nargv=['distill']\nversion={{argv=['distill','{argument}'],expect='version'}}\n"
            );
            let raw = layer(&text, LayerKind::Workspace, platform);
            assert!(
                raw.diagnostics
                    .iter()
                    .any(|d| d.message.contains("no placeholders or braces")),
                "{text}: {:?}",
                raw.diagnostics
            );
        }
        let raw = layer(
            "[problem]\nid='local:p'\n[config.submit]\nclipboard=false\n",
            LayerKind::Problem,
            platform,
        );
        assert!(
            raw.diagnostics
                .iter()
                .any(|d| d.message == "unknown configuration key"),
            "{:?}",
            raw.diagnostics
        );
    }
}

#[test]
fn solution_sources_is_multi_and_escaped_braces_remain_literal() {
    for platform in platforms() {
        for command in [
            "argv=['{solution_sources}']",
            "argv=['distill','prefix{solution_sources}']",
            "argv=['distill']\ncwd={path='{solution_sources}'}",
        ] {
            let raw = layer(
                &format!("[languages.cpp.submit]\n{command}\n"),
                LayerKind::Workspace,
                platform,
            );
            assert!(
                raw.diagnostics
                    .iter()
                    .any(|d| d.message.contains("multi placeholder")),
                "{command}: {:?}",
                raw.diagnostics
            );
        }
        let report = report(
            "[languages.cpp.submit]\nargv=['distill','{{submit_file}}','{{solution_sources}}']\n",
            platform,
        );
        assert!(report.diagnostics().is_empty());
        let submit = report
            .universe()
            .selected
            .as_ref()
            .unwrap()
            .submit
            .as_ref()
            .unwrap();
        assert!(submit.deferred.is_empty());
        let argument = &submit.node.get("argv").unwrap().array().unwrap()[1];
        let Some(TypedValue::Text(text)) = &argument.typed else {
            panic!("text");
        };
        assert_eq!(text.tokens, [Token::Literal("{submit_file}".into())]);
    }
}

#[test]
fn version_expect_is_bounded_and_reports_errors_with_invalid_argv() {
    for platform in platforms() {
        let greek = layer(
            r"[languages.cpp.submit]
argv=['distill']
version={argv=['distill'],expect='\p{Greek}+'}
",
            LayerKind::Workspace,
            platform,
        );
        assert!(greek.diagnostics.is_empty(), "{:?}", greek.diagnostics);
        let raw = layer(
            "[languages.cpp.submit]\nargv=['distill']\nversion={argv=['distill','{sources}'],expect='('}\n",
            LayerKind::Workspace,
            platform,
        );
        assert_eq!(raw.diagnostics.len(), 2, "{:?}", raw.diagnostics);
        assert!(
            raw.diagnostics
                .iter()
                .any(|d| d.message.contains("invalid version expect"))
        );
        let raw = layer(
            "[languages.cpp.submit]\nargv=['distill']\nversion={argv=['distill'],expect='a{100000}'}\n",
            LayerKind::Workspace,
            platform,
        );
        assert!(
            raw.diagnostics
                .iter()
                .any(|d| d.message.contains("invalid version expect"))
        );
    }
}

#[test]
fn submit_profile_names_and_false_are_allowed_only_in_language_submit_settings() {
    for platform in platforms() {
        for prefix in ["languages.cpp", "sites.local.languages.cpp"] {
            let raw = layer(
                &format!("[{prefix}]\nsubmit=false\n"),
                LayerKind::Workspace,
                platform,
            );
            assert!(raw.diagnostics.is_empty(), "{:?}", raw.diagnostics);
            for value in ["'linux'", "'bad.name'", "''", "1", "false"] {
                let raw = layer(
                    &format!("[{prefix}.submit]\nargv=['inline']\nprofile={value}\n"),
                    LayerKind::Workspace,
                    platform,
                );
                assert!(
                    raw.diagnostics
                        .iter()
                        .any(|d| d.origin.key_path == format!("{prefix}.submit.profile"))
                );
            }
        }
        for prefix in [
            "languages.cpp.profiles.judge",
            "sites.local.languages.cpp.profiles.judge",
        ] {
            let raw = layer(
                &format!("[{prefix}]\nsubmit=false\n"),
                LayerKind::Workspace,
                platform,
            );
            assert!(!raw.diagnostics.is_empty());
        }
        let raw = layer(
            "[problem]\nid='local:p'\n[config]\nsubmit=false\n",
            LayerKind::Problem,
            platform,
        );
        assert!(
            raw.diagnostics
                .iter()
                .any(|d| d.message == "unknown configuration key"),
            "{:?}",
            raw.diagnostics
        );
        let report = report(
            "[languages.cpp.profiles.judge.build]\nargv=['cc']\n[languages.cpp.submit]\nargv=['inline']\nprofile='judg'\n",
            platform,
        );
        assert!(
            report
                .diagnostics()
                .iter()
                .any(|d| d.origin.key_path == "languages.cpp.submit.profile"
                    && d.message.contains("did you mean \"judge\""))
        );
    }
}

#[test]
fn submit_profile_without_any_defined_profiles_suggests_where_to_define_one() {
    let report = report(
        "[languages.custom]\nsources=['main.txt']\n[languages.custom.run]\nargv=['runner','{source}']\n[languages.custom.submit]\nargv=['inline']\nprofile='judge'\n",
        Platform::Linux,
    );
    assert!(report.diagnostics().iter().any(|d| {
        d.origin.key_path == "languages.custom.submit.profile"
            && d.message
                .contains("define [languages.custom.profiles.judge]")
    }));
}
