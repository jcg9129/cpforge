//! acmp legacy HTML replay through the CLI and workspace transactions.
use super::*;

#[test]
fn acmp_statement_fetch_uses_cache_status_fsck_and_both_layouts() {
    let raw = fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("acmp")
            .join("ordinary")
            .join("body-0.html"),
    )
    .unwrap();
    let url = "https://acmp.ru/index.asp?main=task&id_task=42";
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[json!({"url":url,"conditional":false,"status":200,
            "headers":[["content-type","text/html"]],"body_bytes":raw})]);
        let fetched = f.json(&["fetch", url, "--json"], 0);
        assert_eq!(fetched["selection"]["identity"], "acmp:42");
        assert_eq!(fetched["network"]["wire_requests"], 1);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        let problem = if layout == "flat" {
            "problems/acmp-42"
        } else {
            "problems/acmp/42"
        };
        let tests = f.path(problem).join("tests");
        assert_eq!(fs::read(tests.join("sample-1.in")).unwrap(), b"23 18\n");
        assert_eq!(fs::read(tests.join("sample-1.ans")).unwrap(), b"41\n");
        let metadata = fs::read_to_string(f.path(problem).join("problem.toml")).unwrap();
        assert!(metadata.contains("Сумма маршрутов"));
        let record: toml_edit::DocumentMut = metadata.parse().unwrap();
        assert_eq!(record["problem"]["url"].as_str(), Some(url));
        assert_eq!(fetched["problems"][0]["provenance"]["url"], url);
        assert_eq!(fetched["problems"][0]["provenance"]["final_url"], url);
        let status = f.json(&["status", "acmp-42", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "acmp:42");
        use sha2::{Digest, Sha256};
        let hash = format!("{:x}", Sha256::digest(&raw));
        assert_eq!(fetched["problems"][0]["provenance"]["body_sha256"], hash);
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(&["fetch", "acmp-42", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["body_sha256"], hash);
        assert_eq!(cached["problems"][0]["provenance"]["url"], url);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], url);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(&["fetch", "acmp:42", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["body_sha256"], hash);
        assert_eq!(cached["problems"][0]["provenance"]["url"], url);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], url);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        f.run(&["fsck"], 0);
        let migrated = if other == "site" {
            "problems/acmp/42"
        } else {
            "problems/acmp-42"
        };
        assert!(f.path(migrated).join("problem.toml").is_file());
        if other == "flat" {
            assert!(!f.path("problems").join("acmp").exists());
        }
        for args in [
            vec!["fetch", url, "--only", "A", "--json"],
            vec!["fetch", url, "--all-in-section", "--json"],
        ] {
            f.run(&args, 2);
        }
    }
}
