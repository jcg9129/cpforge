use super::*;
use copy::Outcome;
use records::{File, Manifest};
use sha2::{Digest, Sha256};

#[test]
fn primary_file_size_uses_only_the_matching_record() {
    let path = Path::new("unopened workspace/files/main.cpp");
    let files = [File {
        path: "main.cpp".into(),
        bytes: 42183,
        sha256: "0".repeat(64),
    }];
    assert_eq!(
        primary_file_line(path, Some("main.cpp"), &files),
        format!("path: {} (42183 bytes, 41.2 KiB)", path.display())
    );
    for primary in [None, Some("unknown.cpp")] {
        assert_eq!(
            primary_file_line(path, primary, &files),
            format!("path: {}", path.display())
        );
    }
}

#[test]
fn other_files_use_the_version_root_when_the_primary_is_nested() {
    let files_dir = PathBuf::from("workspace").join("version").join("files");
    let files: Vec<_> = ["Z.cpp", "nested/main.cpp", "nested/é.cpp"]
        .into_iter()
        .map(|path| File {
            path: path.into(),
            sha256: "0".repeat(64),
            bytes: 0,
        })
        .collect();
    let path = records::relative(&files_dir, "nested/main.cpp");
    assert_eq!(
        other_file_lines(&path, Some("nested/main.cpp"), &files),
        [
            format!("also: {} (0 bytes)", files_dir.join("Z.cpp").display()),
            format!(
                "also: {} (0 bytes)",
                files_dir.join("nested").join("é.cpp").display()
            ),
        ]
    );
    assert!(other_file_lines(&files_dir, None, &files).is_empty());
}

#[test]
fn source_copy_document_matches_independent_vector() {
    let id = "v-20261124T153012345Z-1a2b3c4d";
    let outcome = Outcome {
        manifest: Manifest {
            files_pattern: None,
            mapping: Vec::new(),
            mapping_cap: 64 * 1024 * 1024,
            stage: None,
            id: id.into(),
            problem: "local:p".into(),
            created_at: "2026-11-24T15:30:12.345Z".into(),
            language: "cpp".into(),
            files: vec![File {
                path: "main.cpp".into(),
                sha256: format!("{:x}", Sha256::digest(b"source\n")),
                bytes: 7,
            }],
        },
        path: PathBuf::from(format!("/workspace/.cpforge/submit/p/{id}/files/main.cpp")),
        current: true,
        clipboard: clipboard::Clipboard::NotRequested,
        warnings: Vec::new(),
    };
    assert_eq!(
        crate::report::wire::encode_submit("unix", &outcome, None).unwrap(),
        include_bytes!("../../tests/fixtures/submit/submit.json")
    );
}

#[test]
fn version_ids_require_calendar_ranges_and_exact_lowercase_hex_width() {
    assert!(valid_id("v-20261124T153012345Z-1a2b3c4d"));
    for id in [
        "v-20261124T153012345Z-1A2B3C4D",
        "v-20261124T153012345Z-1a2b3c4",
        "v-20261124T153012345Z-1a2b3c4d5",
        "v-20261124T153012345-1a2b3c4d",
        "v-20261324T153012345Z-1a2b3c4d",
        "v-20260230T153012345Z-1a2b3c4d",
        "v-20261124T153060345Z-1a2b3c4d",
    ] {
        assert!(!valid_id(id), "{id}");
    }
}

#[test]
fn long_portable_paths_exceed_the_manifest_cap_in_both_modes() {
    let directories = (0..9)
        .map(|k| format!("d{k}{}", "x".repeat(238)))
        .collect::<Vec<_>>()
        .join("/");
    let files: Vec<_> = (0..256)
        .map(|index| {
            let path = format!("{directories}/f{index:03}{}", "y".repeat(247));
            assert_eq!(path.len(), 2420);
            File {
                path,
                sha256: "f".repeat(64),
                bytes: 1,
            }
        })
        .collect();
    let mut manifest = Manifest {
        files_pattern: None,
        mapping: Vec::new(),
        mapping_cap: 64 * 1024 * 1024,
        id: "v-20261124T153012345Z-1a2b3c4d".into(),
        problem: "local:p".into(),
        created_at: "2026-11-24T15:30:12.345Z".into(),
        language: "cpp".into(),
        files,
        stage: None,
    };
    let source_bytes = manifest.render().len();
    assert_eq!(source_bytes, 1_294_779);
    assert_eq!(
        manifest.render_bounded(),
        Err("submission manifest too large")
    );
    manifest.stage = Some(Box::new(records::StageManifest {
        test: None,
        profile: None,
        job: "20261124153012345-0123456789abcdef".into(),
        judge: None,
        program: PathBuf::from("distill"),
        spec_sha256: "f".repeat(64),
        version: "unpinned".into(),
        probe_program: None,
        inputs: manifest.files.clone(),
        solutions: manifest.files.iter().map(|f| f.path.clone()).collect(),
        primary: None,
    }));
    assert!(manifest.render().len() > source_bytes);
    assert_eq!(
        manifest.render_bounded(),
        Err("submission manifest too large")
    );
}

#[cfg(windows)]
#[test]
fn submission_native_storage_uses_lossless_wtf16le() {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    let units = [b'C' as u16, b':' as u16, b'\\' as u16, 0xd800];
    let path = PathBuf::from(OsString::from_wide(&units));
    let item = records::native(&path);
    let raw = item
        .as_table_like()
        .unwrap()
        .get("bytes_b64")
        .unwrap()
        .as_str()
        .unwrap();
    assert_eq!(
        crate::report::wire::decode_base64(raw).unwrap(),
        units
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>()
    );
}

#[test]
fn manifest_rejects_unknown_keys() {
    let (id, created_at) = records::version_id().unwrap();
    let root = std::env::temp_dir().join(format!(
        "cpf-manifest-{}",
        crate::build::BuildId::generate().unwrap()
    ));
    let directory = root.join(&id);
    std::fs::create_dir_all(directory.join("files")).unwrap();
    std::fs::write(directory.join("files").join("main.cpp"), b"source\n").unwrap();
    let mut manifest = Manifest {
        files_pattern: None,
        mapping: Vec::new(),
        mapping_cap: 64 * 1024 * 1024,
        id,
        created_at,
        problem: "local:p".into(),
        language: "cpp".into(),
        files: vec![File {
            path: "main.cpp".into(),
            sha256: format!("{:x}", Sha256::digest(b"source\n")),
            bytes: 7,
        }],
        stage: None,
    };
    for stage in [false, true] {
        if stage {
            manifest.stage = Some(Box::new(records::StageManifest {
                test: Some(records::ArtifactTest {
                    verdict: "passed",
                    tests: 1,
                    score: None,
                }),
                profile: None,
                job: "20261124153012345-0123456789abcdef".into(),
                judge: None,
                program: PathBuf::from("distill"),
                spec_sha256: "a".repeat(64),
                version: "unpinned".into(),
                probe_program: None,
                inputs: manifest.files.clone(),
                solutions: vec!["main.cpp".into()],
                primary: Some("main.cpp".into()),
            }));
        }
        let bytes = manifest.render();
        let path = directory.join("manifest.toml");
        std::fs::write(&path, &bytes).unwrap();
        assert!(matches!(
            records::read_manifest(&directory),
            crate::storage::Record::Valid(_)
        ));
        let keys: &[&str] = if stage {
            &["root", "input", "file", "tool", "test", "solution"]
        } else {
            &["root", "input", "file"]
        };
        for &key in keys {
            let mut document: toml_edit::DocumentMut =
                std::str::from_utf8(&bytes).unwrap().parse().unwrap();
            match key {
                "root" => document["unknown"] = toml_edit::value(true),
                "input" | "file" | "solution" => {
                    document[key]
                        .as_array_of_tables_mut()
                        .unwrap()
                        .get_mut(0)
                        .unwrap()["unknown"] = toml_edit::value(true)
                }
                _ => document[key]["unknown"] = toml_edit::value(true),
            }
            std::fs::write(&path, document.to_string()).unwrap();
            match records::read_manifest(&directory) {
                crate::storage::Record::Malformed(crate::storage::MalformedRecord::Fields(
                    reason,
                )) => assert_eq!(reason, "unknown manifest key", "{key}"),
                other => panic!("{key}: {other:?}"),
            }
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn codeforces_submit_urls_use_validated_identity_and_uppercase_label() {
    for (identity, expected) in [
        (
            "codeforces:1950-a",
            "https://codeforces.com/contest/1950/submit/A",
        ),
        (
            "codeforces:1791-g1",
            "https://codeforces.com/contest/1791/submit/G1",
        ),
        (
            "codeforces:gym100001-a",
            "https://codeforces.com/gym/100001/submit/A",
        ),
    ] {
        assert_eq!(submit_url(identity, None).as_deref(), Some(expected));
    }
    for identity in [
        "codeforces:1950-A",
        "codeforces:gym1-a",
        "codeforces:1950",
        "codeforces:0-a",
    ] {
        assert!(submit_url(identity, None).is_none());
    }
}

#[test]
fn kattis_submit_stage_has_no_url() {
    assert_eq!(
        submit_url(
            "kattis:pebbles",
            Some("https://open.kattis.com/problems/pebbles")
        ),
        None
    );
}

#[test]
fn librarychecker_submit_stage_has_no_url() {
    assert_eq!(
        submit_url(
            "librarychecker:aplusb",
            Some("https://judge.yosupo.jp/problem/aplusb")
        ),
        None
    );
}

#[test]
fn yukicoder_submit_urls_use_validated_problem_numbers() {
    for number in ["1", "123", "9999999"] {
        assert_eq!(
            submit_url(&format!("yukicoder:{number}"), None),
            Some(format!("https://yukicoder.me/problems/no/{number}/submit"))
        );
    }
    for identity in [
        "yukicoder:0",
        "yukicoder:01",
        "yukicoder:10000000",
        "yukicoder:1-a",
    ] {
        assert!(submit_url(identity, None).is_none());
    }
}

#[test]
fn laptrinhonline_submit_urls_validate_codes() {
    for code in ["a", "0", "12345", "abcdefghijklmnopqrst"] {
        assert_eq!(
            submit_url(&format!("laptrinhonline:{code}"), None),
            Some(format!("https://laptrinhonline.club/problem/{code}/submit"))
        );
    }
    for identity in [
        "laptrinhonline:",
        "laptrinhonline:Upper",
        "laptrinhonline:a-b",
        "laptrinhonline:a_b",
        "laptrinhonline:abcdefghijklmnopqrstu",
    ] {
        assert_eq!(submit_url(identity, None), None);
    }
}

#[test]
fn dmoj_submit_urls_validate_codes() {
    for code in ["a", "0", "ccc24s1", "abcdefghijklmnopqrst"] {
        assert_eq!(
            submit_url(&format!("dmoj:{code}"), None),
            Some(format!("https://dmoj.ca/problem/{code}/submit"))
        );
    }
    for identity in [
        "dmoj:",
        "dmoj:Upper",
        "dmoj:a-b",
        "dmoj:a_b",
        "dmoj:abcdefghijklmnopqrstu",
    ] {
        assert_eq!(submit_url(identity, None), None);
    }
}

#[test]
fn timus_submit_urls_validate_archive_numbers() {
    for number in ["1000", "9999"] {
        assert_eq!(
            submit_url(&format!("timus:{number}"), None),
            Some(format!(
                "https://acm.timus.ru/submit.aspx?space=1&num={number}"
            ))
        );
    }
    for identity in [
        "timus:",
        "timus:999",
        "timus:10000",
        "timus:0100",
        "timus:+1000",
    ] {
        assert!(submit_url(identity, None).is_none());
    }
}

#[test]
fn projecteuler_submit_url_is_the_canonical_problem() {
    for number in ["1", "9999"] {
        assert_eq!(
            submit_url(&format!("projecteuler:{number}"), None),
            Some(format!("https://projecteuler.net/problem={number}"))
        );
    }
    for number in ["", "0", "01", "10000", "+1"] {
        assert_eq!(submit_url(&format!("projecteuler:{number}"), None), None);
    }
}

#[test]
fn qoj_submit_uses_the_canonical_problem_page() {
    for n in ["1", "9999999"] {
        assert_eq!(
            submit_url(&format!("qoj:{n}"), None),
            Some(format!("https://qoj.ac/problem/{n}"))
        );
    }
    for n in ["0", "01", "12345678", ""] {
        assert_eq!(submit_url(&format!("qoj:{n}"), None), None);
    }
}

#[test]
fn uoj_submit_uses_the_canonical_problem_page() {
    for n in ["1", "9999999"] {
        assert_eq!(
            submit_url(&format!("uoj:{n}"), None),
            Some(format!("https://uoj.ac/problem/{n}"))
        );
    }
    for n in ["0", "01", "12345678", ""] {
        assert_eq!(submit_url(&format!("uoj:{n}"), None), None);
    }
}

#[test]
fn loj_submit_uses_the_submit_page() {
    for n in ["1", "9999999"] {
        assert_eq!(
            submit_url(&format!("loj:{n}"), None),
            Some(format!("https://loj.ac/p/{n}/submit"))
        );
    }
    for n in ["0", "01", "12345678", "1a"] {
        assert_eq!(submit_url(&format!("loj:{n}"), None), None);
    }
}

#[test]
fn usaco_has_no_submit_url() {
    for identity in ["usaco:1", "usaco:1444", "usaco:999999", "usaco:0"] {
        assert_eq!(submit_url(identity, None), None);
        assert_eq!(
            submit_url(
                identity,
                Some("https://usaco.org/index.php?page=viewproblem2&cpid=1444")
            ),
            None
        );
        assert_eq!(
            submit_url(
                identity,
                Some("https://atcoder.jp/contests/abc001/tasks/1444")
            ),
            None
        );
    }
}

#[test]
fn luogu_submit_preserves_case_and_mirrored_identity() {
    for pid in ["P1001", "CF1A", "B2001", "AT_abc300_a", "SP1", "UVA100"] {
        assert_eq!(
            submit_url(&format!("luogu:{pid}"), None),
            Some(format!("https://www.luogu.com.cn/problem/{pid}#submit"))
        );
    }
    for pid in ["", "P", "p1001", "P-1", "1A", "Pé"] {
        assert_eq!(submit_url(&format!("luogu:{pid}"), None), None);
    }
}

#[test]
fn szkopul_has_no_submit_url() {
    assert_eq!(submit_url("szkopul:18l", None), None);
    assert_eq!(
        submit_url(
            "szkopul:18l",
            Some("https://szkopul.edu.pl/problemset/problem/18l/site/?key=statement")
        ),
        None
    );
}

#[test]
fn ucup_submit_uses_the_stored_contest_problem_url() {
    let url = "https://contest.ucup.ac/contest/4937/problem/28900";
    assert_eq!(submit_url("ucup:28900", Some(url)), Some(url.into()));
    assert_eq!(submit_url("ucup:28900", None), None);
    for url in [
        "https://contest.ucup.ac/contest/4937/problem/28901",
        "https://qoj.ac/problem/28900",
        "https://contest.ucup.ac/contest/4937",
        "https://contest.ucup.ac/contest/0/problem/28900",
    ] {
        assert_eq!(submit_url("ucup:28900", Some(url)), None);
    }
}

#[test]
fn boj_submit_url_validates_identity() {
    assert_eq!(
        submit_url("boj:1000", None).as_deref(),
        Some("https://acmicpc.net/submit/1000")
    );
    for identity in ["boj:0", "boj:01", "boj:1000000"] {
        assert_eq!(submit_url(identity, None), None);
    }
}

#[test]
fn spoj_submit_url_validates_uppercase_code() {
    assert_eq!(
        submit_url("spoj:TEST", None).as_deref(),
        Some("https://www.spoj.com/submit/TEST/")
    );
    for identity in ["spoj:test", "spoj:", "spoj:TOOLONG99", "spoj:A-B"] {
        assert_eq!(submit_url(identity, None), None);
    }
}

#[test]
fn eolymp_submit_is_the_canonical_problem_url() {
    for n in ["1", "73", "9999999"] {
        assert_eq!(
            submit_url(&format!("eolymp:{n}"), None),
            Some(format!("https://eolymp.com/problems/{n}"))
        );
    }
    for n in ["0", "073", "10000000", "-1", ""] {
        assert_eq!(submit_url(&format!("eolymp:{n}"), None), None);
    }
}

#[test]
fn ojuz_submit_preserves_validated_case_sensitive_identity() {
    for id in ["APIO14_palindrome", "IOI11_ricehub", "_", &"x".repeat(64)] {
        assert_eq!(
            submit_url(&format!("ojuz:{id}"), None),
            Some(format!("https://oj.uz/problem/submit/{id}"))
        );
    }
    for id in ["", "a-b", &"x".repeat(65)] {
        assert_eq!(submit_url(&format!("ojuz:{id}"), None), None);
    }
}

#[test]
fn recognised_sites_and_edu_have_no_submit_url() {
    for identity in [
        "hackerrank:c.a",
        "hackerearth:c.a",
        "csacademy:archive.a",
        "hackercup:2025.round-1.a",
        "codejam:0000000000000000.0000000000000000",
        "kickstart:0000000000000000.0000000000000000",
        "hdu:1000",
        "vnoj:a",
        "lightoj:a",
        "uva:1",
        "livearchive:1",
        "codeforces:edu279653-a",
    ] {
        assert!(crate::names::RemoteIdentity::parse(identity).is_ok());
        assert_eq!(
            submit_url(identity, Some("https://example.com")),
            None,
            "{identity}"
        );
    }
}

#[test]
fn c34_submit_urls_validate_existing_identities() {
    for (id, url) in [
        (
            "informatics:1",
            "https://informatics.msk.ru/mod/statements/view.php?chapterid=1",
        ),
        (
            "tioj:1001",
            "https://tioj.ck.tp.edu.tw/problems/1001/submissions/new",
        ),
        (
            "codechef:SUMSTAR",
            "https://www.codechef.com/submit/SUMSTAR",
        ),
        (
            "zerojudge:b321",
            "https://zerojudge.tw/Submit?problemid=b321",
        ),
    ] {
        assert_eq!(submit_url(id, None).as_deref(), Some(url));
    }
    for id in ["tioj:0", "codechef:bad", "zerojudge:123", "informatics:01"] {
        assert_eq!(submit_url(id, None), None);
    }
}

#[test]
fn nzoi_submit_urls_validate_numbers() {
    for number in ["1", "1040", "999999"] {
        assert_eq!(
            submit_url(&format!("nzoi:{number}"), None),
            Some(format!(
                "https://train.nzoi.org.nz/problems/{number}/submit"
            ))
        );
    }
    for identity in [
        "nzoi:",
        "nzoi:0",
        "nzoi:01040",
        "nzoi:1000000",
        "nzoi:+1040",
    ] {
        assert!(submit_url(identity, None).is_none());
    }
}

#[test]
fn acmp_submit_url_preserves_query_identity() {
    assert_eq!(
        submit_url("acmp:42", None).as_deref(),
        Some("https://acmp.ru/index.asp?main=send&id_task=42")
    );
    for identity in ["acmp:0", "acmp:01", "acmp:100000", "acmp:"] {
        assert!(submit_url(identity, None).is_none());
    }
}

#[test]
fn poj_submit_urls_are_display_only_and_validate_numbers() {
    for number in ["1000", "99999"] {
        assert_eq!(
            submit_url(&format!("poj:{number}"), None),
            Some(format!("http://poj.org/submit?problem_id={number}"))
        );
    }
    for identity in ["poj:", "poj:999", "poj:100000", "poj:01000", "poj:+1000"] {
        assert!(submit_url(identity, None).is_none());
    }
}

#[test]
fn ntucpc_submit_uses_the_global_problem_number() {
    for number in ["1", "999999"] {
        assert_eq!(
            submit_url(&format!("ntucpc:{number}"), None),
            Some(format!(
                "https://oj.ntucpc.org/problems/{number}/submissions/new"
            ))
        );
    }
    for number in ["0", "01", "1000000", "1a"] {
        assert!(submit_url(&format!("ntucpc:{number}"), None).is_none());
    }
}

#[test]
fn infoarena_submit_is_the_problem_page_and_validates_the_slug() {
    for slug in ["suma", "nave_interdimensionale", &"a".repeat(54)] {
        assert_eq!(
            submit_url(&format!("infoarena:{slug}"), None),
            Some(format!("https://infoarena.ro/problema/{slug}"))
        );
    }
    for slug in ["", "Suma", "_suma", "a/b", &"a".repeat(55)] {
        assert!(submit_url(&format!("infoarena:{slug}"), None).is_none());
    }
}

#[test]
fn aceptaelreto_submit_displays_the_send_form_and_validates_the_native() {
    for native in ["100", "999999"] {
        assert_eq!(
            submit_url(&format!("aceptaelreto:{native}"), None),
            Some(format!(
                "https://aceptaelreto.com/problem/send.php?id={native}"
            ))
        );
    }
    for native in ["99", "0100", "1000000", "1a0"] {
        assert!(submit_url(&format!("aceptaelreto:{native}"), None).is_none());
    }
}

#[test]
fn ecnu_submit_validates_the_number_and_only_displays_the_url() {
    for number in ["1", "1000", "999999"] {
        assert_eq!(
            submit_url(&format!("ecnu:{number}"), None),
            Some(format!("https://acm.ecnu.edu.cn/problem/{number}/submit/"))
        );
    }
    for number in ["0", "01", "1000000", "list", "1/submit"] {
        assert!(submit_url(&format!("ecnu:{number}"), None).is_none());
    }
}

#[test]
fn nthu_submit_is_display_only_and_validates_sparse_numbers() {
    for number in ["1", "999999"] {
        assert_eq!(
            submit_url(&format!("nthu:{number}"), None),
            Some(format!("https://acm.cs.nthu.edu.tw/users/submit/{number}"))
        );
    }
    for number in ["", "0", "01", "1000000", "1a"] {
        assert!(submit_url(&format!("nthu:{number}"), None).is_none());
    }
}

#[test]
fn dotcpp_has_no_established_submit_form() {
    assert!(submit_url("dotcpp:1000", None).is_none());
    assert!(
        submit_url(
            "dotcpp:1000",
            Some("https://www.dotcpp.com/oj/problem1000.html")
        )
        .is_none()
    );
}

#[test]
fn husc_submit_urls_validate_codes() {
    for code in ["a", "0", "12345", "abcdefghijklmnopqrst"] {
        assert_eq!(
            submit_url(&format!("husc:{code}"), None),
            Some(format!("https://coder.husc.edu.vn/problem/{code}/submit"))
        );
    }
    for identity in [
        "husc:",
        "husc:Upper",
        "husc:a-b",
        "husc:a_b",
        "husc:abcdefghijklmnopqrstu",
    ] {
        assert_eq!(submit_url(identity, None), None);
    }
}

#[test]
fn algotester_submit_url_is_the_canonical_problem_page() {
    for native in ["1", "40500", "9999999"] {
        assert_eq!(
            submit_url(&format!("algotester:{native}"), None),
            Some(format!(
                "https://algotester.com/en/ArchiveProblem/DisplayWithFile/{native}"
            ))
        );
    }
    for native in ["", "0", "01", "10000000", "1a"] {
        assert_eq!(submit_url(&format!("algotester:{native}"), None), None);
    }
}

#[test]
fn hackerearth_submit_displays_the_validated_canonical_url() {
    for k in ["algorithm", "approximate"] {
        let url = format!("https://www.hackerearth.com/problem/{k}/a/");
        assert_eq!(submit_url("hackerearth:a", Some(&url)), Some(url));
        let practice =
            format!("https://hackerearth.com/practice/category/topic/practice-problems/{k}/a/");
        assert_eq!(
            submit_url("hackerearth:a", Some(&practice)),
            Some(format!("https://www.hackerearth.com/problem/{k}/a/"))
        );
    }
    for url in [
        None,
        Some("https://other.host/problem/algorithm/a/"),
        Some("https://www.hackerearth.com/problem/algorithm/b/"),
    ] {
        assert_eq!(submit_url("hackerearth:a", url), None);
    }
    assert_eq!(
        submit_url(
            "hackerearth:c.a",
            Some("https://www.hackerearth.com/challenges/competitive/c/algorithm/a/")
        ),
        None
    );
}

#[test]
fn quera_submit_displays_canonical_problem_url() {
    assert_eq!(
        submit_url("quera:368743", None).as_deref(),
        Some("https://quera.org/problemset/368743")
    );
    for native in ["0", "01", "1000000000", "-1", "۱"] {
        assert_eq!(submit_url(&format!("quera:{native}"), None), None);
    }
}

#[test]
fn koistudy_displays_the_canonical_problem_url() {
    assert_eq!(
        submit_url("koistudy:1", None).as_deref(),
        Some("https://koistudy.net/prob_page?NO=1")
    );
    assert!(submit_url("koistudy:01", None).is_none());
}

#[test]
fn jutge_submit_displays_the_recorded_translation() {
    assert_eq!(
        submit_url("jutge:P10047", None).as_deref(),
        Some("https://jutge.org/problems/P10047_en")
    );
    assert_eq!(
        submit_url(
            "jutge:P10047",
            Some("http://www.jutge.org/problems/P10047_ca/")
        )
        .as_deref(),
        Some("https://jutge.org/problems/P10047_ca")
    );
    for url in [
        "https://jutge.org/problems/P10051_ca",
        "https://jutge.org/problems/P10047_en/pdf",
        "https://other.invalid/",
    ] {
        assert!(submit_url("jutge:P10047", Some(url)).is_none());
    }
    for id in [
        "jutge:G10047",
        "jutge:X10047",
        "jutge:P10047_ca",
        "jutge:p10047",
    ] {
        assert!(submit_url(id, None).is_none());
    }
}

#[test]
fn hackerrank_submit_is_canonical_practice_url() {
    assert_eq!(
        submit_url("hackerrank:a-b", None).as_deref(),
        Some("https://www.hackerrank.com/challenges/a-b/problem")
    );
    assert_eq!(submit_url("hackerrank:c.a-b", None), None);
}
#[test]
fn toph_submit_displays_the_canonical_problem_url() {
    assert_eq!(
        submit_url("toph:synthetic-edge", None).as_deref(),
        Some("https://toph.co/p/synthetic-edge")
    );
    for identity in ["toph:", "toph:A", "toph:a--b", "toph:a_b"] {
        assert!(submit_url(identity, None).is_none());
    }
}

#[test]
fn mcpt_submit_urls_validate_exact_code_grammar() {
    for code in ["0".to_owned(), "sum1".to_owned(), "z".repeat(32)] {
        assert_eq!(
            submit_url(&format!("mcpt:{code}"), None),
            Some(format!("https://mcpt.ca/problem/{code}/submit"))
        );
    }
    for native in [
        "".to_owned(),
        "Upper".to_owned(),
        "a-b".to_owned(),
        "a_b".to_owned(),
        "é".to_owned(),
        "a".repeat(33),
    ] {
        assert_eq!(submit_url(&format!("mcpt:{native}"), None), None);
    }
}

#[test]
fn matcom_submit_uses_only_the_validated_id() {
    for id in ["1", "9999999"] {
        assert_eq!(
            submit_url(&format!("matcom:{id}"), None),
            Some(format!("https://matcomgrader.com/submit/{id}/"))
        );
    }
    for id in ["", "0", "01", "10000000", "1a"] {
        assert_eq!(submit_url(&format!("matcom:{id}"), None), None);
    }
}
