//! Real judges and comparisons through the supervised job engine.
use super::{
    PROBE,
    ready_support::{Fixture, released},
    run_test,
};
use cpforge::config::{Comparator, ConfigRequest, Environment, Operation, Platform, load_config};
use cpforge::jobs::engine::{Engine, JobRequest, MemoryPersistence, NoHooks, SupervisorExecutor};
use cpforge::jobs::{ReadyJob, prepare_job};
use cpforge::report::{self as r, wire};
use cpforge::storage::prune::PrunePolicy;

fn scripts(f: &Fixture) {
    f.write("cpforge.toml", "schema=1\n[run]\ndeadline_s='2s'\n[languages.script]\nextensions=['sh']\nsources=['main.sh']\nbuild=false\n[languages.script.run]\nargv=['sh','{source}']\n[languages.judge]\nextensions=['judge']\nsources=['checker.sh']\nartifacts={file='judge.sh'}\n[languages.judge.build]\nargv=['cp','{source}','{artifact}']\n[languages.judge.run]\nargv=['sh','{artifact}']\n");
    f.write("problem/main.sh", "printf 'ok\\n'\n");
}
fn catalog(f: &Fixture, entries: &[(&str, &str)]) {
    use std::fmt::Write as _;
    let mut text = String::from("schema=1\n");
    for (id, extra) in entries {
        writeln!(text, "[[test]]\nid='{id}'\ninput='tests/{id}.in'\nanswer='tests/{id}.ans'\norigin='custom'\nenabled=true\n{extra}").unwrap();
        f.write(&format!("problem/tests/{id}.in"), "input\n");
        f.write(&format!("problem/tests/{id}.ans"), "ok\n");
    }
    f.write("problem/tests.toml", &text);
}
fn ready(f: &Fixture, declarations: &str, ids: &[&str]) -> Box<ReadyJob<'static>> {
    let target = f.target("script", declarations);
    let loaded = load_config(&ConfigRequest {
        environment: Environment::default(),
        platform: Platform::host(),
        operation: Operation::Test,
        current_dir: f.0.clone(),
        config_path: Some(f.path("user.toml")),
        workspace_root: Some(f.0.clone()),
        problem_file: Some(f.path("problem/problem.toml")),
        ..ConfigRequest::default()
    });
    let job = f.job(256 << 20, PrunePolicy::default());
    let ids: Vec<_> = ids.iter().map(|id| id.parse().unwrap()).collect();
    let frozen = job
        .inputs()
        .freeze_judged(
            &f.store(),
            &ids,
            &target,
            loaded.judging().unwrap().unwrap(),
            &f.path("problem"),
        )
        .unwrap();
    Box::new(prepare_job(job, frozen, &target, f.inputs(&PROBE)).unwrap())
}
async fn run(ready: ReadyJob<'static>) -> std::sync::Arc<cpforge::jobs::engine::FinalizedReport> {
    Engine::new(
        ready,
        JobRequest::Test {
            comparator: Comparator::Tokens,
        },
    )
    .unwrap()
    .run(
        &mut SupervisorExecutor::start().unwrap(),
        &mut MemoryPersistence::default(),
        &mut NoHooks,
    )
    .await
}

#[test]
fn main_and_named_checkers_build_separately_and_route_each_test() {
    run_test(move || async move {
        let f = Fixture::new();
        scripts(&f);
        catalog(
            &f,
            &[
                ("a", ""),
                ("b", "check={checker='named'}"),
                ("c", "check={compare={tokens=true}}"),
            ],
        );
        f.write("problem/main-check.sh", "exit 0\n");
        f.write("problem/named.sh", "exit 0\n");
        let ready = ready(
            &f,
            "[check]\nkind='checker'\nchecker={sources=['main-check.sh'],language='judge',profile='simple'}\n[check.checkers.named]\nsources=['named.sh']\nlanguage='judge'\nprofile='simple'\n",
            &["a", "b", "c"],
        );
        let report = run(*ready).await;
        assert_eq!(report.data().result.verdict, r::JobVerdict::Passed);
        let roles = &report.data().details.roles;
        assert_eq!(
            roles.iter().map(|r| r.name.as_deref()).collect::<Vec<_>>(),
            [None, Some("named")]
        );
        assert!(roles.iter().all(|r| matches!(
            r.build.as_ref().map(|b| &b.result),
            Some(r::RoleBuildResult::Succeeded)
        )));
        assert_eq!(report.data().tests[0].judges[0].name, None);
        assert_eq!(
            report.data().tests[1].judges[0].name.as_deref(),
            Some("named")
        );
        assert!(report.data().tests[2].judges.is_empty());
        wire::encode_report(&report).unwrap();
    });
}

#[test]
fn named_checkers_build_once_and_unused_main_is_never_captured() {
    run_test(move || async move {
        let f = Fixture::new();
        scripts(&f);
        catalog(
            &f,
            &[
                ("a", "check={checker='simple'}"),
                ("b", "check={checker='fraction'}"),
                ("c", "check={checker='simple'}"),
                ("d", "check={compare={exact=true}}"),
            ],
        );
        f.write("problem/simple.sh", "exit 0\n");
        f.write(
            "problem/fraction.sh",
            "printf '<result outcome=\"points\" points=\"1\"/>' > \"$4\"\nexit 7\n",
        );
        let declarations = "[check]\nkind='checker'\nchecker={sources=['missing-main.sh'],language='judge',profile='simple'}\nscoring={points=true,scale=3,aggregation='groups'}\n[[check.groups]]\nname='g'\npoints=12\npolicy='mean'\ntests=['*']\n[check.checkers.simple]\nsources=['simple.sh']\nlanguage='judge'\nprofile='simple'\n[check.checkers.fraction]\nsources=['fraction.sh']\nlanguage='judge'\nprofile='testlib'\n[check.checkers.unused]\nprogram='missing-unused'\nprofile='simple'\n";
        let ready = ready(&f, declarations, &["a", "b", "c", "d"]);
        let dir = ready.dir.clone();
        assert_eq!(ready.judging.as_ref().unwrap().roles.len(), 2);
        assert!(!dir.join("inputs").join("roles").join("checker").exists());
        assert!(
            dir.join("inputs")
                .join("roles")
                .join("checkers")
                .join("fraction")
                .join("fraction.sh")
                .exists()
        );
        f.write("problem/fraction.sh", "exit 3\n");
        let report = run(*ready).await;
        assert_eq!(report.data().result.verdict, r::JobVerdict::Scored);
        assert_eq!(report.data().details.pre_delivery_exit.code, 1);
        assert_eq!(
            report
                .data()
                .details
                .roles
                .iter()
                .map(|r| r.name.as_deref())
                .collect::<Vec<_>>(),
            [Some("fraction"), Some("simple")]
        );
        assert!(report.data().details.roles.iter().all(|r| matches!(
            r.build.as_ref().map(|b| &b.result),
            Some(r::RoleBuildResult::Succeeded)
        )));
        assert_eq!(report.data().tests[1].score, r::Score::parse("1"));
        assert_eq!(report.data().tests[3].score, r::Score::parse("3"));
        let value: serde_json::Value =
            serde_json::from_slice(&wire::encode_report(&report).unwrap()).unwrap();
        assert_eq!(value["result"]["score"]["value"], "10");
        assert_eq!(value["tests"][1]["judges"][0]["name"], "fraction");
        assert_eq!(
            value["tests"][3]["check_override"],
            serde_json::json!({"kind":"compare","compare":{"kind":"exact"}})
        );
        drop(report);
        released(&dir);
    });
}

#[test]
fn compare_groups_keep_verdict_exit_and_scored_selection_needs_every_group() {
    run_test(move || async move {
        for points in [false, true] {
            let f = Fixture::new();
            scripts(&f);
            catalog(
                &f,
                &[
                    ("a", "check={compare={tokens=true}}"),
                    ("b", "check={compare={tokens=true}}"),
                ],
            );
            let check = if points {
                "kind='checker'\nchecker={program='unused-main',profile='simple'}\nscoring={points=true,scale=3,aggregation='groups'}\n"
            } else {
                "scoring={groups=true}\n"
            };
            let declaration = format!(
                "[check]\n{check}[[check.groups]]\nname='a'\npoints=10\ntests=['a']\n[[check.groups]]\nname='b'\npoints=20\ntests=['b']\nrequires=['a']\n"
            );
            let report = run(*ready(&f, &declaration, &["b"])).await;
            assert_eq!(
                report.data().result.verdict,
                if points {
                    r::JobVerdict::Scored
                } else {
                    r::JobVerdict::Passed
                }
            );
            assert_eq!(
                report.data().details.pre_delivery_exit.code,
                i64::from(points)
            );
            assert!(matches!(
                report.data().details.score,
                Some(r::AggregateScore::Incomplete { missing: 0, .. })
            ));
            assert_eq!(
                report
                    .data()
                    .details
                    .score
                    .as_ref()
                    .unwrap()
                    .groups()
                    .unwrap()[1]
                    .state,
                r::GroupState::Incomplete
            );
            wire::encode_report(&report).unwrap();
            let report = run(*ready(&f, &declaration, &["a", "b"])).await;
            assert_eq!(report.data().details.pre_delivery_exit.code, 0);
            assert!(matches!(
                report.data().details.score,
                Some(r::AggregateScore::Points { full: true, .. })
            ));
            assert_eq!(report.data().tests[0].score.is_some(), points);
        }
        let f = Fixture::new();
        scripts(&f);
        catalog(&f, &[("a", ""), ("b", "")]);
        f.write("problem/tests/b.ans", "wrong\n");
        for (policy, value) in [("min", "0"), ("mean", "20")] {
            let report = run(*ready(&f, &format!("[check]\nscoring={{groups=true}}\n[[check.groups]]\nname='g'\npoints=40\npolicy='{policy}'\ntests=['*']\n"), &["a", "b"])).await;
            assert_eq!(report.data().result.verdict, r::JobVerdict::WrongAnswer);
            assert_eq!(report.data().details.pre_delivery_exit.code, 1);
            assert_eq!(
                report
                    .data()
                    .details
                    .score
                    .as_ref()
                    .unwrap()
                    .groups()
                    .unwrap()[0]
                    .value,
                r::Score::parse(value)
            );
        }
    });
}

#[test]
fn comparison_override_absent_empty_and_missing_answers_obey_the_effective_judge() {
    run_test(move || async move {
        let f = Fixture::new();
        scripts(&f);
        catalog(
            &f,
            &[
                ("a", "check={compare={tokens=true}}"),
                ("b", "check={checker='simple'}"),
            ],
        );
        f.write("problem/tests.toml", "schema=1\n[[test]]\nid='a'\ninput='tests/a.in'\norigin='custom'\nenabled=true\ncheck={compare={tokens=true}}\n[[test]]\nid='b'\ninput='tests/b.in'\norigin='custom'\nenabled=true\ncheck={checker='simple'}\n");
        f.write("problem/simple.sh", "test ! -s \"$3\" || exit 2\nexit 0\n");
        let declaration = "[check]\nkind='checker'\nanswer='none'\nchecker={program='unused',profile='simple'}\nscoring={points=true,scale=3}\n[check.checkers.simple]\nsources=['simple.sh']\nlanguage='judge'\nprofile='simple'\n";
        let report = run(*ready(&f, declaration, &["a", "b"])).await;
        assert_eq!(
            report.data().tests[0].verdict,
            Some(r::TestVerdict::Unchecked)
        );
        assert_eq!(report.data().tests[0].score, None);
        assert_eq!(report.data().tests[1].score, r::Score::parse("3"));
        catalog(&f, &[("a", "check={compare={tokens=true}}")]);
        f.write("problem/tests/a.ans", "");
        let report = run(*ready(&f, declaration, &["a"])).await;
        assert_eq!(report.data().tests[0].score, r::Score::parse("0"));
        std::fs::remove_file(f.path("problem/tests/a.ans")).unwrap();
        let target = f.target("script", declaration);
        let config = load_config(&ConfigRequest {
            current_dir: f.0.clone(),
            config_path: Some(f.path("user.toml")),
            workspace_root: Some(f.0.clone()),
            problem_file: Some(f.path("problem/problem.toml")),
            ..ConfigRequest::default()
        });
        let job = f.job(256 << 20, PrunePolicy::default());
        assert!(
            job.inputs()
                .freeze_judged(
                    &f.store(),
                    &["a".parse().unwrap()],
                    &target,
                    config.judging().unwrap().unwrap(),
                    &f.path("problem")
                )
                .is_err()
        );
    });
}
