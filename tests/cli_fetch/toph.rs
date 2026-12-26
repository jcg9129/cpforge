//! toph synthetic replay through the CLI and workspace transactions.
use super::*;

#[test]
fn toph_problem_fetch_uses_cache_status_fsck_and_both_layouts() {
    let html = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("toph")
            .join("limit-spellings")
            .join("body-0.html"),
    )
    .unwrap();
    let url = "https://toph.co/p/synthetic-edge";
    let request = "https://toph.co/p/synthetic-edge";
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[exchange(request, 200, &html)]);
        let fetched = f.json(&["fetch", url, "--json"], 0);
        assert_eq!(fetched["selection"]["identity"], "toph:synthetic-edge");
        assert_eq!(fetched["network"]["wire_requests"], 1);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        let problem = if layout == "flat" {
            "problems/toph-synthetic-edge"
        } else {
            "problems/toph/synthetic-edge"
        };
        let tests = f.path(problem).join("tests");
        assert_eq!(
            fs::read(tests.join("sample-1.in")).unwrap(),
            " 7 & λ\n\t8  \n".as_bytes()
        );
        assert_eq!(fs::read(tests.join("sample-1.ans")).unwrap(), b"<ok>  \n");
        let metadata = fs::read_to_string(f.path(problem).join("problem.toml")).unwrap();
        assert!(metadata.contains("Synthetic Edge"));
        let record: toml_edit::DocumentMut = metadata.parse().unwrap();
        assert_eq!(record["problem"]["url"].as_str(), Some(url));
        assert_eq!(fetched["problems"][0]["provenance"]["url"], request);
        assert_eq!(fetched["problems"][0]["provenance"]["final_url"], request);
        let status = f.json(&["status", "toph-synthetic-edge", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "toph:synthetic-edge");
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(&["fetch", "toph-synthetic-edge", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], request);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], request);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(&["fetch", "toph:synthetic-edge", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], request);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], request);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        f.run(&["fsck"], 0);
        let migrated = if other == "site" {
            "problems/toph/synthetic-edge"
        } else {
            "problems/toph-synthetic-edge"
        };
        assert!(f.path(migrated).join("problem.toml").is_file());
        if other == "flat" {
            assert!(!f.path("problems").join("toph").exists());
        }
        for args in [
            vec!["fetch", url, "--only", "A", "--json"],
            vec!["fetch", url, "--all-in-section", "--json"],
        ] {
            f.run(&args, 2);
        }
    }
}

fn corpus(name: &str) -> Vec<Value> {
    super::qoj::corpus("toph", name)
}

fn member(slug: &str) -> Vec<Value> {
    let mut exchanges = corpus("limit-spellings");
    exchanges[0]["url"] = json!(format!("https://toph.co/p/{slug}"));
    exchanges
}

#[test]
fn contest_only_offline_refetch_membership_and_layouts() {
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        let mut exchanges = corpus("contest-three");
        exchanges.extend(member("one"));
        exchanges.extend(member("three"));
        f.replay(&exchanges);
        let fetched = f.json(
            &[
                "fetch",
                "https://toph.co/c/synthetic-contest",
                "--only",
                "C",
                "--only",
                "A",
                "--only",
                "C",
                "--json",
            ],
            0,
        );
        assert_eq!(fetched["selection"]["identity"], "toph:synthetic-contest");
        assert_eq!(fetched["selection"]["members"], 2);
        assert_eq!(fetched["network"]["wire_requests"], 3);
        assert_eq!(fetched["problems"][0]["identity"], "toph:one");
        assert_eq!(fetched["problems"][1]["identity"], "toph:three");
        let contest = if layout == "flat" {
            "contests/toph-synthetic-contest"
        } else {
            "contests/toph/synthetic-contest"
        };
        let record: toml_edit::DocumentMut =
            fs::read_to_string(f.path(contest).join("contest.toml"))
                .unwrap()
                .parse()
                .unwrap();
        assert_eq!(
            record["contest"]["url"].as_str(),
            Some("https://toph.co/problems/contests/synthetic-contest")
        );
        assert_eq!(record["problem"].as_array_of_tables().unwrap().len(), 2);
        let status = f.json(&["status", "toph-synthetic-contest/A", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "toph:one");
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(
            &[
                "fetch",
                "contest:toph-synthetic-contest",
                "--only",
                "C",
                "--offline",
                "--json",
            ],
            0,
        );
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["identity"], "toph:three");
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        for reference in ["toph-one", "toph:one"] {
            let report = f.json(&["fetch", reference, "--offline", "--json"], 0);
            assert_eq!(report["network"]["wire_requests"], 0);
            assert_eq!(report["problems"][0]["outcome"], "unchanged");
        }
        f.run(&["fsck"], 0);
        let mut exchanges = corpus("contest-three");
        exchanges.extend(member("two"));
        f.replay(&exchanges);
        let fetched = f.json(
            &[
                "fetch",
                "contest:toph-synthetic-contest",
                "--only",
                "B",
                "--json",
            ],
            0,
        );
        assert_eq!(fetched["network"]["wire_requests"], 2);
        assert_eq!(fetched["problems"][0]["identity"], "toph:two");
        f.run(&["fsck"], 0);
    }
}

#[test]
fn invalid_enumerations_publish_nothing_and_robots_paths_send_nothing() {
    for name in ["contest-next", "contest-bad-label", "contest-foreign"] {
        let f = Fixture::new();
        f.replay(&corpus(name));
        let args = ["fetch", "https://toph.co/c/synthetic-contest", "--json"];
        let mut command = f.command(&args);
        command.env("CPF_HTTP_LOG", f.path("http.jsonl"));
        let output = f.run_command(command, &args, 12);
        let fetched: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(fetched["class"], "site");
        assert_eq!(
            fs::read_to_string(f.path("http.jsonl"))
                .unwrap()
                .lines()
                .count(),
            1
        );
        assert!(!f.path("problems").exists());
        assert!(!f.path("contests").exists());
    }
    for path in [
        "/_",
        "/api",
        "/arena",
        "/authorize",
        "/contests/training",
        "/login/",
        "/s/",
        "/search",
        "/settings",
        "/p/a/submit",
    ] {
        let f = Fixture::new();
        let report = f.json(&["fetch", &format!("https://toph.co{path}"), "--json"], 12);
        assert_eq!(report["document"], "error");
        for path in ["permit", ".cpforge/cache/http", "problems", "contests"] {
            assert!(!f.path(path).exists());
        }
    }
}
