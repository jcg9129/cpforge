//! Shared fixture mapping for suites that describe entries by their durable key.
use cpforge::names::{Identifier, ProblemIdentity};
use std::fs;
use std::path::{Path, PathBuf};

#[allow(dead_code)] // Some suites only need the explicit flat-layout fixture.
pub fn path(root: &Path, relative: impl AsRef<Path>) -> PathBuf {
    let site = fs::read_to_string(root.join(".cpforge").join("layout.toml"))
        .ok()
        .and_then(|s| s.parse::<toml_edit::DocumentMut>().ok())
        .is_some_and(|d| d.get("layout").and_then(toml_edit::Item::as_str) == Some("site"));
    let mut parts = relative.as_ref().components();
    let Some(tree) = parts.next() else {
        return root.to_path_buf();
    };
    let mut base = root.join(tree);
    if site && matches!(tree.as_os_str().to_str(), Some("problems" | "contests")) {
        if let Some(key) = parts.next() {
            let key = key.as_os_str().to_str().expect("fixture key");
            let remote = [
                "atcoder",
                "cses",
                "codeforces",
                "kattis",
                "yukicoder",
                "dmoj",
                "timus",
                "poj",
                "hackerearth",
                "hackerrank",
                "algotester",
                "infoarena",
                "dotcpp",
                "koistudy",
                "ecnu",
                "aceptaelreto",
                "jutge",
                "laptrinhonline",
                "mcpt",
                "husc",
                "librarychecker",
                "projecteuler",
                "qoj",
                "ucup",
                "uoj",
                "usaco",
                "aoj",
                "luogu",
                "quera",
                "szkopul",
                "boj",
                "spoj",
                "tioj",
                "ntucpc",
                "nthu",
                "nzoi",
                "toph",
                "matcom",
                "codechef",
                "zerojudge",
                "informatics",
                "eolymp",
            ]
            .iter()
            .find_map(|site| {
                let native = key.strip_prefix(site)?.strip_prefix('-')?;
                ProblemIdentity::parse(&format!("{site}:{native}")).ok()
            });
            let identity =
                remote.unwrap_or_else(|| ProblemIdentity::local(Identifier::new(key).unwrap()));
            match identity {
                ProblemIdentity::Local(name) => {
                    base.push("local");
                    base.push(name.as_str());
                }
                ProblemIdentity::Remote(remote) => {
                    base.push(remote.site().as_str());
                    base.push(remote.native());
                }
            }
        }
    }
    parts.fold(base, |path, part| path.join(part))
}

/// Keep layout-unrelated fixtures explicit when init defaults to site folders.
#[allow(dead_code)] // Other suites use only the identity-to-location mapper.
pub fn flat(root: &Path) {
    fs::write(
        root.join(".cpforge").join("layout.toml"),
        "schema = 1\nlayout = \"flat\"\n",
    )
    .unwrap();
}
