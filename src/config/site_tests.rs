//! Site contributions use the ordinary stage merger on every platform.
use super::*;

fn layer(text: &str, kind: LayerKind, platform: Platform) -> RawLayer {
    parse(
        text.as_bytes(),
        &LayerSource {
            kind,
            file: match kind {
                LayerKind::Problem => "problem.toml",
                LayerKind::Workspace => "workspace.toml",
                _ => "user.toml",
            }
            .into(),
        },
        &Environment::default(),
        platform,
    )
}

fn compose_config(user: &str, workspace: &str, problem: &str, platform: Platform) -> MergedConfig {
    compose(
        &[
            layer(user, LayerKind::DefaultUser, platform),
            layer(workspace, LayerKind::Workspace, platform),
            layer(problem, LayerKind::Problem, platform),
        ],
        platform,
    )
}

fn problem(id: &str, extra: &str) -> String {
    format!("[problem]\nid = '{id}'\n[config]\nlanguage = 'cpp'\n{extra}")
}

fn target(config: &MergedConfig, profile: Option<&str>) -> ComposedTarget {
    let report = check(
        config,
        &Selection {
            problem: true,
            profile: profile.map(str::to_owned),
            ..Selection::default()
        },
    );
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    report.universe().selected.clone().unwrap()
}

fn command(stage: &ComposedStage) -> &str {
    stage.node.get("argv").unwrap().array().unwrap()[0]
        .string()
        .unwrap()
}

#[test]
fn every_pair_and_all_four_contributions_obey_specificity_before_layer() {
    for platform in [Platform::Linux, Platform::Macos, Platform::Windows] {
        let os = match platform {
            Platform::Linux => "linux",
            Platform::Macos => "macos",
            Platform::Windows => "windows",
        };
        // All subsets include every ordered pair, the full chain, and absence.
        for mask in 0..16 {
            for stage in ["build", "run"] {
                for overlays in [false, true] {
                    for profile in [None, Some("debug")] {
                        if mask == 0 && profile.is_some() {
                            continue;
                        }
                        let mut user = String::new();
                        let mut workspace = String::new();
                        let mut expected = None;
                        for i in 0..4 {
                            if mask & (1 << i) == 0 {
                                continue;
                            }
                            let prefix = if i < 2 {
                                "languages.cpp"
                            } else {
                                "sites.codeforces.languages.cpp"
                            };
                            let prefix = profile.map_or_else(
                                || prefix.to_owned(),
                                |profile| format!("{prefix}.profiles.{profile}"),
                            );
                            let overlay = if overlays {
                                format!(".{os}")
                            } else {
                                String::new()
                            };
                            let text = format!(
                                "[{prefix}.{stage}]\nargv = ['base{i}']\n[{prefix}{overlay}.{stage}]\n"
                            );
                            // Without overlays there must be only one table declaration.
                            let text = if overlays {
                                format!("{text}argv = ['winner{i}']\n")
                            } else {
                                format!("[{prefix}.{stage}]\nargv = ['winner{i}']\n")
                            };
                            if i % 2 == 0 {
                                user.push_str(&text);
                            } else {
                                workspace.push_str(&text);
                            }
                            expected = Some(format!("winner{i}"));
                        }
                        let config = compose_config(
                            &user,
                            &workspace,
                            &problem("codeforces:1950-a", ""),
                            platform,
                        );
                        let target = target(&config, profile);
                        let effective = if stage == "build" {
                            target.build.as_ref().unwrap()
                        } else {
                            &target.run
                        };
                        if let Some(expected) = expected {
                            assert_eq!(command(effective), expected, "{platform:?} {mask} {stage}");
                            if overlays {
                                assert!(
                                    effective
                                        .node
                                        .get("argv")
                                        .unwrap()
                                        .overlay
                                        .as_ref()
                                        .unwrap()
                                        .contains(os)
                                );
                            }
                        } else {
                            assert_eq!(
                                effective.node.get("argv").unwrap().provenance,
                                Provenance::BuiltIn
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn profiles_replace_site_commands_and_site_profiles_override_generic_profiles() {
    for platform in [Platform::Linux, Platform::Macos, Platform::Windows] {
        let user = "[sites.codeforces.languages.cpp.build]\nargv=['site']\n\
                    [languages.cpp.profiles.debug.build]\nargv=['user-debug']\n\
                    [sites.codeforces.languages.cpp.profiles.debug.build]\nargv=['site-debug']\n";
        let workspace = "[languages.cpp.profiles.debug.build]\nargv=['workspace-debug']\n";
        let id = problem("codeforces:1950-a", "");
        let config = compose_config(user, workspace, &id, platform);
        assert_eq!(
            command(target(&config, None).build.as_ref().unwrap()),
            "site"
        );
        assert_eq!(
            command(target(&config, Some("debug")).build.as_ref().unwrap()),
            "site-debug"
        );
        let fallback = compose_config(
            "[sites.codeforces.languages.cpp.build]\nargv=['site']\n",
            workspace,
            &id,
            platform,
        );
        assert_eq!(
            command(target(&fallback, Some("debug")).build.as_ref().unwrap()),
            "workspace-debug"
        );
        let only_site = compose_config(
            "[sites.codeforces.languages.cpp.profiles.custom.run]\nargv=['custom']\n",
            "",
            &id,
            platform,
        );
        assert_eq!(command(&target(&only_site, Some("custom")).run), "custom");
    }
}

#[test]
fn sites_are_matched_from_identity_for_placeholders_fetched_and_mixed_contest_members() {
    let user = "[sites.atcoder]\nlanguage='ja'\n\
                [sites.atcoder.languages.cpp.build]\nargv=['atcoder']\n\
                [sites.codeforces.languages.cpp.build]\nargv=['codeforces']\n\
                [sites.local.languages.cpp.build]\nargv=['local']\n\
                [sites.poj.languages.cpp.build]\nargv=['poj']\n";
    for (id, expected) in [
        ("atcoder:abc086_a", "atcoder"),
        ("codeforces:1950-a", "codeforces"),
        ("local:sum", "local"),
        ("poj:1000", "poj"),
    ] {
        for metadata in ["", "title='Fetched title'\n"] {
            let document = format!("[problem]\nid='{id}'\n{metadata}[config]\nlanguage='cpp'\n");
            let config = compose_config(user, "", &document, Platform::Linux);
            assert_eq!(
                config.matched_site.as_ref().unwrap().string(),
                Some(expected)
            );
            let build = target(&config, None).build.unwrap();
            assert_eq!(command(&build), expected);
            assert!(
                build
                    .node
                    .get("argv")
                    .unwrap()
                    .origin
                    .key_path
                    .starts_with(&format!("sites.{expected}.languages.cpp.build"))
            );
            assert_eq!(
                config
                    .at(&["sites", "atcoder", "language"])
                    .unwrap()
                    .string(),
                Some("ja")
            );
        }
    }
    // The identity is also retained when there is no [config] at all.
    let config = compose_config(
        user,
        "default_language='cpp'",
        "[problem]\nid='local:sum'",
        Platform::Linux,
    );
    assert_eq!(
        command(target(&config, None).build.as_ref().unwrap()),
        "local"
    );
}

#[test]
fn checker_and_validator_use_site_language_rows_without_solution_profile() {
    let config = compose_config(
        "[sites.atcoder.languages.cpp.build]\nargv=['atcoder-compiler']\n\
         [sites.atcoder.languages.cpp.run]\nargv=['atcoder-run']\n",
        "",
        &problem(
            "atcoder:abc086_a",
            "[check]\nkind='checker'\n\
          checker={sources=['checker.cpp'], language='cpp', profile='simple'}\n\
          validator={sources=['validator.cpp'], language='cpp', profile='simple'}\n",
        ),
        Platform::Linux,
    );
    let report = check(&config, &Selection::default());
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let check = report.universe().check.as_ref().unwrap();
    for role in [&check.checker, &check.validator] {
        let plan = TargetPlan::for_role(role.as_ref().unwrap());
        let StageCommand::Argv(argv) = &plan.build.as_ref().unwrap().command else {
            panic!("argv")
        };
        assert_eq!(argv[0].unexpanded, "atcoder-compiler");
        assert!(
            argv[0]
                .origin
                .key_path
                .starts_with("sites.atcoder.languages.cpp.build")
        );
        let StageCommand::Argv(argv) = &plan.run.command else {
            panic!("argv")
        };
        assert_eq!(argv[0].unexpanded, "atcoder-run");
    }
}

#[test]
fn site_names_are_phase_one_and_language_references_are_phase_two_with_suggestions() {
    let unknown = layer(
        "[sites.codeforce.languages.cpp.build]\nargv=['cc']",
        LayerKind::Workspace,
        Platform::Linux,
    );
    assert!(
        unknown
            .diagnostics
            .iter()
            .any(|d| d.message.contains("did you mean \"codeforces\""))
    );
    let user = layer(
        "[sites.atcoder.languages.cp.build]\nargv=['cc']",
        LayerKind::DefaultUser,
        Platform::Linux,
    );
    assert!(user.diagnostics.is_empty());
    let report = check(&compose(&[user], Platform::Linux), &Selection::default());
    assert!(
        report
            .diagnostics()
            .iter()
            .any(|d| d.origin.key_path == "sites.atcoder.languages.cp"
                && d.message.contains("did you mean \"cpp\""))
    );
    let config = compose_config(
        "[sites.local.languages.custom.run]\nargv=['custom']",
        "[languages.custom]\nsources=['main.custom']\n[languages.custom.run]\nargv=['custom']",
        &problem("local:sum", ""),
        Platform::Linux,
    );
    assert!(
        !check(&config, &Selection::default())
            .diagnostics()
            .iter()
            .any(|d| d.message.contains("unknown language"))
    );
}

#[test]
fn site_language_rejects_non_stage_settings_and_problem_layer_sites() {
    for key in [
        "sources",
        "extensions",
        "artifacts",
        "entry",
        "template",
        "support_files",
        "solution_files",
        "checker",
        "stress",
        "commands",
        "hooks",
        "limits",
    ] {
        for prefix in [
            "sites.local.languages.cpp",
            "sites.local.languages.cpp.linux",
            "sites.local.languages.cpp.profiles.debug",
            "sites.local.languages.cpp.profiles.debug.windows",
        ] {
            let raw = layer(
                &format!("[{prefix}]\n{key}={{}}"),
                LayerKind::Workspace,
                Platform::Linux,
            );
            assert!(
                raw.diagnostics
                    .iter()
                    .any(|d| d.origin.key_path == format!("{prefix}.{key}")),
                "{prefix}.{key}"
            );
        }
    }
    let raw = layer(
        &problem(
            "local:sum",
            "[config.sites.local.languages.cpp.build]\nargv=['cc']",
        ),
        LayerKind::Problem,
        Platform::Linux,
    );
    assert!(
        raw.diagnostics
            .iter()
            .any(|d| d.origin.key_path == "config.sites"
                && d.message.contains("problem config layer"))
    );
}

#[test]
fn site_resets_and_command_form_changes_keep_stage_merge_semantics() {
    let config = compose_config(
        "[sites.local.languages.cpp]\nbuild=false\n[sites.local.languages.cpp.run]\nshell={interpreter=['sh','-c'],script='echo ok'}\n",
        "[languages.cpp.build]\nargv=['generic']\n[sites.local.languages.cpp.build]\nargv=['site']\n",
        &problem("local:sum", ""),
        Platform::Linux,
    );
    let resolved = target(&config, None);
    assert_eq!(command(resolved.build.as_ref().unwrap()), "site");
    assert!(resolved.run.node.get("argv").is_none());
    assert!(resolved.run.node.get("shell").is_some());
    let config = compose_config(
        "[sites.local.languages.cpp]\nbuild=false",
        "",
        &problem("local:sum", ""),
        Platform::Linux,
    );
    assert!(target(&config, None).build.is_none());
}

#[test]
fn site_stage_and_language_overlays_resolve_inner_first_and_before_layer_merge() {
    for platform in [Platform::Linux, Platform::Macos, Platform::Windows] {
        let os = match platform {
            Platform::Linux => "linux",
            Platform::Macos => "macos",
            Platform::Windows => "windows",
        };
        let user = format!(
            "[sites.local.languages.cpp.build]\nargv=['base']\n[sites.local.languages.cpp.build.{os}]\nargv=['stage-os']\n[sites.local.languages.cpp.{os}.build]\nargv=['language-os']\n"
        );
        let id = problem("local:sum", "");
        let config = compose_config(&user, "", &id, platform);
        let build = target(&config, None).build.unwrap();
        assert_eq!(command(&build), "language-os");
        assert!(
            build
                .history
                .values()
                .flatten()
                .any(|event| event.origin.key_path.contains("stage")
                    || event.origin.key_path.contains(&format!("build.{os}")))
        );
        let config = compose_config(
            &user,
            "[sites.local.languages.cpp.build]\nargv=['workspace']",
            &id,
            platform,
        );
        assert_eq!(
            command(target(&config, None).build.as_ref().unwrap()),
            "workspace"
        );
    }
}

#[test]
fn stress_and_interactor_roles_get_the_matched_site_without_solution_profiles() {
    let settings = "[sites.atcoder.languages.cpp.build]\nargv=['judge-compiler']\n";
    for extra in [
        "[stress]\ngenerator={sources=['gen.cpp'], language='cpp'}\nbrute={sources=['brute.cpp'], language='cpp'}\n",
        "[check]\nkind='interactive'\n[check.interactive]\nchecking='interactor'\ninteractor={sources=['interactor.cpp'], language='cpp', profile='testlib'}\n",
    ] {
        let config = compose_config(
            settings,
            "",
            &problem("atcoder:abc086_a", extra),
            Platform::Linux,
        );
        let report = check(&config, &Selection::default());
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        let roles: Vec<&RoleSpec> = if let Some(stress) = &report.universe().stress {
            vec![stress.generator.as_ref(), stress.brute.as_deref().unwrap()]
        } else {
            vec![
                &report
                    .universe()
                    .check
                    .as_ref()
                    .unwrap()
                    .interactive
                    .as_ref()
                    .unwrap()
                    .interactor,
            ]
        };
        for role in roles {
            let plan = TargetPlan::for_role(role);
            let StageCommand::Argv(argv) = &plan.build.as_ref().unwrap().command else {
                panic!("argv")
            };
            assert_eq!(argv[0].unexpanded, "judge-compiler");
            assert!(
                plan.build
                    .as_ref()
                    .unwrap()
                    .configuration_origins()
                    .iter()
                    .any(|origin| origin
                        .key_path
                        .starts_with("sites.atcoder.languages.cpp.build.argv"))
            );
        }
    }
}

#[test]
fn site_phase_two_checks_unselected_sites_and_problem_and_cli_rows_stay_above() {
    let config = compose_config(
        "[sites.atcoder.languages.cpp.build]\nshell={script='missing interpreter'}",
        "",
        &problem("local:sum", ""),
        Platform::Linux,
    );
    assert!(
        check(&config, &Selection::default())
            .diagnostics()
            .iter()
            .any(|d| d
                .origin
                .key_path
                .starts_with("sites.atcoder.languages.cpp.build.shell"))
    );
    let config = compose_config(
        "[sites.local.languages.cpp.run]\ndeadline_s=2",
        "",
        &problem("local:sum", "[config.run]\ndeadline_s=3"),
        Platform::Linux,
    );
    assert_eq!(
        target(&config, None)
            .run
            .node
            .get("deadline_s")
            .unwrap()
            .typed,
        Some(TypedValue::Milliseconds(3000))
    );
    let report = check(
        &config,
        &Selection {
            problem: true,
            operation: Operation::Run,
            deadline_ms: Some(4000),
            ..Selection::default()
        },
    );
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
            .run
            .node
            .get("deadline_s")
            .unwrap()
            .typed,
        Some(TypedValue::Milliseconds(4000))
    );
}

#[test]
fn submit_precedence_covers_every_subset_and_platform_overlay() {
    for platform in [Platform::Linux, Platform::Macos, Platform::Windows] {
        let os = match platform {
            Platform::Linux => "linux",
            Platform::Macos => "macos",
            Platform::Windows => "windows",
        };
        for mask in 0..16 {
            for overlays in [false, true] {
                let mut user = String::new();
                let mut workspace = String::new();
                let mut expected = None;
                for i in 0..4 {
                    if mask & (1 << i) == 0 {
                        continue;
                    }
                    let prefix = if i < 2 {
                        "languages.cpp"
                    } else {
                        "sites.codeforces.languages.cpp"
                    };
                    let mut text = format!("[{prefix}.submit]\nargv=['winner{i}']\n");
                    if overlays {
                        text = format!(
                            "[{prefix}.submit]\nargv=['base{i}']\n[{prefix}.submit.{os}]\nargv=['inner{i}']\n[{prefix}.{os}.submit]\nargv=['winner{i}']\n"
                        );
                    }
                    if i % 2 == 0 {
                        user.push_str(&text);
                    } else {
                        workspace.push_str(&text);
                    }
                    expected = Some(format!("winner{i}"));
                }
                let config = compose_config(
                    &user,
                    &workspace,
                    &problem("codeforces:1950-a", ""),
                    platform,
                );
                let target = target(&config, None);
                assert_eq!(
                    target.submit.as_deref().map(command),
                    expected.as_deref(),
                    "{platform:?} {mask} {overlays}"
                );
                if overlays && expected.is_some() {
                    let argv = target.submit.as_ref().unwrap().node.get("argv").unwrap();
                    assert!(argv.overlay.as_ref().unwrap().ends_with(&format!(".{os}")));
                }
            }
        }
    }
}

#[test]
fn site_submit_merges_fields_and_replaces_commands_and_version_probes() {
    let config = compose_config(
        "[languages.cpp.submit]\nargv=['user']\ntest=false\njudge='generic'\nversion={argv=['user'],expect='user'}\n\
         [sites.local.languages.cpp.submit]\nshell={interpreter=['sh','-c'],script='site'}\njudge='site'\nversion={argv=['site'],expect='site'}\n",
        "[languages.cpp.submit]\nargv=['workspace']\ndeadline_s=3\n\
         [sites.local.languages.cpp.submit]\nargv=['final']\nversion={argv=['final']}\n",
        &problem("local:sum", ""),
        Platform::Linux,
    );
    // A later incomplete version must not inherit the earlier expect field.
    let report = check(
        &config,
        &Selection {
            problem: true,
            ..Selection::default()
        },
    );
    assert!(
        report
            .diagnostics()
            .iter()
            .any(|d| d.message.contains("expect"))
    );
    let submit = report
        .universe()
        .selected
        .as_ref()
        .unwrap()
        .submit
        .as_ref()
        .unwrap();
    assert_eq!(command(submit), "final");
    assert!(submit.node.get("shell").is_none());
    assert!(submit.node.at(&["version", "expect"]).is_none());
    assert_eq!(submit.node.get("judge").unwrap().string(), Some("site"));
    assert_eq!(submit.node.get("test").unwrap().boolean(), Some(false));
    assert_eq!(
        submit.node.get("deadline_s").unwrap().typed,
        Some(TypedValue::Milliseconds(3000))
    );
}

#[test]
fn submit_resets_disable_only_the_matched_site_and_reintroduction_starts_fresh() {
    for platform in [Platform::Linux, Platform::Macos, Platform::Windows] {
        let generic = "[languages.cpp.submit]\nargv=['generic']\njudge='generic'\ntest=false\nversion={argv=['generic'],expect='generic'}\n";
        let reset = "[sites.local.languages.cpp]\nsubmit=false\n";
        let local = problem("local:sum", "");
        let config = compose_config(reset, generic, &local, platform);
        let resolved = target(&config, None);
        assert!(resolved.submit.is_none());
        assert!(
            resolved.submit_history[&Vec::new()]
                .iter()
                .any(|event| event.kind == EventKind::Reset)
        );
        let other = compose_config(reset, generic, &problem("atcoder:abc086_a", ""), platform);
        assert_eq!(
            command(target(&other, None).submit.as_ref().unwrap()),
            "generic"
        );
        let workspace = format!("{generic}[sites.local.languages.cpp.submit]\nargv=['restored']\n");
        let restored = target(&compose_config(reset, &workspace, &local, platform), None);
        let submit = restored.submit.unwrap();
        assert_eq!(command(&submit), "restored");
        assert!(submit.node.get("judge").is_none());
        assert!(submit.node.get("version").is_none());
        assert_eq!(submit.node.get("test").unwrap().boolean(), Some(true));
        let generic_reset =
            compose_config(generic, "[languages.cpp]\nsubmit=false\n", &local, platform);
        assert!(target(&generic_reset, None).submit.is_none());
    }
}

#[test]
fn submit_profile_references_use_generic_and_the_corresponding_sites_profiles() {
    let user = "[languages.cpp.submit]\nargv=['inline']\nprofile='judge'\n\
                [languages.cpp.profiles.judge.build]\nargv=['judge-cc']\n\
                [sites.atcoder.languages.cpp.submit]\nprofile='sitejudge'\n\
                [sites.atcoder.languages.cpp.profiles.sitejudge.build]\nargv=['site-cc']\n";
    let config = compose_config(user, "", &problem("local:sum", ""), Platform::Linux);
    target(&config, None); // Also validates the unselected AtCoder table.
    let config = compose_config(
        user,
        "[sites.atcoder.languages.cpp.submit]\nprofile='sitejudg'\n",
        &problem("local:sum", ""),
        Platform::Linux,
    );
    let report = check(
        &config,
        &Selection {
            problem: true,
            ..Selection::default()
        },
    );
    assert!(config.diagnostics.is_empty());
    assert!(report.diagnostics().iter().any(|d| d.origin.key_path
        == "sites.atcoder.languages.cpp.submit.profile"
        && d.message.contains("did you mean \"sitejudge\"")));
    let config = compose_config(
        user,
        "[sites.local.languages.cpp.submit]\nprofile='sitejudge'\n",
        &problem("local:sum", ""),
        Platform::Linux,
    );
    let report = check(
        &config,
        &Selection {
            problem: true,
            ..Selection::default()
        },
    );
    assert!(report.diagnostics().iter().any(|d| d.origin.key_path
        == "sites.local.languages.cpp.submit.profile"
        && d.message.contains("unknown profile")));
}
