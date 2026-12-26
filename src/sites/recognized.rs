//! Stable URL recognition and identities, including sites without parsers.
//! This module is pure; no_parser selects problems refused before HTTP.
use super::adapter::{ProblemRef, Resolved, fail};
use crate::{
    http::Failure,
    names::{IdentityError, NameError, RemoteIdentity},
};
use reqwest::Url;

pub(crate) fn no_parser(identity: &RemoteIdentity) -> bool {
    matches!(
        identity.site().as_str(),
        "csacademy"
            | "hackercup"
            | "codejam"
            | "kickstart"
            | "hdu"
            | "vnoj"
            | "lightoj"
            | "uva"
            | "livearchive"
    ) || (matches!(identity.site().as_str(), "hackerearth" | "hackerrank")
        && identity.native().contains('.'))
        || (identity.site().as_str() == "codeforces" && identity.native().starts_with("edu"))
}

fn problem(site: &str, native: &str, url: String) -> Result<Resolved, Failure> {
    let identity = RemoteIdentity::parse(&format!("{site}:{native}")).map_err(|e| {
        fail(
            "unsupported",
            if matches!(e, IdentityError::InvalidNative(NameError::TooLong { .. })) {
                "identity_too_long"
            } else {
                "url"
            },
        )
    })?;
    Ok(Resolved::Problem(ProblemRef {
        identity,
        url,
        contest: None,
    }))
}

// Only named parameters participate in recognition. Duplicate identity parameters
// are refused, even when the values agree; unrelated parameters are ignored.
fn parameter(url: &Url, name: &str) -> Result<String, Failure> {
    let mut values = url
        .query_pairs()
        .filter(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned());
    let value = values.next().ok_or_else(|| fail("unsupported", "url"))?;
    if values.next().is_some() {
        return Err(fail("unsupported", "url"));
    }
    Ok(value)
}
fn carries(url: &Url, name: &str) -> bool {
    url.query_pairs().any(|(key, _)| key == name)
}
fn language(s: &str) -> bool {
    s.len() == 2 && s.bytes().all(|b| b.is_ascii_lowercase())
}
fn codechef_contest(c: &str) -> bool {
    (2..=30).contains(&c.len())
        && c.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        && c.bytes().any(|b| b.is_ascii_digit())
}

pub(crate) fn resolve(url: &Url) -> Option<Result<Resolved, Failure>> {
    let site = match url.host_str()? {
        "codechef.com" | "www.codechef.com" => "codechef",
        "hackerrank.com" | "www.hackerrank.com" => "hackerrank",
        "hackerearth.com" | "www.hackerearth.com" => "hackerearth",
        "csacademy.com" => "csacademy",
        "facebook.com" | "www.facebook.com" => "hackercup",
        "codingcompetitions.withgoogle.com" => match url.path().split('/').nth(1) {
            Some("codejam") => "codejam",
            Some("kickstart") => "kickstart",
            _ => return Some(Err(fail("unsupported", "url"))),
        },
        "acm.hdu.edu.cn" => "hdu",
        "oj.vnoi.info" => "vnoj",
        "tioj.ck.tp.edu.tw" => "tioj",
        "zerojudge.tw" => "zerojudge",
        "acmp.ru" | "www.acmp.ru" => "acmp",
        "informatics.msk.ru" => "informatics",
        "algotester.com" => "algotester",
        "lightoj.com" => "lightoj",
        "onlinejudge.org" | "uva.onlinejudge.org" => "uva",
        "icpcarchive.ecs.baylor.edu" | "livearchive.onlinejudge.org" => "livearchive",
        _ => return None,
    };
    Some(resolve_site(url, site))
}

fn resolve_site(url: &Url, site: &str) -> Result<Resolved, Failure> {
    let path = url.path().strip_suffix('/').unwrap_or(url.path());
    let parts: Vec<_> = path.split('/').collect();
    let parts = parts.as_slice();
    if parts.iter().skip(1).any(|p| p.is_empty()) {
        return Err(fail("unsupported", "url"));
    }
    let contest = || Err(fail("unsupported", "contest_no_parser"));
    let bad = || Err(fail("unsupported", "url"));
    match (site, parts) {
        ("codechef", ["", "problems", code] | ["", _, "problems", code]) => {
            let code = code.to_ascii_uppercase();
            problem(
                site,
                &code,
                format!("https://www.codechef.com/problems/{code}"),
            )
        }
        ("codechef", ["", c] | ["", c, "problems"]) if codechef_contest(c) => contest(),
        ("hackerrank", ["", "challenges", slug] | ["", "challenges", slug, "problem"]) => {
            if slug.contains('.') {
                return bad();
            }
            problem(
                site,
                slug,
                format!("https://www.hackerrank.com/challenges/{slug}/problem"),
            )
        }
        (
            "hackerrank",
            ["", "contests", c, "challenges", slug]
            | ["", "contests", c, "challenges", slug, "problem"],
        ) => {
            if *c == "master" {
                if slug.contains('.') {
                    return bad();
                }
                problem(
                    site,
                    slug,
                    format!("https://www.hackerrank.com/challenges/{slug}/problem"),
                )
            } else {
                problem(
                    site,
                    &format!("{c}.{slug}"),
                    format!("https://www.hackerrank.com/contests/{c}/challenges/{slug}/problem"),
                )
            }
        }
        ("hackerrank", ["", "contests", _] | ["", "contests", _, "challenges"]) => contest(),
        ("hackerearth", ["", "problem", k, slug])
        | ("hackerearth", ["", "practice", _, .., "practice-problems", k, slug]) => {
            if slug.contains('.') || !matches!(*k, "algorithm" | "approximate") {
                return bad();
            }
            problem(
                site,
                slug,
                format!("https://www.hackerearth.com/problem/{k}/{slug}/"),
            )
        }
        ("hackerearth", ["", "challenges", kind, c, k, slug]) => {
            if kind.is_empty() || !matches!(*k, "algorithm" | "approximate") {
                return bad();
            }
            problem(
                site,
                &format!("{c}.{slug}"),
                format!("https://www.hackerearth.com/challenges/{kind}/{c}/{k}/{slug}/"),
            )
        }
        ("hackerearth", ["", "challenges", _, _] | ["", "challenge", _, .., "problems"]) => {
            contest()
        }
        (
            "csacademy",
            ["", "contest", c, "task", t]
            | [
                "",
                "contest",
                c,
                "task",
                t,
                "statement" | "solution" | "discussion" | "statistics" | "submissions",
            ],
        ) => problem(
            site,
            &format!("{c}.{t}"),
            format!("https://csacademy.com/contest/{c}/task/{t}/"),
        ),
        ("csacademy", ["", "contest", _]) => contest(),
        (
            "hackercup",
            [
                "",
                "codingcompetitions",
                "hacker-cup",
                year,
                round,
                "problems",
                letter,
            ],
        ) => problem(
            site,
            &format!("{year}.{round}.{}", letter.to_ascii_lowercase()),
            format!(
                "https://www.facebook.com/codingcompetitions/hacker-cup/{year}/{round}/problems/{letter}"
            ),
        ),
        (
            "hackercup",
            ["", "codingcompetitions", "hacker-cup"]
            | ["", "codingcompetitions", "hacker-cup", _]
            | ["", "codingcompetitions", "hacker-cup", _, _],
        ) => contest(),
        ("codejam" | "kickstart", ["", _, "round", r, p]) => {
            let r = r.to_ascii_lowercase();
            let p = p.to_ascii_lowercase();
            problem(
                site,
                &format!("{r}.{p}"),
                format!("https://codingcompetitions.withgoogle.com/{site}/round/{r}/{p}"),
            )
        }
        ("codejam" | "kickstart", ["", _] | ["", _, "archive"] | ["", _, "round", _]) => contest(),
        ("hdu", ["", "showproblem.php"]) => {
            let n = parameter(url, "pid")?;
            problem(
                site,
                &n,
                format!("https://acm.hdu.edu.cn/showproblem.php?pid={n}"),
            )
        }
        (
            "hdu",
            [
                "",
                "contests",
                "contest_showproblem.php" | "contest_show.php",
            ]
            | ["", "contest", "problem" | "problems"],
        ) => contest(),
        ("vnoj", ["", "problem", n]) => {
            problem(site, n, format!("https://oj.vnoi.info/problem/{n}"))
        }
        ("tioj", ["", "problems", n]) => {
            problem(site, n, format!("https://tioj.ck.tp.edu.tw/problems/{n}"))
        }
        ("vnoj" | "lightoj", ["", "contest", _, ..]) | ("tioj", ["", "contests", _, ..]) => {
            contest()
        }
        ("zerojudge", ["", "ShowContest"]) => contest(),
        ("zerojudge", ["", "ShowProblem"]) if carries(url, "contestid") => contest(),
        ("zerojudge", ["", "ShowProblem"]) => {
            let n = parameter(url, "problemid")?.to_ascii_lowercase();
            problem(
                site,
                &n,
                format!("https://zerojudge.tw/ShowProblem?problemid={n}"),
            )
        }
        ("acmp", [""] | ["", "index.asp"]) => {
            if parameter(url, "main")? != "task" {
                return bad();
            }
            let n = parameter(url, "id_task")?;
            problem(
                site,
                &n,
                format!("https://acmp.ru/index.asp?main=task&id_task={n}"),
            )
        }
        ("informatics", ["", "mod", "statements", "view.php" | "view3.php"]) => {
            let n = parameter(url, "chapterid")?;
            problem(
                site,
                &n,
                format!("https://informatics.msk.ru/mod/statements/view.php?chapterid={n}"),
            )
        }
        (
            "algotester",
            [
                "",
                "ArchiveProblem",
                "DisplayWithFile" | "DisplayWithEditor",
                n,
            ],
        ) => problem(
            site,
            n,
            format!("https://algotester.com/en/ArchiveProblem/DisplayWithFile/{n}"),
        ),
        (
            "algotester",
            [
                "",
                lang,
                "ArchiveProblem",
                "DisplayWithFile" | "DisplayWithEditor",
                n,
            ],
        ) if language(lang) => problem(
            site,
            n,
            format!("https://algotester.com/en/ArchiveProblem/DisplayWithFile/{n}"),
        ),
        ("algotester", ["", lang, "Contest" | "ContestProblem", ..]) if language(lang) => contest(),
        ("lightoj", ["", "problem", slug]) => {
            problem(site, slug, format!("https://lightoj.com/problem/{slug}"))
        }
        ("uva" | "livearchive", ["", "index.php"]) => match parameter(url, "page")?.as_str() {
            "show_contest" => contest(),
            "show_problem" => {
                let n = parameter(url, "problem")?;
                let host = if site == "uva" {
                    "onlinejudge.org"
                } else {
                    "icpcarchive.ecs.baylor.edu"
                };
                problem(
                    site,
                    &n,
                    format!(
                        "https://{host}/index.php?option=com_onlinejudge&Itemid=8&page=show_problem&problem={n}"
                    ),
                )
            }
            _ => bad(),
        },
        _ => bad(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(input: &str, identity: &str, canonical: &str) {
        let Resolved::Problem(p) = super::super::resolve(input).unwrap() else {
            panic!("expected problem: {input}");
        };
        assert_eq!(p.identity.to_string(), identity, "{input}");
        assert_eq!(p.url, canonical, "{input}");
        assert!(p.contest.is_none());
        assert_eq!(
            no_parser(&p.identity),
            (matches!(p.identity.site().as_str(), "hackerearth" | "hackerrank")
                && p.identity.native().contains('.'))
                || !matches!(
                    p.identity.site().as_str(),
                    "tioj"
                        | "ntucpc"
                        | "nthu"
                        | "nzoi"
                        | "toph"
                        | "matcom"
                        | "codechef"
                        | "zerojudge"
                        | "informatics"
                        | "acmp"
                        | "poj"
                        | "hackerrank"
                        | "hackerearth"
                        | "infoarena"
                        | "dotcpp"
                        | "koistudy"
                        | "ecnu"
                        | "aceptaelreto"
                        | "jutge"
                        | "husc"
                        | "algotester"
                )
        );
    }
    fn refused(input: &str, reason: &str) {
        let failure = super::super::resolve(input).unwrap_err();
        assert_eq!(
            (failure.class, failure.reason),
            ("unsupported", reason),
            "{input}"
        );
    }

    #[test]
    fn jutge_languages_share_identity_and_only_classic_problem_paths_resolve() {
        for host in ["jutge.org", "www.jutge.org"] {
            for scheme in ["http", "https"] {
                for lang in ["en", "ca", "es", "fr", "de", "nl"] {
                    check(
                        &format!("{scheme}://{host}/problems/P10047_{lang}/?ignored=1#samples"),
                        "jutge:P10047",
                        &format!("https://jutge.org/problems/P10047_{lang}"),
                    );
                }
            }
        }
        check(
            "jutge:P10047",
            "jutge:P10047",
            "https://jutge.org/problems/P10047_en",
        );
        for family in ["G", "X", "Z"] {
            refused(
                &format!("https://jutge.org/problems/{family}10047_en"),
                "kind",
            );
        }
        for path in [
            "/problems/P10047_en/pdf",
            "/problems/P10047_en/zip",
            "/problems/P10047_en/other",
            "/problems/P10047_en//",
            "/problems/P10047",
            "/problems/P10047_it",
            "/problems/P10047_EN",
            "/problems/P1047_en",
            "/problems/P100047_en",
            "/",
        ] {
            refused(&format!("https://jutge.org{path}"), "url");
        }
        for path in ["/competitions", "/competitions/synthetic/problems"] {
            refused(&format!("https://jutge.org{path}"), "contest_no_parser");
        }
        refused("https://other.jutge.org/problems/P10047_en", "url");
        refused("jutge:P10047_ca", "url");
    }

    #[test]
    fn koistudy_rejects_nonproblem_paths_and_ambiguous_numbers() {
        for path in [
            "/",
            "/prob_page",
            "/prob_page?no=1",
            "/prob_page?NO=1&NO=2",
            "/prob_page?NO=1&NO=1",
            "/prob_page?NO=",
            "/prob_page?NO=0",
            "/prob_page?NO=01",
            "/prob_page?NO=10000000",
            "/prob_page/?NO=1",
            "/comp/1",
            "/competition",
            "/ksc2026",
            "/problems",
            "/probCollection/1",
            "/other?NO=1",
        ] {
            refused(&format!("https://koistudy.net{path}"), "url");
        }
        refused("https://other.koistudy.net/prob_page?NO=1", "url");
    }

    #[test]
    fn husc_problem_forms_and_unsupported_paths() {
        for scheme in ["http", "https"] {
            for code in ["a", "0", "free002", "abcdefghijklmnopqrst"] {
                check(
                    &format!("{scheme}://coder.husc.edu.vn/problem/{code}/?locale=en#statement"),
                    &format!("husc:{code}"),
                    &format!("https://coder.husc.edu.vn/problem/{code}"),
                );
            }
        }
        for path in [
            "/problem/A",
            "/problem/a-b",
            "/problem/abcdefghijklmnopqrstu",
            "/problem/a/pdf",
            "/problem/a/pdfdata/statements.pdf",
            "/pdfdata/a",
            "/problem/a/submit",
            "/submit",
            "/problems",
            "/user/a",
            "/api/problem/list",
        ] {
            refused(&format!("https://coder.husc.edu.vn{path}"), "url");
        }
        for path in ["/contest/key", "/contest/key/ranking/"] {
            refused(
                &format!("https://coder.husc.edu.vn{path}"),
                "contest_no_parser",
            );
        }
        refused("https://www.coder.husc.edu.vn/problem/a", "url");
    }

    #[test]
    fn problem_forms_hosts_and_normalization() {
        // Each row is exercised on both schemes, each host alias, an optional
        // trailing slash, and ignored parameters before and after the id query.
        let rows: &[(&[&str], &str, &str, &str)] = &[
            (
                &["codechef.com", "www.codechef.com"],
                "/problems/flow001",
                "codechef:FLOW001",
                "https://www.codechef.com/problems/FLOW001",
            ),
            (
                &["codechef.com", "www.codechef.com"],
                "/START150/problems/FLOW001",
                "codechef:FLOW001",
                "https://www.codechef.com/problems/FLOW001",
            ),
            (
                &["codechef.com", "www.codechef.com"],
                "/en/problems/FLOW001",
                "codechef:FLOW001",
                "https://www.codechef.com/problems/FLOW001",
            ),
            (
                &["hackerrank.com", "www.hackerrank.com"],
                "/challenges/a-b",
                "hackerrank:a-b",
                "https://www.hackerrank.com/challenges/a-b/problem",
            ),
            (
                &["hackerrank.com", "www.hackerrank.com"],
                "/challenges/a-b/problem",
                "hackerrank:a-b",
                "https://www.hackerrank.com/challenges/a-b/problem",
            ),
            (
                &["hackerrank.com", "www.hackerrank.com"],
                "/contests/c-d/challenges/a-b",
                "hackerrank:c-d.a-b",
                "https://www.hackerrank.com/contests/c-d/challenges/a-b/problem",
            ),
            (
                &["hackerrank.com", "www.hackerrank.com"],
                "/contests/c-d/challenges/a-b/problem",
                "hackerrank:c-d.a-b",
                "https://www.hackerrank.com/contests/c-d/challenges/a-b/problem",
            ),
            (
                &["hackerrank.com", "www.hackerrank.com"],
                "/contests/master/challenges/a-b",
                "hackerrank:a-b",
                "https://www.hackerrank.com/challenges/a-b/problem",
            ),
            (
                &["hackerrank.com", "www.hackerrank.com"],
                "/contests/master/challenges/a-b/problem",
                "hackerrank:a-b",
                "https://www.hackerrank.com/challenges/a-b/problem",
            ),
            (
                &["hackerearth.com", "www.hackerearth.com"],
                "/practice/algorithms/sorting/practice-problems/algorithm/a-b",
                "hackerearth:a-b",
                "https://www.hackerearth.com/problem/algorithm/a-b/",
            ),
            (
                &["hackerearth.com", "www.hackerearth.com"],
                "/practice/algorithms/practice-problems/approximate/a-b",
                "hackerearth:a-b",
                "https://www.hackerearth.com/problem/approximate/a-b/",
            ),
            (
                &["hackerearth.com", "www.hackerearth.com"],
                "/problem/algorithm/a-b",
                "hackerearth:a-b",
                "https://www.hackerearth.com/problem/algorithm/a-b/",
            ),
            (
                &["hackerearth.com", "www.hackerearth.com"],
                "/problem/approximate/a-b",
                "hackerearth:a-b",
                "https://www.hackerearth.com/problem/approximate/a-b/",
            ),
            (
                &["hackerearth.com", "www.hackerearth.com"],
                "/challenges/competitive/c-d/algorithm/a-b",
                "hackerearth:c-d.a-b",
                "https://www.hackerearth.com/challenges/competitive/c-d/algorithm/a-b/",
            ),
            (
                &["hackerearth.com", "www.hackerearth.com"],
                "/challenges/competitive/c-d/approximate/a-b",
                "hackerearth:c-d.a-b",
                "https://www.hackerearth.com/challenges/competitive/c-d/approximate/a-b/",
            ),
            (
                &["csacademy.com"],
                "/contest/archive/task/A_b-1",
                "csacademy:archive.A_b-1",
                "https://csacademy.com/contest/archive/task/A_b-1/",
            ),
            (
                &["facebook.com", "www.facebook.com"],
                "/codingcompetitions/hacker-cup/2025/round-1/problems/A1",
                "hackercup:2025.round-1.a1",
                "https://www.facebook.com/codingcompetitions/hacker-cup/2025/round-1/problems/A1",
            ),
            (
                &["codingcompetitions.withgoogle.com"],
                "/codejam/round/00000000000000AB/00000000000000CD",
                "codejam:00000000000000ab.00000000000000cd",
                "https://codingcompetitions.withgoogle.com/codejam/round/00000000000000ab/00000000000000cd",
            ),
            (
                &["codingcompetitions.withgoogle.com"],
                "/kickstart/round/00000000000000ab/00000000000000cd",
                "kickstart:00000000000000ab.00000000000000cd",
                "https://codingcompetitions.withgoogle.com/kickstart/round/00000000000000ab/00000000000000cd",
            ),
            (
                &["acm.hdu.edu.cn"],
                "/showproblem.php?pid=1000",
                "hdu:1000",
                "https://acm.hdu.edu.cn/showproblem.php?pid=1000",
            ),
            (
                &["aceptaelreto.com", "www.aceptaelreto.com"],
                "/problem/statement.php?id=100",
                "aceptaelreto:100",
                "https://aceptaelreto.com/problem/statement.php?id=100",
            ),
            (
                &["aceptaelreto.com", "www.aceptaelreto.com"],
                "/pub/problems/v001/00/st/statements/Spanish/index.html",
                "aceptaelreto:100",
                "https://aceptaelreto.com/problem/statement.php?id=100",
            ),
            (
                &["koistudy.net", "www.koistudy.net"],
                "/prob_page?NO=1",
                "koistudy:1",
                "https://koistudy.net/prob_page?NO=1",
            ),
            (
                &["www.dotcpp.com", "dotcpp.com"],
                "/oj/problem1000.html",
                "dotcpp:1000",
                "https://www.dotcpp.com/oj/problem1000.html",
            ),
            (
                &["infoarena.ro", "www.infoarena.ro"],
                "/problema/nave_interdimensionale",
                "infoarena:nave_interdimensionale",
                "https://infoarena.ro/problema/nave_interdimensionale",
            ),
            (
                &["acm.ecnu.edu.cn"],
                "/problem/1",
                "ecnu:1",
                "https://acm.ecnu.edu.cn/problem/1/",
            ),
            (
                &["poj.org", "www.poj.org"],
                "/problem?id=1000",
                "poj:1000",
                "http://poj.org/problem?id=1000",
            ),
            (
                &["oj.vnoi.info"],
                "/problem/a_b1",
                "vnoj:a_b1",
                "https://oj.vnoi.info/problem/a_b1",
            ),
            (
                &["acm.cs.nthu.edu.tw"],
                "/problem/1",
                "nthu:1",
                "https://acm.cs.nthu.edu.tw/problem/1/",
            ),
            (
                &["oj.ntucpc.org"],
                "/problems/1",
                "ntucpc:1",
                "https://oj.ntucpc.org/problems/1",
            ),
            (
                &["oj.ntucpc.org"],
                "/contests/12/problems/1",
                "ntucpc:1",
                "https://oj.ntucpc.org/problems/1",
            ),
            (
                &["tioj.ck.tp.edu.tw"],
                "/problems/1",
                "tioj:1",
                "https://tioj.ck.tp.edu.tw/problems/1",
            ),
            (
                &["toph.co", "www.toph.co"],
                "/p/synthetic-edge.html",
                "toph:synthetic-edge",
                "https://toph.co/p/synthetic-edge",
            ),
            (
                &["matcomgrader.com", "www.matcomgrader.com"],
                "/problem/17/synthetic-edge",
                "matcom:17",
                "https://matcomgrader.com/problem/17/synthetic-edge/",
            ),
            (
                &["train.nzoi.org.nz"],
                "/problems/1040",
                "nzoi:1040",
                "https://train.nzoi.org.nz/problems/1040",
            ),
            (
                &["zerojudge.tw"],
                "/ShowProblem?problemid=A001",
                "zerojudge:a001",
                "https://zerojudge.tw/ShowProblem?problemid=a001",
            ),
            (
                &["acmp.ru", "www.acmp.ru"],
                "/index.asp?main=task&id_task=1",
                "acmp:1",
                "https://acmp.ru/index.asp?main=task&id_task=1",
            ),
            (
                &["acmp.ru", "www.acmp.ru"],
                "/?id_task=1&main=task",
                "acmp:1",
                "https://acmp.ru/index.asp?main=task&id_task=1",
            ),
            (
                &["informatics.msk.ru"],
                "/mod/statements/view.php?id=42&chapterid=1",
                "informatics:1",
                "https://informatics.msk.ru/mod/statements/view.php?chapterid=1",
            ),
            (
                &["informatics.msk.ru"],
                "/mod/statements/view3.php?chapterid=1&id=42",
                "informatics:1",
                "https://informatics.msk.ru/mod/statements/view.php?chapterid=1",
            ),
            (
                &["algotester.com"],
                "/ArchiveProblem/DisplayWithFile/1",
                "algotester:1",
                "https://algotester.com/en/ArchiveProblem/DisplayWithFile/1",
            ),
            (
                &["algotester.com"],
                "/ArchiveProblem/DisplayWithEditor/1",
                "algotester:1",
                "https://algotester.com/en/ArchiveProblem/DisplayWithFile/1",
            ),
            (
                &["algotester.com"],
                "/uk/ArchiveProblem/DisplayWithFile/1",
                "algotester:1",
                "https://algotester.com/en/ArchiveProblem/DisplayWithFile/1",
            ),
            (
                &["algotester.com"],
                "/en/ArchiveProblem/DisplayWithEditor/1",
                "algotester:1",
                "https://algotester.com/en/ArchiveProblem/DisplayWithFile/1",
            ),
            (
                &["lightoj.com"],
                "/problem/a-b",
                "lightoj:a-b",
                "https://lightoj.com/problem/a-b",
            ),
            (
                &["onlinejudge.org", "uva.onlinejudge.org"],
                "/index.php?option=com_onlinejudge&Itemid=8&page=show_problem&problem=100",
                "uva:100",
                "https://onlinejudge.org/index.php?option=com_onlinejudge&Itemid=8&page=show_problem&problem=100",
            ),
            (
                &["icpcarchive.ecs.baylor.edu", "livearchive.onlinejudge.org"],
                "/index.php?problem=100&page=show_problem",
                "livearchive:100",
                "https://icpcarchive.ecs.baylor.edu/index.php?option=com_onlinejudge&Itemid=8&page=show_problem&problem=100",
            ),
        ];
        for &(hosts, form, identity, canonical) in rows {
            let (path, query) = form.split_once('?').unwrap_or((form, ""));
            for host in hosts {
                for scheme in ["http", "https"] {
                    // Root already ends in a slash.
                    for slash in [
                        "",
                        if path == "/"
                            || identity == "poj:1000"
                            || identity == "aceptaelreto:100"
                            || identity == "dotcpp:1000"
                            || identity == "koistudy:1"
                        {
                            ""
                        } else {
                            "/"
                        },
                    ] {
                        check(
                            &format!(
                                "{scheme}://{host}{path}{slash}?ignored=1&{query}&other=2#fragment"
                            ),
                            identity,
                            canonical,
                        );
                    }
                }
            }
        }
        for (url, id, canonical) in [
            (
                "https://acmp.ru/?id_task=42&other=1&main=task",
                "acmp:42",
                "https://acmp.ru/index.asp?main=task&id_task=42",
            ),
            (
                "https://onlinejudge.org/index.php?problem=42&Itemid=7&option=ignored&page=show_problem&Itemid=9",
                "uva:42",
                "https://onlinejudge.org/index.php?option=com_onlinejudge&Itemid=8&page=show_problem&problem=42",
            ),
            (
                "https://informatics.msk.ru/mod/statements/view3.php?id=1&chapterid=42&id=2",
                "informatics:42",
                "https://informatics.msk.ru/mod/statements/view.php?chapterid=42",
            ),
        ] {
            check(url, id, canonical);
        }
        for suffix in [
            "statement",
            "solution",
            "discussion",
            "statistics",
            "submissions",
        ] {
            check(
                &format!("https://csacademy.com/contest/C-1/task/T_2/{suffix}"),
                "csacademy:C-1.T_2",
                "https://csacademy.com/contest/C-1/task/T_2/",
            );
        }
    }

    #[test]
    fn contest_forms_are_refused_during_resolution() {
        for url in [
            "https://codechef.com/START150",
            "https://www.codechef.com/START150/problems/",
            "https://hackerrank.com/contests/week-1",
            "https://hackerrank.com/contests/week-1/challenges",
            "https://hackerearth.com/challenges/competitive/c/",
            "https://hackerearth.com/challenge/competitive/c/problems/",
            "https://csacademy.com/contest/archive/",
            "https://facebook.com/codingcompetitions/hacker-cup/2025/round-1",
            "https://facebook.com/codingcompetitions/hacker-cup/2025",
            "https://facebook.com/codingcompetitions/hacker-cup",
            "https://codingcompetitions.withgoogle.com/codejam/round/00000000000000ab",
            "https://codingcompetitions.withgoogle.com/codejam/archive",
            "https://codingcompetitions.withgoogle.com/codejam",
            "https://codingcompetitions.withgoogle.com/kickstart/round/00000000000000ab",
            "https://codingcompetitions.withgoogle.com/kickstart/archive",
            "https://codingcompetitions.withgoogle.com/kickstart",
            "https://acm.hdu.edu.cn/contests/contest_showproblem.php?pid=1&cid=2",
            "https://acm.hdu.edu.cn/contest/problem?pid=1",
            "https://acm.hdu.edu.cn/contests/contest_show.php?cid=2",
            "https://acm.hdu.edu.cn/contest/problems?pid=1",
            "https://aceptaelreto.com/problem/volumes.php?vol=1",
            "https://aceptaelreto.com/problem/categories.php?cat=1",
            "https://acm.ecnu.edu.cn/contest/1/",
            "https://acm.ecnu.edu.cn/contest/1/problem/A/",
            "https://www.dotcpp.com/contest/42",
            "https://www.dotcpp.com/oj/contest42.html",
            "https://infoarena.ro/concursuri",
            "https://infoarena.ro/runda/olimpiada",
            "https://poj.org/showcontest?contest_id=1",
            "https://poj.org/problem?id=1000&cid=1",
            "https://oj.vnoi.info/contest/c",
            "https://oj.vnoi.info/contest/c/problem/a",
            "https://tioj.ck.tp.edu.tw/contests/1",
            "https://tioj.ck.tp.edu.tw/contests/1/problems/1000",
            "https://train.nzoi.org.nz/contests/176",
            "https://train.nzoi.org.nz/contests/176/",
            "https://train.nzoi.org.nz/contests/176/problems/1532",
            "https://train.nzoi.org.nz/contests/current",
            "https://zerojudge.tw/ShowContest?contestid=1",
            "https://zerojudge.tw/ShowProblem?problemid=a001&contestid=1",
            "https://algotester.com/en/Contest/1",
            "https://algotester.com/uk/ContestProblem/1",
            "https://lightoj.com/contest/c",
            "https://lightoj.com/contest/c/problem/a-b",
            "https://onlinejudge.org/index.php?page=show_contest&contest=1",
            "https://livearchive.onlinejudge.org/index.php?page=show_contest&contest=1",
        ] {
            refused(url, "contest_no_parser");
        }
    }

    #[test]
    fn invalid_forms_and_duplicate_identity_parameters() {
        assert!(
            resolve(&Url::parse("https://codechef.example/problems/FLOW001").unwrap()).is_none()
        );
        for url in [
            "https://codechef.example/problems/FLOW001",
            "https://codechef.com/problems/a-b",
            "https://codechef.com/garbage",
            "https://codechef.com/not-a-contest/problems",
            "https://codechef.com//problems/FLOW001",
            "https://codechef.com/unknown",
            "https://hackerrank.com/challenges/a.b",
            "https://hackerrank.com/contests/master/challenges/a.b",
            "https://hackerearth.com/problem/algorithm/a.b",
            "https://hackerrank.com/contests/a.b/challenges/c",
            "https://hackerearth.com/problem/unknown/a",
            "https://hackerearth.com/practice/practice-problems/algorithm/a",
            "https://hackerearth.com/challenges/competitive/c/unknown/a",
            "https://csacademy.com/contest/a/task/b/unknown",
            "https://csacademy.com/contest/a.b/task/c",
            "https://facebook.com/codingcompetitions/hacker-cup/1999/round-1/problems/A",
            "https://codingcompetitions.withgoogle.com/codejam/round/short/00000000000000ab",
            "https://acm.hdu.edu.cn/showproblem.php",
            "https://acm.hdu.edu.cn/showproblem.php?pid=999",
            "https://aceptaelreto.com/problem/statement.php",
            "https://aceptaelreto.com/problem/statement.php?id=0100",
            "https://aceptaelreto.com/pub/problems/v01/00/st/statements/Spanish/index.html",
            "https://acm.ecnu.edu.cn/problem/list/",
            "https://acm.ecnu.edu.cn/problem/sum/",
            "https://acm.ecnu.edu.cn/problem/0/",
            "https://acm.ecnu.edu.cn/problem/01/",
            "https://acm.ecnu.edu.cn/problem/1000000/",
            "https://www.acm.ecnu.edu.cn/problem/1/",
            "https://www.dotcpp.com/oj/status.html",
            "https://www.dotcpp.com/oj/problem0999.html",
            "https://www.dotcpp.com/oj/problem1000.html/",
            "https://infoarena.ro/arhiva",
            "https://infoarena.ro/problema/_suma",
            "https://infoarena.ro/problema/Suma",
            "https://poj.org/problem?id=0",
            "https://zerojudge.tw/ShowProblem?problemid=1001",
            "https://onlinejudge.org/external/1/100.pdf",
            "https://icpcarchive.ecs.baylor.edu/external/1/100.pdf",
            "https://acmp.ru/index.asp?main=task&id_problem=1",
            "https://acmp.ru/index.asp?id_task=1",
            "https://acmp.ru/?main=tasks&id_task=1",
            "https://algotester.com/EN/ArchiveProblem/DisplayWithFile/1",
            "https://www.lightoj.com/problem/a",
            "https://hackerrank.com/challenges/A",
            "https://hackerearth.com/problem/algorithm/a_b",
            "https://oj.vnoi.info/problem/A",
            "https://tioj.ck.tp.edu.tw/problems/0",
            "https://train.nzoi.org.nz/problems/0",
            "https://train.nzoi.org.nz/problems/01040",
            "https://train.nzoi.org.nz/problems/1000000",
            "https://train.nzoi.org.nz/problems/abc",
            "https://train.nzoi.org.nz/problems",
            "https://train.nzoi.org.nz/problems/",
            "https://train.nzoi.org.nz/problems/1040//",
            "https://train.nzoi.org.nz/problems/1040/submit",
            "https://train.nzoi.org.nz/problems/1040/files",
            "https://train.nzoi.org.nz/contests",
            "https://train.nzoi.org.nz/contests//1",
            "https://train.nzoi.org.nz/accounts/sign_in",
            "https://train.nzoi.org.nz/upcoming",
            "https://train.nzoi.org.nz/past",
            "https://train.nzoi.org.nz/",
            "https://www.train.nzoi.org.nz/problems/1040",
            "https://nzoi.org.nz/problems/1040",
            "https://lightoj.com/problem/A",
            "https://algotester.com/ArchiveProblem/DisplayWithFile/01",
            "https://evil.oj.vnoi.info/problem/a",
        ] {
            refused(url, "url");
        }
        for (base, parameter, value) in [
            ("https://acm.hdu.edu.cn/showproblem.php?", "pid", "1000"),
            ("https://poj.org/problem?", "id", "1000"),
            (
                "https://aceptaelreto.com/problem/statement.php?",
                "id",
                "100",
            ),
            ("https://zerojudge.tw/ShowProblem?", "problemid", "a001"),
            ("https://acmp.ru/?main=task&", "id_task", "1"),
            (
                "https://informatics.msk.ru/mod/statements/view.php?",
                "chapterid",
                "1",
            ),
            (
                "https://onlinejudge.org/index.php?page=show_problem&",
                "problem",
                "1",
            ),
            (
                "https://livearchive.onlinejudge.org/index.php?page=show_problem&",
                "problem",
                "1",
            ),
        ] {
            refused(base, "url");
            refused(
                &format!("{base}{parameter}={value}&{parameter}={value}"),
                "url",
            );
        }
        for url in [
            "https://user@codechef.com/problems/FLOW001",
            "https://codechef.com:8443/problems/FLOW001",
            "ftp://codechef.com/problems/FLOW001",
        ] {
            refused(
                url,
                if url.contains("user@") {
                    "userinfo"
                } else {
                    "url"
                },
            );
        }
    }

    #[test]
    fn derived_key_limit_and_extensions() {
        let contest = "c".repeat(26);
        let slug = "s".repeat(26);
        let url =
            format!("https://www.hackerrank.com/contests/{contest}/challenges/{slug}/problem");
        check(&url, &format!("hackerrank:{contest}.{slug}"), &url);
        let Resolved::Problem(p) = super::super::resolve(&url).unwrap() else {
            unreachable!()
        };
        assert_eq!(p.identity.directory().as_str().len(), 64);
        refused(&format!("{url}s"), "url");
        refused(
            &format!("https://hackerrank.com/contests/{contest}/challenges/{slug}s"),
            "identity_too_long",
        );
        let edu =
            "https://codeforces.com/edu/course/2/lesson/1/1/practice/contest/279653/problem/A";
        check(edu, "codeforces:edu279653-a", edu);
        refused("https://codeforces.com/contest/edu279653/problem/A", "url");
        refused(
            "https://codeforces.com/edu/course/2/lesson/1/1/practice/contest/279653",
            "contest_no_parser",
        );
        refused("https://codeforces.com/edu/course/2", "url");
        for url in [
            "https://open.kattis.com/contests/x/problems/hello",
            "http://nwerc.kattis.com/problems/hello/",
            "https://nwerc.kattis.com/contests/nwerc23/problems/hello?x=1",
        ] {
            let Resolved::Problem(p) = super::super::resolve(url).unwrap() else {
                unreachable!()
            };
            assert_eq!(p.identity.to_string(), "kattis:hello");
            assert_eq!(p.url, "https://open.kattis.com/problems/hello");
            assert!(!no_parser(&p.identity));
        }
        for host in ["open.kattis.com", "nwerc.kattis.com"] {
            for path in ["/contests/nwerc23", "/contests/nwerc23/problems"] {
                refused(&format!("https://{host}{path}"), "contest_no_parser");
            }
        }
        for url in [
            "https://open.kattis.com/contests//problems/hello",
            "https://nwerc.kattis.com/contests//problems",
        ] {
            refused(url, "url");
        }
        for host in [
            "kattis.com",
            "a.b.kattis.com",
            "-bad.kattis.com",
            "kattis.com.example",
        ] {
            refused(&format!("https://{host}/problems/hello"), "url");
        }
    }
    #[test]
    fn native_grammar_boundaries_and_key_round_trips() {
        let rows = [
            (
                "codechef",
                "A".into(),
                "_".repeat(30),
                vec!["a".into(), "A".repeat(31)],
            ),
            (
                "hackerrank",
                "a".into(),
                "a".repeat(53),
                vec!["A".into(), "a".repeat(54), "a.b.c".into(), "a_b".into()],
            ),
            (
                "hackerearth",
                "a".into(),
                "a".repeat(52),
                vec!["a".repeat(53), "A".into(), "a.b.c".into()],
            ),
            (
                "csacademy",
                "a.b".into(),
                format!("{}.Z_1-", "a".repeat(41)),
                vec!["a".into(), format!("{}.b", "a".repeat(42)), "_a.b".into()],
            ),
            (
                "hackercup",
                "2000.a.a".into(),
                format!("2099.{}.z999", "r".repeat(31)),
                vec![
                    "1999.a.a".into(),
                    "2100.a.a".into(),
                    "2025.a.A".into(),
                    "2025.a.abcde".into(),
                    format!("2025.{}.a", "r".repeat(32)),
                ],
            ),
            (
                "codejam",
                format!("{}.{}", "0".repeat(16), "a".repeat(16)),
                format!("{}.{}", "f".repeat(16), "f".repeat(16)),
                vec![
                    format!("{}.{}", "a".repeat(15), "a".repeat(16)),
                    format!("{}.{}", "A".repeat(16), "a".repeat(16)),
                ],
            ),
            (
                "kickstart",
                format!("{}.{}", "0".repeat(16), "a".repeat(16)),
                format!("{}.{}", "f".repeat(16), "f".repeat(16)),
                vec![format!("{}.{}", "a".repeat(16), "g".repeat(16))],
            ),
            (
                "hdu",
                "1000".into(),
                "999999".into(),
                vec!["999".into(), "1000000".into(), "01000".into()],
            ),
            (
                "jutge",
                "P00000".into(),
                "P99999".into(),
                vec![
                    "p10047".into(),
                    "G10047".into(),
                    "X10047".into(),
                    "P10047_en".into(),
                    "P1004".into(),
                    "P100047".into(),
                    "P1a047".into(),
                ],
            ),
            (
                "aceptaelreto",
                "100".into(),
                "999999".into(),
                vec!["99".into(), "1000000".into(), "0100".into(), "0".into()],
            ),
            (
                "koistudy",
                "1".into(),
                "9999999".into(),
                vec!["0".into(), "01".into(), "10000000".into(), "x".into()],
            ),
            (
                "dotcpp",
                "1000".into(),
                "999999".into(),
                vec!["999".into(), "1000000".into(), "01000".into(), "0".into()],
            ),
            (
                "infoarena",
                "0".into(),
                "z".repeat(54),
                vec!["a".repeat(55), "_a".into(), "A".into(), "a.b".into()],
            ),
            (
                "ecnu",
                "1".into(),
                "999999".into(),
                vec!["0".into(), "01".into(), "1000000".into(), "list".into()],
            ),
            (
                "poj",
                "1000".into(),
                "99999".into(),
                vec!["999".into(), "100000".into(), "0".into()],
            ),
            (
                "husc",
                "0".into(),
                "z".repeat(20),
                vec!["a".repeat(21), "A".into(), "a-b".into(), "a_b".into()],
            ),
            (
                "mcpt",
                "0".into(),
                "z".repeat(32),
                vec!["a".repeat(33), "A".into(), "a-b".into(), "a_b".into()],
            ),
            (
                "laptrinhonline",
                "0".into(),
                "z".repeat(20),
                vec!["a".repeat(21), "A".into(), "a-b".into(), "a_b".into()],
            ),
            (
                "vnoj",
                "_".into(),
                "a".repeat(32),
                vec!["a".repeat(33), "A".into(), "a-b".into()],
            ),
            (
                "nthu",
                "1".into(),
                "999999".into(),
                vec!["0".into(), "01".into(), "1000000".into()],
            ),
            (
                "tioj",
                "1".into(),
                "999999".into(),
                vec!["0".into(), "01".into(), "1000000".into()],
            ),
            (
                "matcom",
                "1".into(),
                "9999999".into(),
                vec!["0".into(), "01".into(), "10000000".into(), "1a".into()],
            ),
            (
                "nzoi",
                "1".into(),
                "999999".into(),
                vec!["0".into(), "01".into(), "1000000".into()],
            ),
            (
                "zerojudge",
                "a000".into(),
                "z9999".into(),
                vec!["a00".into(), "a00000".into(), "A001".into(), "1001".into()],
            ),
            (
                "acmp",
                "1".into(),
                "99999".into(),
                vec!["0".into(), "01".into(), "100000".into()],
            ),
            (
                "informatics",
                "1".into(),
                "9999999".into(),
                vec!["0".into(), "01".into(), "10000000".into()],
            ),
            (
                "algotester",
                "1".into(),
                "9999999".into(),
                vec!["0".into(), "01".into(), "10000000".into()],
            ),
            (
                "lightoj",
                "a".into(),
                "a".repeat(56),
                vec!["a".repeat(57), "A".into(), "-a".into()],
            ),
            (
                "uva",
                "1".into(),
                "999999".into(),
                vec!["0".into(), "01".into(), "1000000".into()],
            ),
            (
                "livearchive",
                "1".into(),
                "999999".into(),
                vec!["0".into(), "01".into(), "1000000".into()],
            ),
        ];
        for (site, min, max, invalid) in rows {
            for native in [min, max] {
                let id = RemoteIdentity::parse(&format!("{site}:{native}")).unwrap();
                assert_eq!(
                    no_parser(&id),
                    (matches!(site, "hackerearth" | "hackerrank") && id.native().contains('.'))
                        || !matches!(
                            site,
                            "tioj"
                                | "ntucpc"
                                | "nthu"
                                | "nzoi"
                                | "toph"
                                | "matcom"
                                | "codechef"
                                | "zerojudge"
                                | "informatics"
                                | "algotester"
                                | "acmp"
                                | "poj"
                                | "hackerrank"
                                | "hackerearth"
                                | "infoarena"
                                | "dotcpp"
                                | "koistudy"
                                | "ecnu"
                                | "aceptaelreto"
                                | "jutge"
                                | "laptrinhonline"
                                | "mcpt"
                                | "husc"
                        )
                );
                let inverse =
                    crate::workspace::layout::key_identity(id.directory().as_str()).unwrap();
                assert_eq!(inverse.to_string(), id.to_string());
                // Sites with numbered contests share the number grammar
                // between problem and contest identities (as NTUCPC does).
                if !matches!(site, "matcom" | "toph") {
                    assert!(crate::names::ContestIdentity::parse(&id.to_string()).is_err());
                }
            }
            for native in
                invalid
                    .into_iter()
                    .chain(["".into(), ".a".into(), "a.".into(), "a..b".into()])
            {
                assert!(
                    RemoteIdentity::parse(&format!("{site}:{native}")).is_err(),
                    "{site}:{native}"
                );
            }
        }
        // A bare EDU part is not an identity: problems carry a label, contests have none.
        assert!(RemoteIdentity::parse("codeforces:edu100000").is_err());
        for native in ["edu100000-a", "edu9999999-ab09"] {
            assert!(RemoteIdentity::parse(&format!("codeforces:{native}")).is_ok());
            assert!(!crate::names::codeforces_contest_native(native));
            assert!(crate::names::ContestIdentity::parse(&format!("codeforces:{native}")).is_err());
        }
        for native in [
            "edu99999-a",
            "edu10000000-a",
            "edu010000-a",
            "edu279653-A",
            "edu279653-abcde",
        ] {
            assert!(RemoteIdentity::parse(&format!("codeforces:{native}")).is_err());
        }
    }

    #[test]
    fn site_table_is_unique_and_covers_the_grammar_arms() {
        use std::collections::BTreeSet;
        let sites: BTreeSet<_> = crate::names::SITES.iter().copied().collect();
        assert_eq!(sites.len(), crate::names::SITES.len());
        let source = include_str!("../names.rs");
        let arms = source
            .split_once("let (grammar, valid) = match site.as_str() {")
            .unwrap()
            .1
            .split_once("\"local\" =>")
            .unwrap()
            .0;
        let pattern = regex::Regex::new(r#""([a-z]+)"\s*(?:\||=>)"#).unwrap();
        let grammars: BTreeSet<_> = pattern
            .captures_iter(arms)
            .map(|c| c[1].to_owned())
            .collect();
        assert_eq!(
            sites,
            grammars.iter().map(String::as_str).collect::<BTreeSet<_>>()
        );
    }
}
