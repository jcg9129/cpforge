//! Synthetic selection pages replay through the real dispatcher and transactions.
use super::*;
use crate::fetch::{SelectionError, SelectionOptions, SelectionOutcome};
use crate::sites::SectionRef;
use std::fmt::Write as _;

const CONTEST: &str = "contests/atcoder-abc400/contest.toml";

fn enumeration(site: &str, count: usize) -> (Resolved, Exchange, Vec<(String, String)>) {
    let mut body = String::new();
    let mut members = Vec::new();
    let (reference, url) = if site == "atcoder" {
        body.push_str("<a class='contest-title'>Synthetic Contest</a><div class='table-responsive'><table><thead><tr><th>Task</th></tr></thead><tbody>");
        for i in 1..=count {
            let label = format!("T{i}");
            let url = format!("https://atcoder.jp/contests/abc400/tasks/abc400_t{i}");
            write!(body, "<tr><td><a href='{url}'>{label}</a></td></tr>").unwrap();
            members.push((label, url));
        }
        body.push_str("</tbody></table></div>");
        let reference = sites::resolve("https://atcoder.jp/contests/abc400").unwrap();
        (reference, "https://atcoder.jp/contests/abc400/tasks")
    } else if site == "cses-contest" {
        body.push_str("<div class='title-block'><h1>Synthetic Contest</h1></div><div class='content'><h2>Tasks</h2><ul class='task-list contest '>");
        for i in 1..=count {
            let label = format!("T{i}");
            let href = format!("/510/task/{label}");
            write!(body, "<li class='task'><b>{label}</b><a href='{href}'> Title</a><span class='task-score icon'></span></li>").unwrap();
            members.push((label, format!("https://cses.fi{href}")));
        }
        body.push_str("</ul></div>");
        (
            sites::resolve("https://cses.fi/510").unwrap(),
            "https://cses.fi/510/list/",
        )
    } else if site == "ucup" {
        body.push_str("<title>Synthetic Contest - Dashboard - Contest</title><table><thead><tr><th>#</th><th>Problem</th></tr></thead><tbody>");
        for i in 1..=count {
            let label = format!("T{i}");
            let href = format!("/contest/4937/problem/{i}");
            write!(
                body,
                "<tr><td>{label}</td><td><a href='{href}'>Title</a></td></tr>"
            )
            .unwrap();
            members.push((label, format!("https://contest.ucup.ac{href}")));
        }
        body.push_str("</tbody></table>");
        let url = "https://contest.ucup.ac/contest/4937";
        (sites::resolve(url).unwrap(), url)
    } else if site == "yukicoder" {
        body.push_str("<title>Synthetic Contest - yukicoder</title><table class='contest-problems-table'><tbody>");
        for i in 1..=count {
            let label = format!("T{i}");
            let url = format!("https://yukicoder.me/problems/no/{i}");
            write!(body, "<tr><td class='col-index'>{label}</td><td class='col-no'>{i}</td><td class='col-title'><a href='/problems/no/{i}'>Title</a></td></tr>").unwrap();
            members.push((label, url));
        }
        body.push_str("</tbody></table>");
        let url = "https://yukicoder.me/contests/456";
        (sites::resolve(url).unwrap(), url)
    } else if matches!(site, "codeforces" | "codeforces-gym") {
        let (path, url) = if site == "codeforces-gym" {
            ("/gym/100001", "https://codeforces.com/gym/100001")
        } else {
            ("/contest/1950", "https://codeforces.com/contest/1950")
        };
        write!(body, "<table class='rtable'><tr><th><a href='{path}'>Synthetic Contest</a></th></tr></table><table class='problems'>").unwrap();
        for i in 1..=count {
            let label = format!("T{i}");
            let href = format!("{path}/problem/{label}");
            write!(
                body,
                "<tr><td class='id'><a href='{href}'>{label}</a></td></tr>"
            )
            .unwrap();
            members.push((label, format!("https://codeforces.com{href}")));
        }
        body.push_str("</table>");
        (sites::resolve(url).unwrap(), url)
    } else {
        body.push_str("<div class='content'><h2> Synthetic Section </h2><ul class='task-list'>");
        for i in 1..=count {
            let url = format!("https://cses.fi/problemset/task/{i}");
            write!(body, "<li><a href='{url}'>Task {i}</a></li>").unwrap();
            members.push((i.to_string(), url));
        }
        body.push_str("</ul></div>");
        let Resolved::Problem(task) = sites::resolve("https://cses.fi/problemset/task/1").unwrap()
        else {
            unreachable!();
        };
        (
            Resolved::Section(SectionRef { task: Some(task) }),
            "https://cses.fi/problemset/",
        )
    };
    (reference, exchange(url, body.into_bytes(), 200), members)
}

fn exchange(url: &str, body: Vec<u8>, status: u16) -> Exchange {
    let mut headers = HeaderMap::new();
    headers.insert(
        "content-type",
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    Exchange {
        method: reqwest::Method::GET,
        request_body: Vec::new(),
        request_language: None,
        url: url.into(),
        conditional: false,
        status,
        headers,
        body,
    }
}
fn member(url: &str, status: u16) -> Exchange {
    let site = if url.contains("atcoder.jp") {
        "atcoder"
    } else if url.contains("contest.ucup.ac") {
        "ucup"
    } else if url.contains("yukicoder.me") {
        "yukicoder"
    } else if url.contains("codeforces.com") {
        "codeforces"
    } else {
        "cses"
    };
    let name = if site == "ucup" {
        "no-attachment"
    } else if site == "atcoder" {
        "modern-english"
    } else {
        "ordinary"
    };
    let mut body = fixture(site, name).1.body;
    if site == "yukicoder" {
        let Resolved::Problem(reference) = sites::resolve(url).unwrap() else {
            unreachable!()
        };
        body = String::from_utf8(body)
            .unwrap()
            .replace("No.123", &format!("No.{}", reference.identity.native()))
            .into_bytes();
    }
    exchange(url, body, status)
}
async fn fetch(
    root: &Directory,
    reference: &Resolved,
    exchanges: Vec<Exchange>,
    only: &[&str],
) -> Result<SelectionOutcome, SelectionError> {
    let replay = Replay::new(exchanges);
    let mut http = client(root, Transport::replay(replay.clone()).unwrap());
    let lock = WorkspaceLock::new(&root.0).unwrap();
    let out = fetch::selection(
        &lock,
        &mut http,
        reference,
        Language::English,
        TIME,
        &CancelToken::new(),
        &mut SelectionOptions {
            only: only.iter().map(|s| (*s).into()).collect(),
            problem: fetch::Options::default(),
            ..Default::default()
        },
    )
    .await;
    replay.assert_finished(http.dispatcher.wire_requests());
    clean(root);
    out
}
fn ids(root: &Directory, contest: &str) -> Vec<String> {
    let doc = document(root, contest);
    crate::add::contest_members(&doc).unwrap();
    doc.get("problem")
        .and_then(Item::as_array_of_tables)
        .into_iter()
        .flatten()
        .map(|r| r["id"].as_str().unwrap().to_owned())
        .collect()
}
fn assert_members_committed(root: &Directory, contest: &str) {
    for id in ids(root, contest) {
        let id = crate::names::ProblemIdentity::parse(&id).unwrap();
        let name = id.name();
        let doc = document(root, &format!("problems/{name}/problem.toml"));
        crate::workspace_files::check_problem(&doc).unwrap();
        assert_eq!(doc["problem"]["id"].as_str(), Some(id.to_string().as_str()));
    }
}

#[test]
fn replay_contest_and_section_fetch_members_in_enumeration_order() {
    run_test(move || async move {
        for layout in ["flat", "site"] {
            for site in [
                "atcoder",
                "cses",
                "cses-contest",
                "codeforces",
                "codeforces-gym",
                "yukicoder",
                "ucup",
            ] {
                let root = Directory::new();
                write(
                    &root,
                    ".cpforge/layout.toml",
                    format!("schema=1\nlayout='{layout}'\n"),
                );
                let (reference, enumeration, members) = enumeration(site, 4);
                let mut exchanges = vec![enumeration];
                exchanges.extend(members.iter().map(|(_, url)| member(url, 200)));
                let out = fetch(&root, &reference, exchanges, &[]).await.unwrap();
                assert_eq!(out.exit_code(), 0, "{out:?}");
                assert_eq!(out.members, 4);
                assert_eq!(out.problems.len(), 4);
                let expected: Vec<_> = members
                    .iter()
                    .map(|(_, url)| {
                        let Resolved::Problem(p) = sites::resolve(url).unwrap() else {
                            unreachable!()
                        };
                        p.identity.to_string()
                    })
                    .collect();
                assert_eq!(
                    out.problems
                        .iter()
                        .map(|p| p.identity.clone())
                        .collect::<Vec<_>>(),
                    expected
                );
                assert!(
                    out.problems
                        .iter()
                        .all(|p| p.storage.outcome == "committed")
                );
                if site == "atcoder" {
                    assert_eq!(ids(&root, CONTEST), expected);
                    assert_members_committed(&root, CONTEST);
                    let doc = document(&root, CONTEST);
                    assert_eq!(doc["contest"]["id"].as_str(), Some("atcoder:abc400"));
                    assert_eq!(doc["contest"]["title"].as_str(), Some("Synthetic Contest"));
                } else if site == "cses-contest" {
                    let contest = "contests/cses-510/contest.toml";
                    assert_eq!(ids(&root, contest), expected);
                    assert_members_committed(&root, contest);
                    let doc = document(&root, contest);
                    assert_eq!(doc["contest"]["id"].as_str(), Some("cses:510"));
                    assert_eq!(doc["contest"]["title"].as_str(), Some("Synthetic Contest"));
                } else if matches!(site, "codeforces" | "codeforces-gym") {
                    let native = if site == "codeforces-gym" {
                        "gym100001"
                    } else {
                        "1950"
                    };
                    let contest = format!("contests/codeforces-{native}/contest.toml");
                    assert_eq!(ids(&root, &contest), expected);
                    assert_members_committed(&root, &contest);
                    let doc = document(&root, &contest);
                    assert_eq!(
                        doc["contest"]["id"].as_str(),
                        Some(format!("codeforces:{native}").as_str())
                    );
                    assert_eq!(doc["contest"]["title"].as_str(), Some("Synthetic Contest"));
                } else if site == "ucup" {
                    let contest = "contests/ucup-4937/contest.toml";
                    assert_eq!(ids(&root, contest), expected);
                    assert_members_committed(&root, contest);
                    let doc = document(&root, contest);
                    assert_eq!(doc["contest"]["id"].as_str(), Some("ucup:4937"));
                    assert_eq!(doc["contest"]["title"].as_str(), Some("Synthetic Contest"));
                } else if site == "yukicoder" {
                    let contest = "contests/yukicoder-456/contest.toml";
                    assert_eq!(ids(&root, contest), expected);
                    assert_members_committed(&root, contest);
                    let doc = document(&root, contest);
                    assert_eq!(doc["contest"]["id"].as_str(), Some("yukicoder:456"));
                    assert_eq!(doc["contest"]["title"].as_str(), Some("Synthetic Contest"));
                } else {
                    assert_eq!(out.kind, "problem_set");
                    assert_eq!(out.section.as_deref(), Some("Synthetic Section"));
                    assert!(out.identity.is_none());
                    assert!(!path(&root, "contests").exists());
                }
                let (input, answer): (&[u8], &[u8]) =
                    if matches!(site, "codeforces" | "codeforces-gym") {
                        (b"8\n", b"9\n")
                    } else {
                        (b"1 2\n", b"3\n")
                    };
                if site == "ucup" {
                    assert!(
                        out.problems.iter().all(|p| p
                            .storage
                            .warnings
                            .iter()
                            .any(|w| w == "no_samples"))
                    );
                    continue;
                }
                for p in &out.problems {
                    let remote = crate::names::RemoteIdentity::parse(&p.identity).unwrap();
                    let base = format!("problems/{}", remote.directory());
                    assert_eq!(
                        fs::read(path(&root, &format!("{base}/tests/sample-1.in"))).unwrap(),
                        input
                    );
                    assert_eq!(
                        fs::read(path(&root, &format!("{base}/tests/sample-1.ans"))).unwrap(),
                        answer
                    );
                }
            }
        }
    });
}

#[test]
fn recognized_empty_contests_share_the_membership_rule() {
    run_test(move || async move {
        for (site, contest) in [
            ("atcoder", CONTEST),
            ("cses-contest", "contests/cses-510/contest.toml"),
            ("codeforces", "contests/codeforces-1950/contest.toml"),
            ("yukicoder", "contests/yukicoder-456/contest.toml"),
            ("ucup", "contests/ucup-4937/contest.toml"),
            (
                "codeforces-gym",
                "contests/codeforces-gym100001/contest.toml",
            ),
        ] {
            let root = Directory::new();
            let (reference, page, _) = enumeration(site, 0);
            let out = fetch(&root, &reference, vec![page], &[]).await.unwrap();
            assert_eq!(out.exit_code(), 0, "{out:?}");
            assert_eq!(out.kind, "contest");
            assert_eq!(out.members, 0);
            assert!(out.problems.is_empty());
            assert!(ids(&root, contest).is_empty());
            assert!(!path(&root, "problems").exists());
        }
    });
}

#[test]
fn replay_section_fixture_uses_list_order_and_fetches_anchor_once() {
    run_test(move || async move {
        let root = Directory::new();
        let (_, page) = fixture("cses", "section");
        let Resolved::Problem(task) = sites::resolve("https://cses.fi/problemset/task/1").unwrap()
        else {
            unreachable!()
        };
        let reference = Resolved::Section(SectionRef { task: Some(task) });
        let mut exchanges = vec![page];
        for id in [3, 1, 2] {
            exchanges.push(member(
                &format!("https://cses.fi/problemset/task/{id}"),
                200,
            ));
        }
        let out = fetch(&root, &reference, exchanges, &[]).await.unwrap();
        assert_eq!(out.exit_code(), 0);
        assert_eq!(
            out.problems
                .iter()
                .map(|p| p.identity.as_str())
                .collect::<Vec<_>>(),
            ["cses:3", "cses:1", "cses:2"]
        );
        assert!(!path(&root, "contests").exists());
    });
}

#[test]
fn bulk_refusals_send_exactly_one_enumeration_and_no_member_requests_or_records() {
    run_test(move || async move {
        for site in [
            "atcoder",
            "cses",
            "cses-contest",
            "codeforces",
            "codeforces-gym",
            "yukicoder",
            "ucup",
        ] {
            for unknown in [false, true] {
                let root = Directory::new();
                let (reference, page, _) = enumeration(site, 51);
                let only = if unknown { vec!["missing"] } else { Vec::new() };
                let error = fetch(&root, &reference, vec![page], &only)
                    .await
                    .unwrap_err();
                assert_eq!(error.exit_code(), 2);
                assert!(matches!(
                    (unknown, error),
                    (
                        false,
                        SelectionError::Selection(sites::SelectionFailure::TooLarge(51))
                    ) | (
                        true,
                        SelectionError::Selection(sites::SelectionFailure::UnknownLabel(_))
                    )
                ));
                for relative in [
                    "problems",
                    "contests",
                    ".cpforge/downloads",
                    ".cpforge/fetch",
                    ".cpforge/staging",
                ] {
                    assert!(!path(&root, relative).exists(), "{relative}");
                }
            }
        }
    });
}

#[test]
fn labels_filter_before_cap_deduplicate_and_keep_enumeration_order() {
    run_test(move || async move {
        for site in [
            "atcoder",
            "cses",
            "cses-contest",
            "codeforces",
            "codeforces-gym",
            "yukicoder",
            "ucup",
        ] {
            let root = Directory::new();
            let (reference, page, members) = enumeration(site, 51);
            let mut exchanges = vec![page];
            exchanges.push(member(&members[0].1, 200));
            exchanges.push(member(&members[50].1, 200));
            let only = [
                members[50].0.as_str(),
                members[0].0.as_str(),
                members[50].0.as_str(),
            ];
            let out = fetch(&root, &reference, exchanges, &only).await.unwrap();
            assert_eq!(out.exit_code(), 0, "{out:?}");
            assert_eq!(out.members, 2);
            assert_eq!(out.problems.len(), 2);
            if site == "atcoder" {
                assert_eq!(
                    ids(&root, CONTEST),
                    ["atcoder:abc400_t1", "atcoder:abc400_t51"]
                );
            } else if site == "cses-contest" {
                assert_eq!(
                    ids(&root, "contests/cses-510/contest.toml"),
                    ["cses:510-t1", "cses:510-t51"]
                );
            } else if matches!(site, "codeforces" | "codeforces-gym") {
                let native = if site == "codeforces-gym" {
                    "gym100001"
                } else {
                    "1950"
                };
                assert_eq!(
                    ids(&root, &format!("contests/codeforces-{native}/contest.toml")),
                    [
                        format!("codeforces:{native}-t1"),
                        format!("codeforces:{native}-t51")
                    ]
                );
            } else if site == "ucup" {
                assert_eq!(
                    ids(&root, "contests/ucup-4937/contest.toml"),
                    ["ucup:1", "ucup:51"]
                );
            } else if site == "yukicoder" {
                assert_eq!(
                    ids(&root, "contests/yukicoder-456/contest.toml"),
                    ["yukicoder:1", "yukicoder:51"]
                );
            } else {
                assert!(!path(&root, "contests").exists());
            }
        }
    });
}

#[test]
fn exactly_fifty_members_are_accepted() {
    for site in [
        "atcoder",
        "cses",
        "cses-contest",
        "codeforces",
        "codeforces-gym",
        "yukicoder",
        "ucup",
    ] {
        run_test(move || async move {
            let root = Directory::new();
            let (reference, page, members) = enumeration(site, 50);
            let mut exchanges = vec![page];
            exchanges.extend(members.iter().map(|(_, url)| member(url, 200)));
            let out = fetch(&root, &reference, exchanges, &[]).await.unwrap();
            assert_eq!(out.exit_code(), 0, "{out:?}");
            assert_eq!(out.problems.len(), 50);
        });
    }
}

#[test]
fn partial_contest_includes_only_committed_members_and_rerun_completes() {
    run_test(move || async move {
        for preexisting in [false, true] {
            let root = Directory::new();
            if preexisting {
                let (reference, page, members) = enumeration("atcoder", 3);
                fetch(
                    &root,
                    &reference,
                    vec![page, member(&members[1].1, 200)],
                    &["T2"],
                )
                .await
                .unwrap();
                // Its old fetch committed the problem, but this selection must
                // add membership even when the new member attempt fails.
                fs::remove_file(path(&root, CONTEST)).unwrap();
            }
            let (reference, page, members) = enumeration("atcoder", 3);
            let mut exchanges = vec![page];
            for (i, (_, url)) in members.iter().enumerate() {
                exchanges.push(member(url, if i == 1 { 404 } else { 200 }));
            }
            let out = fetch(&root, &reference, exchanges, &[]).await.unwrap();
            assert_eq!(out.exit_code(), 9, "{out:?}");
            assert_eq!(out.problems[1].failure.as_ref().unwrap().class, "not_found");
            assert_members_committed(&root, CONTEST);
            let expected = if preexisting {
                vec![
                    "atcoder:abc400_t1",
                    "atcoder:abc400_t2",
                    "atcoder:abc400_t3",
                ]
            } else {
                vec!["atcoder:abc400_t1", "atcoder:abc400_t3"]
            };
            assert_eq!(ids(&root, CONTEST), expected);
            let (reference, page, members) = enumeration("atcoder", 3);
            let mut exchanges = vec![page];
            exchanges.extend(members.iter().map(|(_, url)| member(url, 200)));
            let completed = fetch(&root, &reference, exchanges, &[]).await.unwrap();
            assert_eq!(completed.exit_code(), 0, "{completed:?}");
            assert_eq!(
                ids(&root, CONTEST),
                [
                    "atcoder:abc400_t1",
                    "atcoder:abc400_t2",
                    "atcoder:abc400_t3"
                ]
            );
            assert_members_committed(&root, CONTEST);
        }
    });
}

#[test]
fn partial_section_and_all_failed_selection_have_distinct_statuses() {
    run_test(move || async move {
        for all_failed in [false, true] {
            let root = Directory::new();
            let (reference, page, members) = enumeration("cses", 3);
            let mut exchanges = vec![page];
            for (i, (_, url)) in members.iter().enumerate() {
                exchanges.push(member(url, if all_failed || i == 1 { 404 } else { 200 }));
            }
            let out = fetch(&root, &reference, exchanges, &[]).await.unwrap();
            assert_eq!(out.exit_code(), if all_failed { 12 } else { 9 }, "{out:?}");
            assert_eq!(out.problems.len(), 3);
            assert!(!path(&root, "contests").exists());
        }
    });
}

#[test]
fn membership_preserves_labels_overrides_and_unenumerated_records() {
    run_test(move || async move {
        let root = Directory::new();
        write(
            &root,
            "problems/cses-9/problem.toml",
            "schema=1\n[problem]\nid='cses:9'\n",
        );
        let (reference, page, members) = enumeration("atcoder", 3);
        fetch(
            &root,
            &reference,
            vec![page, member(&members[2].1, 200)],
            &["T3"],
        )
        .await
        .unwrap();
        write(
            &root,
            CONTEST,
            "schema=1\ntags=['mine'] # retained\n[contest]\nid='atcoder:abc400'\nurl='https://atcoder.jp/contests/abc400/tasks'\n[user]\nkeep=42\n[[problem]]\nid='cses:9'\nlabel='T1'\n[[problem]]\nid='atcoder:abc400_t3'\nlabel='kept' # old label\n[problem.limits]\ntime_ms=7000\n",
        );
        let (reference, page, members) = enumeration("atcoder", 3);
        let mut exchanges = vec![page];
        exchanges.extend(members.iter().map(|(_, url)| member(url, 200)));
        let out = fetch(&root, &reference, exchanges, &[]).await.unwrap();
        assert_eq!(out.exit_code(), 0, "{out:?}");
        assert_eq!(
            ids(&root, CONTEST),
            [
                "cses:9",
                "atcoder:abc400_t1",
                "atcoder:abc400_t2",
                "atcoder:abc400_t3"
            ]
        );
        let doc = document(&root, CONTEST);
        let entries = doc["problem"].as_array_of_tables().unwrap();
        assert!(entries.get(1).unwrap().get("label").is_none());
        assert_eq!(entries.get(3).unwrap()["label"].as_str(), Some("kept"));
        assert_eq!(
            entries.get(3).unwrap()["limits"]["time_ms"].as_integer(),
            Some(7000)
        );
        assert_eq!(doc["user"]["keep"].as_integer(), Some(42));
        assert_eq!(
            doc["tags"].as_array().unwrap().get(0).unwrap().as_str(),
            Some("mine")
        );
        assert!(
            out.findings
                .iter()
                .any(|f| f.starts_with("label_conflict:"))
        );
        assert!(out.findings.iter().any(|f| f.starts_with("label_changed:")));
        assert_members_committed(&root, CONTEST);
        let before = fs::read(path(&root, CONTEST)).unwrap();
        let (reference, page, members) = enumeration("atcoder", 3);
        let mut exchanges = vec![page];
        exchanges.extend(members.iter().map(|(_, url)| member(url, 200)));
        let out = fetch(&root, &reference, exchanges, &[]).await.unwrap();
        assert_eq!(out.exit_code(), 0);
        assert_eq!(fs::read(path(&root, CONTEST)).unwrap(), before);
    });
}

#[test]
fn problem_shared_by_two_remote_contests_keeps_both_memberships() {
    run_test(move || async move {
        let root = Directory::new();
        let (reference, page, members) = enumeration("atcoder", 1);
        fetch(
            &root,
            &reference,
            vec![page, member(&members[0].1, 200)],
            &[],
        )
        .await
        .unwrap();
        let original = fs::read(path(&root, CONTEST)).unwrap();
        let reference = sites::resolve("https://atcoder.jp/contests/abc401").unwrap();
        let body = String::from_utf8(enumeration("atcoder", 1).1.body)
            .unwrap()
            .replace("/contests/abc400/", "/contests/abc401/");
        let url = "https://atcoder.jp/contests/abc401/tasks/abc400_t1";
        let out = fetch(
            &root,
            &reference,
            vec![
                exchange(
                    "https://atcoder.jp/contests/abc401/tasks",
                    body.into_bytes(),
                    200,
                ),
                member(url, 200),
            ],
            &[],
        )
        .await
        .unwrap();
        assert_eq!(out.exit_code(), 0, "{out:?}");
        assert_eq!(fs::read(path(&root, CONTEST)).unwrap(), original);
        assert_eq!(
            ids(&root, "contests/atcoder-abc401/contest.toml"),
            ["atcoder:abc400_t1"]
        );
        assert_eq!(fs::read_dir(path(&root, "problems")).unwrap().count(), 1);
        assert_members_committed(&root, CONTEST);
        assert_members_committed(&root, "contests/atcoder-abc401/contest.toml");
    });
}

#[test]
fn membership_refusal_after_commit_is_partial_and_repair_allows_completion() {
    run_test(move || async move {
        for contents in [
            "schema=1\n", // Local contest cannot acquire a remote identity.
            "schema=1\n[contest]\nid='atcoder:abc401'\n",
            "schema=2\n",
            "schema=1\n[[problem]]\nid='invalid'\n",
        ] {
            let root = Directory::new();
            write(&root, CONTEST, contents);
            let (reference, page, members) = enumeration("atcoder", 1);
            let out = fetch(
                &root,
                &reference,
                vec![page, member(&members[0].1, 200)],
                &[],
            )
            .await
            .unwrap();
            assert_eq!(out.exit_code(), 9, "{out:?}");
            assert!(out.membership_error.is_some());
            assert_eq!(fs::read(path(&root, CONTEST)).unwrap(), contents.as_bytes());
            fs::remove_file(path(&root, CONTEST)).unwrap();
            let (reference, page, members) = enumeration("atcoder", 1);
            let out = fetch(
                &root,
                &reference,
                vec![page, member(&members[0].1, 200)],
                &[],
            )
            .await
            .unwrap();
            assert_eq!(out.exit_code(), 0, "{out:?}");
            assert_eq!(out.problems[0].storage.outcome, "unchanged");
            assert_members_committed(&root, CONTEST);
        }
    });
}

#[test]
fn refused_member_takes_workspace_precedence_over_partial() {
    run_test(move || async move {
        let root = Directory::new();
        write(
            &root,
            "problems/atcoder-abc400_t2/problem.toml",
            "schema=1\n[problem]\nid='local:atcoder-abc400_t2'\n",
        );
        let (reference, page, members) = enumeration("atcoder", 3);
        let out = fetch(
            &root,
            &reference,
            vec![page, member(&members[0].1, 200), member(&members[2].1, 200)],
            &[],
        )
        .await
        .unwrap();
        assert_eq!(out.exit_code(), 8, "{out:?}");
        assert_eq!(out.problems[1].storage.outcome, "refused");
        assert_eq!(
            ids(&root, CONTEST),
            ["atcoder:abc400_t1", "atcoder:abc400_t3"]
        );
        assert_members_committed(&root, CONTEST);
    });
}

#[test]
fn bulk_budget_is_shared_and_exhausted_members_still_get_outcomes() {
    // Codeforces' 2 s spacing exhausts the 15 min network-time budget before
    // the 200-request bound this test pins; the shared bound is site-neutral.
    for site in ["cses", "cses-contest"] {
        run_test(move || async move {
            // This row pins the request bound, not runner throughput. Anchor
            // both permit wall time and deadlines to paused Tokio time: durable
            // writes between requests must not spend the scaled time budget.
            tokio::time::pause();
            let root = Directory::new();
            let (reference, page, members) = enumeration(site, 50);
            let mut exchanges = vec![page, member(&members[0].1, 200)];
            // Each remaining member needs two redirects and three status attempts.
            // Stop at the invocation's wire bound; later attempts must send nothing.
            for (label, url) in members.iter().skip(1) {
                let redirected = if site == "cses" {
                    format!("https://cses.fi/problemset/view/{label}")
                } else {
                    format!("{url}?hop=1")
                };
                let final_url = format!("{url}/");
                let mut first = exchange(url, Vec::new(), 302);
                first
                    .headers
                    .insert("location", HeaderValue::from_str(&redirected).unwrap());
                let mut second = exchange(&redirected, Vec::new(), 302);
                second
                    .headers
                    .insert("location", HeaderValue::from_str(&final_url).unwrap());
                for next in [
                    first,
                    second,
                    member(&final_url, 502),
                    member(&final_url, 502),
                    member(&final_url, 502),
                ] {
                    if exchanges.len() < 200 {
                        exchanges.push(next);
                    }
                }
            }
            let replay = Replay::new(exchanges);
            write(&root, "cpforge.toml", b"schema=1\n");
            let mut clock = timing();
            clock.test.divisor = 25;
            clock.test.clock = Some((crate::http::server::now(), tokio::time::Instant::now()));
            let mut http = CachedDispatcher::new(
                root.0.clone(),
                Dispatcher::new(PermitStore::new(root.0.clone(), clock))
                    .with_test_transport(Transport::replay(replay.clone()).unwrap()),
                false,
            );
            let lock = WorkspaceLock::new(&root.0).unwrap();
            let out = fetch::selection(
                &lock,
                &mut http,
                &reference,
                Language::English,
                TIME,
                &CancelToken::new(),
                &mut SelectionOptions::default(),
            )
            .await
            .unwrap();
            assert_eq!(http.dispatcher.wire_requests(), 200);
            replay.assert_finished(http.dispatcher.wire_requests());
            assert_eq!(out.exit_code(), 9, "{out:?}");
            assert_eq!(out.problems.len(), 50);
            assert_eq!(out.problems[0].storage.outcome, "committed");
            assert!(
                out.problems
                    .iter()
                    .skip(1)
                    .all(|p| p.failure.as_ref().is_some_and(|f| f.class == "network"))
            );
            assert!(
                out.problems
                    .iter()
                    .rev()
                    .take(10)
                    .all(|p| p.failure.as_ref().is_some_and(|f| f.reason == "budget"))
            );
            if site == "cses" {
                assert!(!path(&root, "contests").exists());
            } else if site == "cses-contest" {
                assert_eq!(
                    ids(&root, "contests/cses-510/contest.toml"),
                    ["cses:510-t1"]
                );
            } else {
                let native = if site == "codeforces-gym" {
                    "gym100001"
                } else {
                    "1950"
                };
                assert_eq!(
                    ids(&root, &format!("contests/codeforces-{native}/contest.toml")),
                    [format!("codeforces:{native}-t1")]
                );
            }
            clean(&root);
        });
    }
}

#[test]
fn cancellation_omits_unstarted_members_and_rerun_completes() {
    run_test(move || async move {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let root = Directory::new();
        let (reference, page, members) = enumeration("atcoder", 4);
        let replay = Replay::new(vec![page, member(&members[0].1, 200)]);
        let cancel = CancelToken::new();
        let token = cancel.clone();
        let sends = Arc::new(AtomicUsize::new(0));
        let mut clock = timing();
        clock.test.barrier = Some(Arc::new(move |point| {
            if point == "http.before_send" && sends.fetch_add(1, Ordering::SeqCst) == 2 {
                token.cancel();
            }
        }));
        write(&root, "cpforge.toml", b"schema=1\n");
        let mut http = CachedDispatcher::new(
            root.0.clone(),
            Dispatcher::new(PermitStore::new(root.0.clone(), clock))
                .with_test_transport(Transport::replay(replay.clone()).unwrap()),
            false,
        );
        let lock = WorkspaceLock::new(&root.0).unwrap();
        let out = fetch::selection(
            &lock,
            &mut http,
            &reference,
            Language::English,
            TIME,
            &cancel,
            &mut SelectionOptions::default(),
        )
        .await
        .unwrap();
        replay.assert_finished(http.dispatcher.wire_requests());
        assert!(out.cancelled);
        assert_eq!(out.exit_code(), 130);
        assert_eq!(out.members, 4);
        assert_eq!(out.problems.len(), 2);
        assert_eq!(out.problems[0].storage.outcome, "committed");
        assert_eq!(out.problems[1].storage.outcome, "cancelled");
        assert!(!path(&root, CONTEST).exists());
        clean(&root);
        drop(http);
        drop(lock);
        // Cancellation before headers persists the request fallback (90 s,
        // scaled here). An immediate rerun correctly refuses that cooldown
        // before sending even its enumeration request. Let it expire first;
        // run_test bounds this real-clock wait and the complete rerun.
        let state = root.state(crate::http::permit::Host::AtCoder);
        assert!(state.get("pending").is_none());
        let next = state["next_allowed_at_ms"].as_integer().unwrap() as u64;
        let remaining = next.saturating_sub(timing().now());
        assert!(remaining <= timing().ms(crate::http::permit::FALLBACK));
        tokio::time::sleep(Duration::from_millis(remaining)).await;
        let (reference, page, members) = enumeration("atcoder", 4);
        let mut exchanges = vec![page];
        exchanges.extend(members.iter().map(|(_, url)| member(url, 200)));
        let out = fetch(&root, &reference, exchanges, &[]).await.unwrap();
        assert_eq!(out.exit_code(), 0, "{out:?}");
        assert_eq!(ids(&root, CONTEST).len(), 4);
        assert_members_committed(&root, CONTEST);
    });
}

#[test]
fn yukicoder_contest_members_share_the_invocation_deadline() {
    run_test(move || async move {
        let root = Directory::new();
        let (reference, page, members) = enumeration("yukicoder", 3);
        let replay = Replay::new(vec![page, member(&members[0].1, 200)]);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        let lock = WorkspaceLock::new(&root.0).unwrap();
        // Keep a full second for parsing and storage between the two-second
        // courtesy intervals; run_test bounds the complete real-clock test.
        http.dispatcher.permits.timing.test.divisor = 1;
        let spacing = http.dispatcher.permits.timing.duration(2000);
        http.dispatcher
            .set_test_deadline(tokio::time::Instant::now() + spacing + spacing / 2);
        let out = fetch::selection(
            &lock,
            &mut http,
            &reference,
            Language::English,
            TIME,
            &CancelToken::new(),
            &mut SelectionOptions::default(),
        )
        .await
        .unwrap();
        replay.assert_finished(2);
        assert_eq!(http.dispatcher.wire_requests(), 2);
        assert_eq!(out.exit_code(), 9, "{out:?}");
        assert_eq!(out.problems.len(), 3);
        assert_eq!(out.problems[0].storage.outcome, "committed");
        for problem in out.problems.iter().skip(1) {
            let error = problem.failure.as_ref().unwrap();
            assert_eq!((error.class, error.reason), ("network", "budget"));
        }
        assert_eq!(
            ids(&root, "contests/yukicoder-456/contest.toml"),
            ["yukicoder:1"]
        );
        clean(&root);
    });
}

#[cfg(feature = "storage-test-hooks")]
mod crash {
    use super::*;
    use std::{
        collections::BTreeMap,
        process::{Command, Stdio},
        time::Instant,
    };

    #[test]
    #[ignore = "subprocess entry for selection crash cells"]
    fn driver() {
        let base = PathBuf::from(std::env::var_os("CPF_SELECTION_DRIVER").expect("driver root"));
        #[cfg(unix)]
        {
            let limit = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            // SAFETY: suppresses core files only in this crash-test child.
            assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_CORE, &limit) }, 0);
        }
        #[cfg(windows)]
        // SAFETY: suppresses crash dialogs only in this crash-test child.
        unsafe {
            windows_sys::Win32::System::Diagnostics::Debug::SetErrorMode(
                windows_sys::Win32::System::Diagnostics::Debug::SEM_NOGPFAULTERRORBOX,
            );
        }
        run_test(move || async move {
            // The harness owns this directory across interrupted invocations.
            let root = std::mem::ManuallyDrop::new(Directory(base));
            let (reference, page, members) = enumeration("atcoder", 4);
            let mut exchanges = vec![page];
            exchanges.extend(members.iter().map(|(_, url)| member(url, 200)));
            let out = fetch(&root, &reference, exchanges, &[]).await.unwrap();
            assert_eq!(out.exit_code(), 0, "{out:?}");
            assert_eq!(out.problems.len(), 4);
        });
    }

    fn invoke(root: &Directory, point: Option<&str>) {
        let log = fs::File::create(path(root, "driver.log")).unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--ignored",
                "--exact",
                "http::conformance::fetch::selection::crash::driver",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("CPF_SELECTION_DRIVER", &root.0)
            .env_remove("CPF_STORAGE_CRASH_FILE")
            .env_remove("CPF_STORAGE_FIXED_JOB_ID")
            .env_remove("CPF_STORAGE_PAUSE_AT")
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log);
        if let Some(point) = point {
            command.env("CPF_STORAGE_CRASH_AT", point);
        } else {
            command.env_remove("CPF_STORAGE_CRASH_AT");
        }
        let mut child = command.spawn().unwrap();
        let until = Instant::now() + Duration::from_secs(30);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait();
                panic!("selection crash-cell watchdog");
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let log = fs::read_to_string(path(root, "driver.log")).unwrap();
        assert_eq!(status.success(), point.is_none(), "{log}");
        if let Some(point) = point {
            assert!(log.contains(&format!("CPF-CRASH-AT {point}")), "{log}");
        }
    }
    fn snapshot(directory: &std::path::Path) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut files = BTreeMap::new();
        if let Ok(entries) = fs::read_dir(directory) {
            for entry in entries {
                let entry = entry.unwrap();
                let path = entry.path();
                if entry.file_type().unwrap().is_dir() {
                    files.extend(snapshot(&path));
                } else {
                    files.insert(path, fs::read(entry.path()).unwrap());
                }
            }
        }
        files
    }
    fn assert_finished(root: &Directory) {
        assert_eq!(
            ids(root, CONTEST),
            [
                "atcoder:abc400_t1",
                "atcoder:abc400_t2",
                "atcoder:abc400_t3",
                "atcoder:abc400_t4",
            ]
        );
        assert_members_committed(root, CONTEST);
        for i in 1..=4 {
            let name = format!("atcoder-abc400_t{i}");
            let doc = document(root, &format!("problems/{name}/tests.toml"));
            let txn = doc["fetch"]["txn"].as_str().unwrap();
            let history = document(root, &format!(".cpforge/fetch/{name}/txn-{txn}.toml"));
            assert_eq!(history["outcome"].as_str(), Some("committed"));
            assert_eq!(doc["test"].as_array_of_tables().unwrap().len(), 1);
            assert!(!path(root, &format!(".cpforge/fetch/{name}/journal.toml")).exists());
        }
        for path in snapshot(&root.0).keys() {
            assert!(
                !path
                    .components()
                    .any(|c| c.as_os_str().to_string_lossy().starts_with(".cpf-tmp-")),
                "{}",
                path.display()
            );
        }
        clean(root);
    }
    fn cell(point: &str, expected_members: usize, contest_exists: bool) {
        let reference = Directory::new();
        invoke(&reference, None);
        assert_finished(&reference);
        let root = Directory::new();
        write(&root, "user-content", b"preserve this");
        invoke(&root, Some(point));
        assert_eq!(
            fs::read_dir(path(&root, "problems")).unwrap().count(),
            expected_members
        );
        assert_eq!(path(&root, CONTEST).exists(), contest_exists);
        if contest_exists {
            assert_members_committed(&root, CONTEST);
        }
        let tests_before: BTreeMap<_, _> = snapshot(&path(&root, "problems"))
            .into_iter()
            .filter(|(p, _)| p.parent().unwrap().file_name() == Some(std::ffi::OsStr::new("tests")))
            .collect();
        invoke(&root, None);
        assert_finished(&root);
        assert_eq!(
            fs::read(path(&root, CONTEST)).unwrap(),
            fs::read(path(&reference, CONTEST)).unwrap()
        );
        for (path, bytes) in tests_before {
            assert_eq!(fs::read(path).unwrap(), bytes);
        }
        assert_eq!(
            fs::read(path(&root, "user-content")).unwrap(),
            b"preserve this"
        );
    }

    #[test]
    fn row_24_kill_after_second_member_rerun_completes_four_members() {
        cell("fetch.member_finished#2", 2, false);
    }
    #[test]
    fn row_24_kill_after_contest_creation_rerun_completes_membership() {
        cell("fetch.contest_created", 4, true);
    }
    #[test]
    fn row_24_kill_after_membership_edit_rerun_is_idempotent() {
        cell("fetch.membership_edited", 4, true);
    }
}
