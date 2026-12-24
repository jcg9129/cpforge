//! Planning and freezing only: injected executable probes never start a process.
use super::ready_support::{Fixture, Tools};
use cpforge::config::{CheckConfig, ConfigRequest, Environment, Platform, TargetPlan, load_config};
use cpforge::exec::{Resolution, ResolvedCommand};
use cpforge::jobs::{CaptureCheck, ReadyError, engine, plan, prepare_job};
use cpforge::report::{RoleName, wire};
use cpforge::storage::inputs::{CaptureError, FreezeInputsError, SourceRole};
use cpforge::storage::prune::PrunePolicy;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;

fn config(f: &Fixture, language: &str, check: &str) -> (TargetPlan, Box<CheckConfig>) {
    f.target(language, check);
    let loaded = load_config(&ConfigRequest {
        environment: Environment::default(),
        platform: Platform::host(),
        current_dir: f.0.clone(),
        config_path: Some(f.path("user.toml")),
        workspace_root: Some(f.0.clone()),
        problem_file: Some(f.path("problem/problem.toml")),
        ..ConfigRequest::default()
    });
    (
        loaded.target().unwrap(),
        Box::new(loaded.judging().unwrap().unwrap().clone()),
    )
}

fn fixture() -> Fixture {
    let f = Fixture::new();
    f.write("problem/main.py", "solution");
    f.write("problem/main.cpp", "solution");
    f.write("problem/checker.py", "checker");
    f.write("problem/checker.cpp", "checker");
    f.write("problem/validator.py", "validator");
    f.write("problem/validator.exe", "prebuilt");
    f.write("problem/data/words", "asset");
    f.write("problem/helper.h", "support");
    f.write("problem/tests/a.in", "input");
    f.write("problem/tests/a.ans", "answer");
    f.write("problem/tests.toml", "schema = 1\n[[test]]\nid = 'a'\ninput = 'tests/a.in'\nanswer = 'tests/a.ans'\norigin = 'custom'\nenabled = true\n");
    f
}

#[test]
fn execution_counts_and_order_cover_every_batch_role_mix() {
    let f = fixture();
    for language in ["cpp", "python"] {
        for (check, role_builds, per_test, checker, validator) in [
            ("", 0, 1, false, false),
            (
                "[check]\nkind = 'checker'\nchecker = { program = 'validator.exe', profile = 'simple' }",
                0,
                2,
                true,
                false,
            ),
            (
                "[check]\nvalidator = { program = 'validator.exe', profile = 'testlib' }",
                0,
                2,
                false,
                true,
            ),
            (
                "[check]\nkind = 'checker'\nchecker = { sources = ['checker.cpp'], language = 'cpp', profile = 'testlib', assets = ['data/words'] }",
                1,
                2,
                true,
                false,
            ),
            (
                "[check]\nvalidator = { sources = ['validator.py'], language = 'python', profile = 'simple' }",
                0,
                2,
                false,
                true,
            ),
            (
                "[check]\nkind = 'checker'\nchecker = { sources = ['checker.cpp'], language = 'cpp', profile = 'simple' }\nvalidator = { sources = ['checker.cpp'], language = 'cpp', profile = 'simple', assets = ['data/words'] }",
                2,
                3,
                true,
                true,
            ),
        ] {
            let (target, check) = config(&f, language, check);
            let job = f.path("prospective");
            let plan = plan::plan_test_job(&target, Some(&check), 3, 2, true, &job).unwrap();
            let builds = usize::from(target.build.is_some()) + role_builds;
            assert_eq!(plan.executions.len(), builds + 3 * per_test + 2);
            assert_eq!(plan.shape.validator, validator);
            assert_eq!(plan.shape.judges, u8::from(checker));
            assert!(plan.shape.output_file);
            assert_eq!(
                plan.report_bytes,
                wire::report_reservation(plan.executions.len(), 3, 0, Some(plan.shape)).unwrap()
            );
            let expected: Vec<_> = [
                validator.then_some(plan::ExecutionRole::Judge(RoleName::Validator)),
                Some(plan::ExecutionRole::Solution),
                checker.then_some(plan::ExecutionRole::Judge(RoleName::Checker)),
            ]
            .into_iter()
            .flatten()
            .collect();
            for test in 0..3 {
                let actual: Vec<_> = plan
                    .executions
                    .iter()
                    .filter(|e| e.test == Some(test))
                    .map(|e| e.role)
                    .collect();
                assert_eq!(actual, expected);
            }
            let role_order: Vec<_> = plan
                .executions
                .iter()
                .filter_map(|e| match e.role {
                    plan::ExecutionRole::RoleBuild(role) => Some(role),
                    _ => None,
                })
                .collect();
            assert_eq!(
                role_order,
                [RoleName::Checker, RoleName::Validator][..role_builds]
            );
            assert!(!job.exists());
        }
    }
}

#[test]
fn caps_are_phase_three_exit_seven_in_required_precedence() {
    let f = fixture();
    let (target, check) = config(
        &f,
        "python",
        "[check]\nkind = 'checker'\nchecker = { program = 'validator.exe', profile = 'simple' }",
    );
    let job = f.path("never-allocated");
    let error = plan::plan_test_job(&target, Some(&check), usize::MAX, 0, false, &job).unwrap_err();
    assert_eq!(error, plan::PlanError::ExecutionCap);
    assert_eq!(error.exit_code(), 7);
    assert_eq!(
        error.to_string(),
        "planned runs exceed the 10 000 execution cap"
    );
    assert_eq!(
        plan::plan_test_job(&target, Some(&check), 1001, 0, false, &job).unwrap_err(),
        plan::PlanError::JudgedTestCap
    );
    let at_cap = plan::plan_test_job(&target, Some(&check), 1000, 8000, false, &job).unwrap();
    assert_eq!(at_cap.executions.len(), 10_000);
    assert_eq!(
        plan::plan_test_job(&target, Some(&check), 1000, 8001, false, &job).unwrap_err(),
        plan::PlanError::ExecutionCap
    );
    let (target, compare) = config(&f, "python", "");
    assert!(plan::plan_test_job(&target, Some(&compare), 1001, 0, false, &job).is_ok());
    // Compare-only bounds equal the existing count and comparison-only reservation.
    for check in [None, Some(compare.as_ref())] {
        let bounds = plan::validate_test_plan(&target, check, 1001, 3, false).unwrap();
        assert_eq!(
            bounds.planned,
            1001 + usize::from(target.build.is_some()) + 3
        );
        assert_eq!(
            bounds.report_bytes,
            wire::report_reservation(bounds.planned, 1001, 0, None).unwrap()
        );
        // No aggregates in this plan: 2 * (160 KiB + N * (11 KiB + T)).
        // The 272 MiB report cap now binds before the execution cap.
        for (output_file, count, expected) in
            [(false, 9_593, 285_201_408), (true, 9_470, 285_185_280)]
        {
            let bounds = plan::validate_test_plan(&target, check, count, 0, output_file).unwrap();
            assert_eq!(bounds.planned, count);
            assert_eq!(bounds.report_bytes, expected);
            for refused in [count + 1, 10_000] {
                let error =
                    plan::validate_test_plan(&target, check, refused, 0, output_file).unwrap_err();
                assert_eq!(error, plan::PlanError::ReportCap);
                assert_eq!(error.exit_code(), 7);
            }
        }
    }
    // Both batch profiles can be planned.
    for declaration in [
        "[check]\nkind = 'checker'\nchecker = { program = 'validator.exe', profile = 'testlib' }",
        "[check]\nvalidator = { program = 'validator.exe', profile = 'testlib' }",
        "[check]\nkind = 'checker'\nchecker = { sources = ['checker.py'], language = 'python', profile = 'simple' }\nvalidator = { program = 'validator.exe', profile = 'testlib' }",
    ] {
        let (target, supported) = config(&f, "python", declaration);
        assert!(
            plan::plan_test_job(&target, Some(&supported), 1, 0, false, &job).is_ok(),
            "{declaration}"
        );
    }
    assert!(!job.exists());
    assert!(!f.path(".cpforge/runs").exists());
    assert!(
        fs::read_to_string(f.path(".cpforge/job-seq"))
            .unwrap()
            .contains("next = '0'")
    );
}

#[test]
fn common_planner_caps_declared_checker_with_only_compare_overrides() {
    use std::fmt::Write as _;

    let f = fixture();
    let mut catalog = String::from("schema = 1\n");
    for i in 0..1001 {
        writeln!(catalog, "[[test]]\nid = 't{i}'\ninput = 'tests/t{i}.in'\nanswer = 'tests/t{i}.ans'\norigin = 'custom'\nenabled = true\ncheck = {{ compare = {{ tokens = true }} }}").unwrap();
        f.write(&format!("problem/tests/t{i}.in"), "input");
        f.write(&format!("problem/tests/t{i}.ans"), "answer");
    }
    f.write("problem/tests.toml", &catalog);
    let (target, mut check) = config(
        &f,
        "python",
        "[check]\nkind = 'checker'\nchecker = { program = 'validator.exe', profile = 'simple' }",
    );
    let catalog = f.store().catalog().unwrap();
    check.resolve_catalog(&catalog).unwrap();
    let ids: Vec<_> = catalog.entries.iter().map(|t| t.id.clone()).collect();
    let job = f.path("never-allocated");

    let at_cap = check.selected(&ids[..1000]);
    assert!(!at_cap.main_used());
    let bounds = plan::validate_test_plan(&target, Some(&at_cap), 1000, 0, false).unwrap();
    assert_eq!(bounds.planned, 1000);
    assert_eq!(bounds.shape.judges, 0);
    assert!(bounds.shape.overrides);

    let over_cap = check.selected(&ids);
    assert!(!over_cap.has_roles());
    assert_eq!(
        plan::validate_test_plan(&target, Some(&over_cap), 1001, 0, false).unwrap_err(),
        plan::PlanError::JudgedTestCap
    );
    assert_eq!(
        plan::plan_test_job(&target, Some(&over_cap), 1001, 0, false, &job).unwrap_err(),
        plan::PlanError::JudgedTestCap
    );
    assert_eq!(
        plan::validate_test_plan(&target, Some(&over_cap), 1001, 9000, false).unwrap_err(),
        plan::PlanError::ExecutionCap
    );
    assert!(!job.exists());
    assert!(!f.path(".cpforge/runs").exists());
}

#[test]
fn interactive_plans_include_the_connected_pair_and_follow_up_checker() {
    let f = fixture();
    let (target, check) = config(
        &f,
        "python",
        "[check]\nkind = 'interactive'\nchecker = { program = 'validator.exe', profile = 'simple' }\n[check.interactive]\nchecking = 'checker'\ninteractor = { sources = ['checker.cpp'], language = 'cpp', profile = 'testlib' }",
    );
    let job = f.path("never-allocated");
    let planned = plan::plan_test_job(&target, Some(&check), 1, 0, false, &job).unwrap();
    assert!(planned.shape.interactive);
    assert_eq!(planned.shape.judges, 2);
    assert_eq!(
        planned
            .executions
            .iter()
            .filter(|e| e.test == Some(0))
            .map(|e| e.role)
            .collect::<Vec<_>>(),
        vec![
            plan::ExecutionRole::Solution,
            plan::ExecutionRole::Judge(cpforge::report::RoleName::Interactor),
            plan::ExecutionRole::Judge(cpforge::report::RoleName::Checker)
        ]
    );
    // Four runs per test once a validator is declared, plus the role build.
    let mut with_validator = check.clone();
    with_validator.validator = with_validator.checker.clone();
    // This fixture has one build, so 4 372 hooks reach the same 8 373-run
    // boundary as the contract's four-build fixture with 4 369 hooks.
    let bounds =
        plan::validate_test_plan(&target, Some(&with_validator), 1000, 4372, false).unwrap();
    assert_eq!(bounds.planned, 8373);
    assert_eq!(bounds.report_bytes, 285_210_624);
    assert_eq!(
        plan::validate_test_plan(&target, Some(&with_validator), 1000, 4373, false).unwrap_err(),
        plan::PlanError::ReportCap
    );
    assert_eq!(
        plan::plan_test_job(&target, Some(&with_validator), 1000, 5999, false, &job).unwrap_err(),
        plan::PlanError::ReportCap
    );
    assert_eq!(
        plan::plan_test_job(&target, Some(&with_validator), 2500, 0, false, &job).unwrap_err(),
        plan::PlanError::ExecutionCap
    );
    assert!(!job.exists());
}

#[test]
fn role_capture_hashes_copies_and_freezes_every_declared_file() {
    let f = fixture();
    let (target, check) = config(
        &f,
        "python",
        "[check]\nkind = 'checker'\nchecker = { sources = ['checker.cpp'], support_files = ['helper.h'], language = 'cpp', profile = 'testlib', assets = ['data/words'] }\nvalidator = { program = 'validator.exe', profile = 'simple' }",
    );
    let job = f.job(1 << 30, PrunePolicy::default());
    let dir = job.dir.clone();
    let frozen = job
        .inputs()
        .freeze_judged(
            &f.store(),
            &["a".parse().unwrap()],
            &target,
            &check,
            &f.path("problem"),
        )
        .unwrap();
    let roles = &frozen.judging().unwrap().roles;
    assert_eq!(roles.len(), 2);
    let files = roles[0].files.files();
    assert_eq!(
        files.iter().map(|f| f.role).collect::<Vec<_>>(),
        [SourceRole::Source, SourceRole::Support, SourceRole::Asset]
    );
    for (file, (name, bytes)) in files.iter().zip([
        ("checker.cpp", b"checker".as_slice()),
        ("helper.h", b"support".as_slice()),
        ("data/words", b"asset".as_slice()),
    ]) {
        assert_eq!(file.copy_path, dir.join("inputs/roles/checker").join(name));
        assert_eq!(file.len, bytes.len() as u64);
        assert_eq!(file.sha256, <[u8; 32]>::from(Sha256::digest(bytes)));
        assert_eq!(fs::read(&file.copy_path).unwrap(), bytes);
        fs::remove_file(f.path(&format!("problem/{name}"))).unwrap();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&roles[1].files.files()[0].copy_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }
    fs::remove_file(f.path("problem/validator.exe")).unwrap();
    let ready = prepare_job(job, frozen, &target, f.inputs(&Tools)).unwrap();
    let judging = ready.judging.as_ref().unwrap();
    assert!(judging.judge_fingerprint.is_some());
    assert_eq!(
        judging.report_reservation.bytes(),
        judging.plan.report_bytes
    );
    assert_eq!(ready.budget.usage().reserved, judging.plan.report_bytes);
    assert!(
        judging
            .roles
            .iter()
            .all(|r| r.capture_check == CaptureCheck::Checked)
    );
    assert_eq!(
        judging.roles[0]
            .pending_build
            .as_ref()
            .unwrap()
            .output_root(),
        dir.join("builds/b00000")
    );
    assert!(matches!(
        *judging.roles[0].runs[0].stage,
        Resolution::AwaitingProducer(_)
    ));
    let capture: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("inputs/capture.json")).unwrap()).unwrap();
    assert_eq!(capture["roles"][0]["role"], "checker");
    assert_eq!(capture["roles"][0]["files"].as_array().unwrap().len(), 3);
    assert_eq!(capture["roles"][1]["role"], "validator");
    let engine = engine::Engine::new(
        ready,
        engine::JobRequest::Test {
            comparator: target.compare.value,
        },
    )
    .unwrap();
    assert!(matches!(
        engine.plan()[0].role,
        engine::Role::RoleBuild {
            role: RoleName::Checker
        }
    ));
}

#[test]
fn profile_arguments_and_staging_use_each_runs_private_directory() {
    for profile in ["simple", "testlib"] {
        let f = fixture();
        let (target, check) = config(
            &f,
            "python",
            &format!(
                "[check]\nkind = 'checker'\nchecker = {{ sources = ['checker.py'], language = 'python', profile = '{profile}', assets = ['data/words'], deadline_s = '500ms', stdout_cap = 23, stderr_cap = 24 }}\nvalidator = {{ program = 'validator.exe', profile = '{profile}' }}"
            ),
        );
        let job = f.job(1 << 30, PrunePolicy::default());
        let dir = job.dir.clone();
        let frozen = job
            .inputs()
            .freeze_judged(
                &f.store(),
                &["a".parse().unwrap()],
                &target,
                &check,
                &f.path("problem"),
            )
            .unwrap();
        let mut inputs = f.inputs(&Tools);
        inputs.judge_options.output_file = true;
        let ready = prepare_job(job, frozen, &target, inputs).unwrap();
        let judging = ready.judging.as_ref().unwrap();
        assert!(judging.plan.shape.output_file);
        let checker = &judging.roles[0];
        let validator = &judging.roles[1];
        assert!(checker.pending_build.is_none());
        assert!(checker.build_stage.is_none());
        let run = &checker.runs[0];
        let cwd = dir.join("r00002").join("cwd");
        let Resolution::Resolved(stage) = run.stage.as_ref() else {
            panic!("build-free role")
        };
        let ResolvedCommand::Argv { args, .. } = &stage.command else {
            panic!("argv")
        };
        assert_eq!(stage.cwd, cwd);
        assert_eq!(stage.deadline.milliseconds.value, 500);
        assert_eq!(stage.stdout.bytes.value, 23);
        assert_eq!(stage.stderr.bytes.value, 24);
        let n = if profile == "testlib" { 5 } else { 3 };
        let mut expected = vec![
            cwd.join("input").into_os_string(),
            cwd.join("output").into_os_string(),
            cwd.join("answer").into_os_string(),
        ];
        if profile == "testlib" {
            expected.extend([cwd.join("report").into_os_string(), "-appes".into()]);
        }
        assert_eq!(&args[args.len() - n..], expected);
        assert_eq!(
            run.staged[0].source,
            Some(dir.join("inputs/roles/checker/data/words"))
        );
        assert_eq!(run.staged[0].destination, cwd.join("data/words"));
        assert_eq!(run.staged[2].source, Some(dir.join("r00001/out/output")));
        assert!(run.stdin.is_none());
        let validator = &validator.runs[0];
        let Resolution::Resolved(stage) = validator.stage.as_ref() else {
            panic!()
        };
        let ResolvedCommand::Argv { program, args } = &stage.command else {
            panic!()
        };
        assert_eq!(
            program.path,
            dir.join("inputs/roles/validator/validator.exe")
        );
        assert_eq!(validator.stdin, Some(dir.join("r00000/cwd/input")));
        assert_eq!(args.len(), usize::from(profile == "simple"));
        for e in &judging.plan.executions {
            assert_eq!(e.layout.judge_report, e.layout.dir.join("judge/report"));
            assert_eq!(e.layout.judge_tout, e.layout.dir.join("judge/tout"));
            assert_eq!(e.layout.transcript, e.layout.dir.join("transcript"));
            assert!(!e.layout.cwd.exists());
        }
    }
}

#[test]
fn capture_failures_are_terminal_and_preserve_existing_destinations() {
    for (path, collision) in [
        ("missing", false),
        ("data", false),
        (".cpforge/cache/file", false),
        ("validator.exe", true),
    ] {
        let f = fixture();
        let (target, check) = config(
            &f,
            "python",
            &format!("[check]\nvalidator = {{ program = '{path}', profile = 'simple' }}"),
        );
        let job = f.job(1 << 30, PrunePolicy::default());
        let destination = job.dir.join("inputs/roles/validator").join(path);
        if collision {
            fs::create_dir_all(destination.parent().unwrap()).unwrap();
            fs::write(&destination, b"keep").unwrap();
        }
        let error = job
            .inputs()
            .freeze_judged(&f.store(), &[], &target, &check, &f.path("problem"))
            .unwrap_err();
        assert!(matches!(error, FreezeInputsError::Sources(_)));
        if collision {
            assert!(matches!(
                error,
                FreezeInputsError::Sources(CaptureError::SourceCollision { .. })
            ));
            assert_eq!(fs::read(destination).unwrap(), b"keep");
        }
        assert!(
            job.inputs()
                .freeze_sources(&[], &f.path("problem"))
                .is_err()
        );
    }
}

#[test]
fn role_aliases_and_role_capture_budget_are_checked() {
    let f = fixture();
    fs::hard_link(f.path("problem/checker.py"), f.path("problem/alias.py")).unwrap();
    let (target, check) = config(
        &f,
        "python",
        "[check]\nvalidator = { sources = ['checker.py'], language = 'python', profile = 'simple', assets = ['alias.py'] }",
    );
    let job = f.job(1 << 30, PrunePolicy::default());
    assert!(matches!(
        job.inputs()
            .freeze_judged(&f.store(), &[], &target, &check, &f.path("problem")),
        Err(FreezeInputsError::Sources(CaptureError::SameFile { .. }))
    ));
    assert!(!job.dir.join("inputs/roles/validator/checker.py").exists());
    drop(job);
    let (target, check) = config(
        &f,
        "python",
        "[check]\nvalidator = { program = 'validator.exe', profile = 'simple', assets = ['data/words'] }",
    );
    let job = f.job(4096, PrunePolicy::default());
    fs::write(f.path("problem/data/words"), vec![b'x'; 8192]).unwrap();
    assert!(
        job.inputs()
            .freeze_judged(&f.store(), &[], &target, &check, &f.path("problem"))
            .is_err()
    );
    assert!(job.budget.usage().retained + job.budget.usage().reserved <= job.budget.limit());
}

#[cfg(unix)]
#[test]
fn role_capture_refuses_links_in_files_and_ancestors() {
    use std::os::unix::fs::symlink;
    let f = fixture();
    symlink(f.path("problem/validator.exe"), f.path("problem/linked")).unwrap();
    symlink(f.path("problem/data"), f.path("problem/linked-dir")).unwrap();
    for path in ["linked", "linked-dir/words"] {
        let (target, check) = config(
            &f,
            "python",
            &format!("[check]\nvalidator = {{ program = '{path}', profile = 'simple' }}"),
        );
        let job = f.job(1 << 30, PrunePolicy::default());
        assert!(
            job.inputs()
                .freeze_judged(&f.store(), &[], &target, &check, &f.path("problem"))
                .is_err()
        );
        assert!(!job.dir.join("inputs/roles/validator").exists());
    }
}

#[test]
fn role_paths_cannot_leave_the_problem() {
    let f = fixture();
    // A drive prefix is only non-relative on Windows (config §6.2: "relative").
    let mut paths = vec!["../outside", "/absolute", "data/../validator.exe"];
    if cfg!(windows) {
        paths.push("C:/outside");
    }
    for path in paths {
        f.write("problem/problem.toml", &format!("schema = 1\n[problem]\nid = 'local:p'\n[config]\nlanguage = 'python'\n[check]\nvalidator = {{ program = '{path}', profile = 'simple' }}"));
        let loaded = load_config(&ConfigRequest {
            current_dir: f.0.clone(),
            config_path: Some(f.path("user.toml")),
            workspace_root: Some(f.0.clone()),
            problem_file: Some(f.path("problem/problem.toml")),
            ..ConfigRequest::default()
        });
        assert!(loaded.judging().is_err(), "{path}");
    }
    assert!(!f.path(".cpforge/runs").exists());
}

#[test]
fn absent_answers_are_intentionally_empty_only_under_answer_none() {
    for answer in ["none", "file"] {
        let f = fixture();
        f.write("problem/tests.toml", "schema = 1\n[[test]]\nid = 'a'\ninput = 'tests/a.in'\norigin = 'custom'\nenabled = true\n");
        let (target, check) = config(
            &f,
            "python",
            &format!(
                "[check]\nkind = 'checker'\nanswer = '{answer}'\nchecker = {{ program = 'validator.exe', profile = 'simple' }}"
            ),
        );
        let job = f.job(1 << 30, PrunePolicy::default());
        let frozen = job
            .inputs()
            .freeze_judged(
                &f.store(),
                &["a".parse().unwrap()],
                &target,
                &check,
                &f.path("problem"),
            )
            .unwrap();
        let result = prepare_job(job, frozen, &target, f.inputs(&Tools));
        if answer == "none" {
            let ready = result.unwrap();
            assert!(ready.judging.as_ref().unwrap().roles[0].runs[0].staged.iter().any(|s| s.destination.ends_with(Path::new("cwd/answer")) && s.source.is_none()));
        } else {
            assert!(
                matches!(&result, Err(ReadyError::Judging(m)) if m.ends_with(": a")),
                "{result:?}"
            );
        }
    }
}

#[test]
fn judge_fingerprint_tracks_role_bytes_and_ignores_display() {
    let f = fixture();
    let mut hashes = Vec::new();
    for (display, bytes, named_checker) in [
        ("cpf", "asset", false),
        ("judge-cf", "asset", false),
        ("cpf", "changed", false),
        ("cpf", "asset", true),
        ("judge-cf", "asset", true),
        ("cpf", "changed", true),
    ] {
        f.write("problem/data/words", bytes);
        // A declared, unused named checker enables the extension without
        // adding a role or reading its missing program.
        let named = if named_checker {
            "\n[check.checkers.unused]\nprogram = 'missing'\nprofile = 'simple'\n"
        } else {
            ""
        };
        let (target, check) = config(
            &f,
            "python",
            &format!(
                "[check]\ndisplay = '{display}'\nvalidator = {{ program = 'validator.exe', profile = 'simple', assets = ['data/words'] }}{named}"
            ),
        );
        let ids = if named_checker {
            vec!["a".parse().unwrap()]
        } else {
            Vec::new()
        };
        let job = f.job(1 << 30, PrunePolicy::default());
        let frozen = job
            .inputs()
            .freeze_judged(&f.store(), &ids, &target, &check, &f.path("problem"))
            .unwrap();
        let ready = prepare_job(job, frozen, &target, f.inputs(&Tools)).unwrap();
        let judging = ready.judging.as_ref().unwrap();
        use cpforge::storage::facts::fingerprint::{
            JudgeFingerprintFile, JudgeFingerprintOrigin, JudgeFingerprintRole,
        };
        let role = &judging.roles[0];
        let expected = JudgeFingerprintRole {
            profile: role.captured.spec.profile.value,
            files: role
                .captured
                .files
                .files()
                .iter()
                .map(|file| JudgeFingerprintFile {
                    path: file.problem_path.components().iter().collect(),
                    copied_bytes: fs::read(&file.copy_path).unwrap(),
                })
                .collect(),
            origin: JudgeFingerprintOrigin::Prebuilt {
                program: "validator.exe".into(),
                assets: vec!["data/words".into()],
            },
            deadline_us: None,
            stdout_cap: None,
            stderr_cap: None,
            seed: cpforge::report::SeedMode::None,
        };
        assert_eq!(
            judging.judge_fingerprint,
            expected_fingerprint(
                &check.report_config(),
                &[None, Some(expected), None],
                if named_checker { &["a"] } else { &[] },
                named_checker,
            )
        );
        hashes.push(judging.judge_fingerprint.unwrap());
    }
    assert_eq!(hashes[0], hashes[1]);
    assert_ne!(hashes[0], hashes[2]);
    assert_eq!(hashes[3], hashes[4]);
    assert_ne!(hashes[3], hashes[5]);
    assert_ne!(hashes[0], hashes[3]);
}

#[test]
fn role_stages_preserve_language_artifacts_and_role_entry() {
    let f = fixture();
    let (target, check) = config(
        &f,
        "cpp",
        "[check]\nvalidator = { sources = ['validator.py'], language = 'java', entry = 'judge.Validator', profile = 'simple' }",
    );
    let job = f.job(1 << 30, PrunePolicy::default());
    let dir = job.dir.clone();
    let frozen = job
        .inputs()
        .freeze_judged(&f.store(), &[], &target, &check, &f.path("problem"))
        .unwrap();
    let ready = prepare_job(job, frozen, &target, f.inputs(&Tools)).unwrap();
    let role = &ready.judging.as_ref().unwrap().roles[0];
    assert_eq!(
        role.pending_build.as_ref().unwrap().output_root(),
        dir.join("builds/b00001")
    );
    let Some(cpforge::config::Artifacts::Dir { required }) = &role.target.artifacts else {
        panic!()
    };
    assert_eq!(required[0].value, "judge/Validator.class");
    assert_eq!(role.target.entry.as_ref().unwrap().value, "judge.Validator");
}

#[test]
fn report_headroom_is_reserved_separately_and_budget_failure_starts_nothing() {
    let f = fixture();
    let (target, check) = config(
        &f,
        "python",
        "[check]\nvalidator = { program = 'validator.exe', profile = 'simple' }",
    );
    let job = f.job(8192, PrunePolicy::default());
    let dir = job.dir.clone();
    let budget = job.budget.clone();
    let frozen = job
        .inputs()
        .freeze_judged(&f.store(), &[], &target, &check, &f.path("problem"))
        .unwrap();
    assert!(matches!(
        prepare_job(job, frozen, &target, f.inputs(&Tools)),
        Err(ReadyError::Storage(_))
    ));
    assert_eq!(budget.usage().reserved, 0);
    assert!(!dir.join("r00000").exists());
}

#[test]
fn header_provenance_is_candidate_only_over_every_captured_source() {
    use cpforge::report::{Header, HeaderReason, RoleProvenance};
    for (sources, support, source, reason) in [
        (
            "['checker.cpp', 'second.cpp']",
            "['testlib.h']",
            "#include \"testlib.h\"\n",
            None,
        ),
        ("['checker.cpp']", "[]", "", Some(HeaderReason::None)),
        (
            "['checker.cpp']",
            "['testlib.h', 'other/testlib.h']",
            "",
            Some(HeaderReason::Ambiguous),
        ),
        (
            "['checker.cpp']",
            "['other/testlib.h']",
            "",
            Some(HeaderReason::NotBesideSources),
        ),
        (
            "['checker.cpp', 'other/second.cpp']",
            "['testlib.h']",
            "",
            Some(HeaderReason::NotBesideSources),
        ),
        (
            "['checker.cpp']",
            "['testlib.h']",
            "#include <testlib.h>\n",
            Some(HeaderReason::AngleInclude),
        ),
        (
            "['checker.cpp']",
            "['testlib.h']",
            " \t#  include \t<testlib.h>\n",
            Some(HeaderReason::AngleInclude),
        ),
        // A conditional quoted include and a source with no include still
        // have a candidate; no compiler selection is inferred.
        (
            "['checker.cpp']",
            "['testlib.h']",
            "#if 0\n#include \"testlib.h\"\n#endif\n",
            None,
        ),
        ("['checker.cpp']", "['testlib.h']", "int main() {}\n", None),
    ] {
        let f = fixture();
        f.write("problem/checker.cpp", source);
        f.write("problem/second.cpp", "");
        f.write("problem/other/second.cpp", "");
        f.write("problem/testlib.h", "captured header\n");
        f.write("problem/other/testlib.h", "other header\n");
        let (target, check) = config(
            &f,
            "python",
            &format!(
                "[check]\nkind = 'checker'\nchecker = {{ sources = {sources}, support_files = {support}, language = 'cpp', profile = 'testlib' }}"
            ),
        );
        let job = f.job(1 << 30, PrunePolicy::default());
        let frozen = job
            .inputs()
            .freeze_judged(
                &f.store(),
                &["a".parse().unwrap()],
                &target,
                &check,
                &f.path("problem"),
            )
            .unwrap();
        f.write("problem/checker.cpp", "#include <testlib.h>\n");
        f.write("problem/testlib.h", "changed original\n");
        let ready = prepare_job(job, frozen, &target, f.inputs(&Tools)).unwrap();
        let role = &ready.judging.as_ref().unwrap().roles[0].report;
        let expected_warning = match reason {
            Some(HeaderReason::None) => None,
            Some(_) => Some(cpforge::report::TestlibHeaderDetail::NotIdentified),
            None => Some(cpforge::report::TestlibHeaderDetail::NotPinned),
        };
        assert_eq!(role.header_warning(), expected_warning);
        let provenance = &role.provenance;
        match (provenance, reason) {
            (
                RoleProvenance::Built {
                    header:
                        Header::Candidate {
                            path,
                            sha256,
                            pinned,
                        },
                },
                None,
            ) => {
                assert_eq!(path.head, b"testlib.h");
                assert_eq!(
                    *sha256,
                    <[u8; 32]>::from(Sha256::digest(b"captured header\n"))
                );
                assert!(!pinned);
            }
            (
                RoleProvenance::Built {
                    header: Header::NotIdentified { reason: actual },
                },
                Some(expected),
            ) => assert_eq!(*actual, expected),
            _ => panic!("unexpected provenance: {provenance:?}"),
        }
    }
}

#[test]
fn judge_fingerprint_and_role_content_match_the_frozen_encoder_inputs() {
    use cpforge::report::SeedMode;
    use cpforge::storage::facts::fingerprint::{
        JudgeFingerprintBuilt, JudgeFingerprintFile, JudgeFingerprintOrigin, JudgeFingerprintRole,
    };
    let f = fixture();
    let (target, check) = config(
        &f,
        "python",
        "[check]\nkind = 'checker'\nchecker = { sources = ['checker.cpp'], support_files = ['helper.h'], assets = ['data/words'], language = 'cpp', profile = 'testlib' }\n",
    );
    let job = f.job(1 << 30, PrunePolicy::default());
    let frozen = job
        .inputs()
        .freeze_judged(
            &f.store(),
            &["a".parse().unwrap()],
            &target,
            &check,
            &f.path("problem"),
        )
        .unwrap();
    let files: Vec<_> = frozen.judging().unwrap().roles[0]
        .files
        .files()
        .iter()
        .map(|file| JudgeFingerprintFile {
            path: file.problem_path.components().iter().collect(),
            copied_bytes: fs::read(&file.copy_path).unwrap(),
        })
        .collect();
    f.write("problem/checker.cpp", "new checker");
    f.write("problem/helper.h", "new support");
    f.write("problem/data/words", "new asset");
    let ready = prepare_job(job, frozen, &target, f.inputs(&Tools)).unwrap();
    let judging = ready.judging.as_ref().unwrap();
    let role = &judging.roles[0];
    let expected = expected_fingerprint(
        &check.report_config(),
        &[
            Some(JudgeFingerprintRole {
                profile: cpforge::report::JudgeProfile::Testlib,
                files: files.clone(),
                origin: JudgeFingerprintOrigin::Built(Box::new(JudgeFingerprintBuilt {
                    sources: vec!["checker.cpp".into()],
                    support_files: vec!["helper.h".into()],
                    assets: vec![Path::new("data").join("words")],
                    language: "cpp".into(),
                    entry: None,
                    build: role.target.build.clone(),
                    run: role.target.run.clone(),
                })),
                deadline_us: None,
                stdout_cap: None,
                stderr_cap: None,
                seed: SeedMode::None,
            }),
            None,
            None,
        ],
        &["a"],
        false,
    );
    assert_eq!(judging.judge_fingerprint, expected);
    // Independent file-count/path/content encoder for the role capture digest.
    let mut files = files;
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let mut hash = Sha256::new();
    hash.update((files.len() as u64).to_le_bytes());
    for file in files {
        let name = file
            .path
            .components()
            .map(|c| c.as_os_str().to_str().unwrap())
            .collect::<Vec<_>>()
            .join("/");
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        hash.update((file.copied_bytes.len() as u64).to_le_bytes());
        hash.update(file.copied_bytes);
    }
    assert_eq!(
        role.report.capture.content_sha256,
        <[u8; 32]>::from(hash.finalize())
    );
}

#[test]
fn prebuilt_source_placeholder_is_recorded_as_deferred() {
    let f = fixture();
    let (_, check) = config(
        &f,
        "python",
        "[check]\nvalidator = { program = 'validator.exe', profile = 'simple' }\n",
    );
    let cpforge::config::RoleInput::Prebuilt(role) = &check.validator.as_ref().unwrap().input
    else {
        panic!()
    };
    assert_eq!(role.run.deferred.len(), 1);
    assert_eq!(
        role.run.deferred[0].placeholder,
        cpforge::config::Placeholder::Source
    );
    assert_eq!(role.run.deferred[0].origin, role.program.origin);
}

#[test]
fn answer_policy_can_be_checked_without_admission() {
    let f = fixture();
    let (_, check) = config(
        &f,
        "python",
        "[check]\nkind = 'checker'\nchecker = { program = 'validator.exe', profile = 'simple' }\n",
    );
    let error = plan::validate_answer_presence(
        &check,
        [("a".into(), false), ("b".into(), true), ("c".into(), false)],
    )
    .unwrap_err();
    assert_eq!(
        error,
        "tests without an answer under answer = \"file\": a, c"
    );
    assert!(!f.path(".cpforge/runs").exists());
    assert!(
        fs::read_to_string(f.path(".cpforge/job-seq"))
            .unwrap()
            .contains("next = '0'")
    );
}

// Independent §9.1.3 oracle for these fixtures: UTF-8 paths, argv stages,
// no group definitions or selected overrides, and no used named checker.
fn expected_fingerprint(
    check: &cpforge::report::CheckConfig,
    roles: &[Option<cpforge::storage::facts::fingerprint::JudgeFingerprintRole>; 3],
    ids: &[&str],
    selection_extension: bool,
) -> Option<[u8; 32]> {
    use cpforge::storage::facts::fingerprint::JudgeFingerprintOrigin;

    let mut bytes = Vec::new();
    expected_bytes(&mut bytes, b"cpf-fp-judge-v1");
    let config = format!(
        "{{\"kind\":{},\"answer\":{},\"scoring\":{},\"interactive\":{}}}",
        serde_json::to_string(&check.kind).unwrap(),
        serde_json::to_string(&check.answer).unwrap(),
        serde_json::to_string(&check.scoring).unwrap(),
        serde_json::to_string(&check.interactive).unwrap(),
    );
    expected_bytes(&mut bytes, config.as_bytes());
    for (token, role) in ["checker", "validator", "interactor"]
        .into_iter()
        .zip(roles)
    {
        let Some(role) = role else {
            bytes.push(0);
            continue;
        };
        bytes.push(1);
        expected_bytes(&mut bytes, token.as_bytes());
        expected_bytes(
            &mut bytes,
            match role.profile {
                cpforge::report::JudgeProfile::Simple => b"simple",
                cpforge::report::JudgeProfile::Testlib => b"testlib",
            },
        );
        bytes.push(u8::from(matches!(
            role.origin,
            JudgeFingerprintOrigin::Prebuilt { .. }
        )));
        let mut files: Vec<_> = role
            .files
            .iter()
            .map(|file| (expected_path(&file.path), &file.copied_bytes))
            .collect();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        bytes.extend_from_slice(&(files.len() as u64).to_le_bytes());
        for (path, content) in files {
            expected_bytes(&mut bytes, path.as_bytes());
            expected_bytes(&mut bytes, content);
        }
        match &role.origin {
            JudgeFingerprintOrigin::Built(built) => {
                for list in [&built.sources, &built.support_files, &built.assets] {
                    bytes.extend_from_slice(&(list.len() as u64).to_le_bytes());
                    for path in list {
                        expected_bytes(&mut bytes, expected_path(path).as_bytes());
                    }
                }
                expected_bytes(&mut bytes, built.language.as_bytes());
                bytes.push(u8::from(built.entry.is_some()));
                if let Some(entry) = &built.entry {
                    expected_bytes(&mut bytes, entry.as_bytes());
                }
                bytes.push(u8::from(built.build.is_some()));
                if let Some(stage) = &built.build {
                    expected_stage(&mut bytes, stage);
                }
                expected_stage(&mut bytes, &built.run);
            }
            JudgeFingerprintOrigin::Prebuilt { program, assets } => {
                bytes.extend_from_slice(&1_u64.to_le_bytes()); // One program path.
                expected_bytes(&mut bytes, expected_path(program).as_bytes());
                bytes.extend_from_slice(&(assets.len() as u64).to_le_bytes());
                for path in assets {
                    expected_bytes(&mut bytes, expected_path(path).as_bytes());
                }
            }
        }
        for value in [role.deadline_us, role.stdout_cap, role.stderr_cap] {
            bytes.push(u8::from(value.is_some()));
            if let Some(value) = value {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        }
        expected_bytes(
            &mut bytes,
            match role.seed {
                cpforge::report::SeedMode::None => b"none",
                cpforge::report::SeedMode::Env => b"env",
                cpforge::report::SeedMode::Argv => b"argv",
            },
        );
    }
    if selection_extension {
        expected_bytes(&mut bytes, b"{\"kind\":\"tokens\"}");
        bytes.extend_from_slice(&0_u64.to_le_bytes()); // Used named checkers.
        bytes.extend_from_slice(&(ids.len() as u64).to_le_bytes());
        for id in ids {
            expected_bytes(&mut bytes, id.as_bytes());
            expected_bytes(&mut bytes, b"null");
        }
        bytes.extend_from_slice(&0_u64.to_le_bytes()); // Groups.
        bytes.extend_from_slice(&0_u64.to_le_bytes()); // Resolved assignments.
    }
    assert!(roles.iter().any(Option::is_some));
    Some(Sha256::digest(bytes).into())
}

fn expected_bytes(out: &mut Vec<u8>, value: &[u8]) {
    out.extend_from_slice(&(value.len() as u64).to_le_bytes());
    out.extend_from_slice(value);
}

fn expected_path(path: &Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_str().unwrap())
        .collect::<Vec<_>>()
        .join("/")
}

fn expected_stage(out: &mut Vec<u8>, stage: &cpforge::config::StagePlan) {
    let cpforge::config::StageCommand::Argv(argv) = &stage.command else {
        panic!("fixture must use an argv stage")
    };
    out.push(0);
    out.extend_from_slice(&(argv.len() as u64).to_le_bytes());
    for arg in argv {
        expected_bytes(out, arg.unexpanded.to_str().unwrap().as_bytes());
    }
    assert!(matches!(stage.cwd.value, cpforge::config::Cwd::Run));
    out.extend_from_slice(&[0, 0]);
    assert!(stage.environment.is_empty());
    out.extend_from_slice(&[0; 16]); // env_remove and env counts.
}
