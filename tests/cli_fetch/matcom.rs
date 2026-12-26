//! matcom synthetic replay through the CLI and workspace transactions.
use super::*;

#[test]
fn matcom_problem_fetch_uses_cache_status_fsck_and_both_layouts() {
    let html = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("matcom")
            .join("no-gpp")
            .join("body-0.html"),
    )
    .unwrap();
    let url = "https://matcomgrader.com/problem/17/synthetic-edge/";
    let request = "https://matcomgrader.com/problem/17/synthetic-edge/";
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[exchange(request, 200, &html)]);
        let fetched = f.json(&["fetch", url, "--json"], 0);
        assert_eq!(fetched["selection"]["identity"], "matcom:17");
        assert_eq!(fetched["network"]["wire_requests"], 1);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        let problem = if layout == "flat" {
            "problems/matcom-17"
        } else {
            "problems/matcom/17"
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
        let status = f.json(&["status", "matcom-17", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "matcom:17");
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(&["fetch", "matcom-17", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], request);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], request);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(&["fetch", "matcom:17", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], request);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], request);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        f.run(&["fsck"], 0);
        let migrated = if other == "site" {
            "problems/matcom/17"
        } else {
            "problems/matcom-17"
        };
        assert!(f.path(migrated).join("problem.toml").is_file());
        if other == "flat" {
            assert!(!f.path("problems").join("matcom").exists());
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
    super::qoj::corpus("matcom", name)
}

fn member(path: &str) -> Vec<Value> {
    let mut exchanges = corpus("no-gpp");
    exchanges[0]["url"] = json!(format!("https://matcomgrader.com/problem/{path}/"));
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
        let mut exchanges = corpus("contest-order");
        exchanges.extend(member("90/higher-id"));
        exchanges.extend(member("17/synthetic-edge"));
        f.replay(&exchanges);
        let fetched = f.json(
            &[
                "fetch",
                "https://matcomgrader.com/contest/overview/31",
                "--only",
                "A",
                "--only",
                "B",
                "--only",
                "A",
                "--json",
            ],
            0,
        );
        assert_eq!(fetched["selection"]["identity"], "matcom:31");
        assert_eq!(fetched["selection"]["members"], 2);
        assert_eq!(fetched["network"]["wire_requests"], 3);
        assert_eq!(fetched["problems"][0]["identity"], "matcom:90");
        assert_eq!(fetched["problems"][1]["identity"], "matcom:17");
        let contest = if layout == "flat" {
            "contests/matcom-31"
        } else {
            "contests/matcom/31"
        };
        let record: toml_edit::DocumentMut =
            fs::read_to_string(f.path(contest).join("contest.toml"))
                .unwrap()
                .parse()
                .unwrap();
        assert_eq!(
            record["contest"]["url"].as_str(),
            Some("https://matcomgrader.com/contest/problems/31")
        );
        assert_eq!(record["problem"].as_array_of_tables().unwrap().len(), 2);
        let status = f.json(&["status", "matcom-31/B", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "matcom:90");
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(
            &[
                "fetch",
                "contest:matcom-31",
                "--only",
                "A",
                "--offline",
                "--json",
            ],
            0,
        );
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["identity"], "matcom:17");
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        for reference in ["matcom-90", "matcom:90"] {
            let report = f.json(&["fetch", reference, "--offline", "--json"], 0);
            assert_eq!(report["network"]["wire_requests"], 0);
            assert_eq!(report["problems"][0]["outcome"], "unchanged");
        }
        f.run(&["fsck"], 0);
        let mut exchanges = corpus("contest-order");
        exchanges.extend(member("17/synthetic-edge"));
        f.replay(&exchanges);
        let fetched = f.json(&["fetch", "contest:matcom-31", "--only", "A", "--json"], 0);
        assert_eq!(fetched["network"]["wire_requests"], 2);
        assert_eq!(fetched["problems"][0]["identity"], "matcom:17");
        f.run(&["fsck"], 0);
    }
}

#[test]
fn invalid_enumerations_publish_nothing_and_robots_paths_send_nothing() {
    for name in ["contest-duplicate", "contest-bad-label", "contest-foreign"] {
        let f = Fixture::new();
        f.replay(&corpus(name));
        let args = [
            "fetch",
            "https://matcomgrader.com/contest/overview/31",
            "--json",
        ];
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
        "/submit/17/",
        "/contests/",
        "/users/one/",
        "/status/",
        "/problem/17/a/submit",
    ] {
        let f = Fixture::new();
        let report = f.json(
            &[
                "fetch",
                &format!("https://matcomgrader.com{path}"),
                "--json",
            ],
            12,
        );
        assert_eq!(report["document"], "error");
        for path in ["permit", ".cpforge/cache/http", "problems", "contests"] {
            assert!(!f.path(path).exists());
        }
    }
}

#[test]
fn bare_identity_defaults_then_slug_changes_are_stored_and_reused() {
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&corpus("bare-identity"));
        let got = f.json(&["fetch", "matcom:17", "--json"], 0);
        assert_eq!(
            got["selection"]["url"],
            "https://matcomgrader.com/problem/17/problem/"
        );
        let directory = if layout == "flat" {
            "problems/matcom-17"
        } else {
            "problems/matcom/17"
        };
        let samples = fs::read(f.path(directory).join("tests/sample-1.in")).unwrap();
        let wrong = "https://matcomgrader.com/problem/17/wrong-slug/";
        f.replay(&corpus("wrong-slug"));
        let got = f.json(&["fetch", wrong, "--json"], 0);
        assert_eq!(got["selection"]["identity"], "matcom:17");
        assert_eq!(got["problems"][0]["outcome"], "committed");
        assert_eq!(
            fs::read(f.path(directory).join("tests/sample-1.in")).unwrap(),
            samples
        );
        let metadata = fs::read_to_string(f.path(directory).join("problem.toml")).unwrap();
        let record: toml_edit::DocumentMut = metadata.parse().unwrap();
        assert_eq!(record["problem"]["url"].as_str(), Some(wrong));
        f.replay(&[]);
        for operand in ["matcom:17", "matcom-17"] {
            let got = f.json(&["fetch", operand, "--offline", "--json"], 0);
            assert_eq!(got["selection"]["url"], wrong);
            assert_eq!(got["network"]["wire_requests"], 0);
            assert_eq!(got["problems"][0]["outcome"], "unchanged");
        }
        f.run(&["fsck"], 0);
        // Missing stored URL uses the same default as a new bare identity.
        let mut record: toml_edit::DocumentMut = metadata.parse().unwrap();
        record["problem"].as_table_mut().unwrap().remove("url");
        f.write(&format!("{directory}/problem.toml"), record.to_string());
        f.replay(&corpus("bare-identity"));
        let got = f.json(&["fetch", "matcom-17", "--json"], 0);
        assert_eq!(
            got["selection"]["url"],
            "https://matcomgrader.com/problem/17/problem/"
        );
        f.run(&["fsck"], 0);
    }
}
