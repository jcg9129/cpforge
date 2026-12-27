//! Adapter results and the shared cached-dispatcher entry points.
use super::{
    Document, ParseFailure, aceptaelreto, atcoder, boj, codeforces, cses, dmoj, dom::Element,
    dotcpp, ecnu, husc, infoarena, jutge, kattis, koistudy, luogu, matcom, nzoi, poj, projecteuler,
    qoj, quera, spoj, szkopul, timus, toph, ucup, uoj, usaco, yukicoder,
};
/// Every parsed page supplies `io`: a missing side denotes standard I/O.
/// The optional description is absent only when no page is available.
pub use crate::storage::fetch::engine::ParsedProblem as Problem;
use crate::{
    http::{
        Failure,
        cache::CachedDispatcher,
        dispatcher::{Policy, Response},
        permit::Host,
    },
    names::RemoteIdentity,
    storage::fetch::engine::ParsedProblem,
    supervisor::CancelToken,
};
use reqwest::{Url, header::HeaderMap};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProblemRef {
    pub identity: RemoteIdentity,
    pub url: String,
    pub(crate) contest: Option<String>,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContestRef {
    pub identity: String,
    pub url: String,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SectionRef {
    pub task: Option<ProblemRef>,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Resolved {
    Problem(ProblemRef),
    Contest(ContestRef),
    Section(SectionRef),
}

/// A list URL alone cannot identify a section; supply its member task via SectionRef.
pub fn resolve(input: &str) -> Result<Resolved, Failure> {
    if let Some(native) = input.strip_prefix("jutge:") {
        RemoteIdentity::parse(input).map_err(|_| fail("unsupported", "url"))?;
        return resolve(&format!("https://jutge.org/problems/{native}_en"));
    }
    if let Some(native) = input.strip_prefix("matcom:") {
        RemoteIdentity::parse(input).map_err(|_| fail("unsupported", "url"))?;
        return resolve(&format!(
            "https://matcomgrader.com/problem/{native}/problem/"
        ));
    }
    let url = Url::parse(input).map_err(|_| fail("unsupported", "url"))?;
    // URL parsers erase empty userinfo, so inspect the authority as well.
    let authority = input
        .trim()
        .split_once(':')
        .map_or(input, |(_, rest)| rest)
        .trim_start_matches(['/', '\\'])
        .split(['/', '\\', '?', '#'])
        .next()
        .unwrap_or("");
    if !url.username().is_empty() || url.password().is_some() || authority.contains('@') {
        return Err(fail("unsupported", "userinfo"));
    }
    if !matches!(url.scheme(), "http" | "https") || url.port().is_some() {
        return Err(fail("unsupported", "url"));
    }
    if matches!(
        url.host_str(),
        Some("aceptaelreto.com" | "www.aceptaelreto.com")
    ) {
        return aceptaelreto::resolve(&url);
    }
    if matches!(url.host_str(), Some("jutge.org" | "www.jutge.org")) {
        return jutge::resolve(&url);
    }
    if url.host_str() == Some("acm.cs.nthu.edu.tw") {
        return super::nthu::resolve(&url);
    }
    if url.host_str() == Some("acm.ecnu.edu.cn") {
        return ecnu::resolve(&url);
    }
    if matches!(url.host_str(), Some("koistudy.net" | "www.koistudy.net")) {
        return koistudy::resolve(&url);
    }
    if matches!(url.host_str(), Some("dotcpp.com" | "www.dotcpp.com")) {
        return dotcpp::resolve(&url);
    }
    if matches!(url.host_str(), Some("infoarena.ro" | "www.infoarena.ro")) {
        return infoarena::resolve(&url);
    }
    if matches!(url.host_str(), Some("poj.org" | "www.poj.org")) {
        return poj::resolve(&url);
    }
    if matches!(
        url.host_str(),
        Some("laptrinhonline.club" | "www.laptrinhonline.club")
    ) {
        return dmoj::resolve_fork(&url, "laptrinhonline", "laptrinhonline.club");
    }
    if matches!(url.host_str(), Some("mcpt.ca" | "www.mcpt.ca")) {
        return dmoj::resolve_fork(&url, "mcpt", "mcpt.ca");
    }
    if url.host_str() == Some("coder.husc.edu.vn") {
        return husc::resolve(&url);
    }
    if matches!(url.host_str(), Some("toph.co" | "www.toph.co")) {
        return toph::resolve(&url);
    }
    if matches!(
        url.host_str(),
        Some("matcomgrader.com" | "www.matcomgrader.com")
    ) {
        return matcom::resolve(&url);
    }
    if url.host_str() == Some("train.nzoi.org.nz") {
        return nzoi::resolve(&url);
    }
    if let Some(resolved) = super::recognized::resolve(&url) {
        return resolved;
    }
    if matches!(
        url.host_str(),
        Some("onlinejudge.u-aizu.ac.jp" | "judge.u-aizu.ac.jp")
    ) {
        return super::aoj::resolve(&url);
    }
    // Timus identity lives in the query; resolve it before path normalization.
    if url.host_str() == Some("acm.timus.ru") {
        return timus::resolve(&url);
    }
    if url.host_str() == Some("projecteuler.net") {
        return projecteuler::resolve(&url);
    }
    if url.host_str() == Some("usaco.org") {
        return usaco::resolve(&url);
    }
    if url.host_str() == Some("szkopul.edu.pl") {
        return szkopul::resolve(&url);
    }
    if matches!(url.host_str(), Some("acmicpc.net" | "www.acmicpc.net")) {
        return boj::resolve(&url);
    }
    let path = url.path().strip_suffix('/').unwrap_or(url.path());
    let parts: Vec<_> = path.split('/').collect();
    let problem = |site: &str, native: &str, canonical: String, contest: Option<String>| {
        let identity = RemoteIdentity::parse(&format!("{site}:{native}"))
            .map_err(|_| fail("unsupported", "url"))?;
        Ok(Resolved::Problem(ProblemRef {
            identity,
            url: canonical,
            contest,
        }))
    };
    if url.host_str() == Some("codeforces.com") {
        return codeforces::resolve(&parts);
    }
    if url
        .host_str()
        .and_then(|host| host.strip_suffix(".kattis.com"))
        .is_some_and(|instance| {
            (1..=63).contains(&instance.len())
                && instance.as_bytes()[0].is_ascii_alphanumeric()
                && instance
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
    {
        return kattis::resolve(&parts);
    }
    if url.host_str() == Some("yukicoder.me") {
        return yukicoder::resolve(&parts);
    }
    if url.host_str() == Some("oj.ntucpc.org") {
        return super::ntucpc::resolve(&parts);
    }
    if url.host_str() == Some("contest.ucup.ac") {
        return ucup::resolve(&parts);
    }
    if matches!(
        url.host_str(),
        Some("eolymp.com" | "www.eolymp.com" | "basecamp.eolymp.com")
    ) {
        let native = match parts.as_slice() {
            ["", "problems", n] => *n,
            ["", language, "problems", n]
                if language.len() == 2 && language.bytes().all(|b| b.is_ascii_lowercase()) =>
            {
                *n
            }
            _ => return Err(fail("unsupported", "url")),
        };
        return problem(
            "eolymp",
            native,
            format!("https://eolymp.com/problems/{native}"),
            None,
        );
    }
    if matches!(url.host_str(), Some("quera.org" | "www.quera.org"))
        && parts.get(1) == Some(&"contest")
    {
        return Err(fail("unsupported", "contest_no_parser"));
    }
    match (url.host_str(), parts.as_slice()) {
        (Some("quera.org" | "www.quera.org"), ["", "problemset", pk]) => problem(
            "quera",
            pk,
            format!("https://quera.org/problemset/{pk}"),
            None,
        ),
        (Some("www.spoj.com" | "spoj.com"), ["", "problems", code]) => problem(
            "spoj",
            code,
            format!("https://www.spoj.com/problems/{code}/"),
            None,
        ),
        (Some("www.luogu.com.cn" | "luogu.com.cn"), ["", "problem", pid]) => problem(
            "luogu",
            pid,
            format!("https://www.luogu.com.cn/problem/{pid}"),
            None,
        ),
        (Some("loj.ac"), ["", "p" | "problem", n]) => {
            problem("loj", n, format!("https://loj.ac/p/{n}"), None)
        }
        (Some("uoj.ac"), ["", "problem", n]) => {
            problem("uoj", n, format!("https://uoj.ac/problem/{n}"), None)
        }
        (Some("oj.uz" | "www.oj.uz"), ["", "problem", "view", id]) if url.path() == path => {
            problem("ojuz", id, format!("https://oj.uz/problem/view/{id}"), None)
        }
        (Some("qoj.ac"), ["", "problem", n]) => {
            problem("qoj", n, format!("https://qoj.ac/problem/{n}"), None)
        }
        (Some("dmoj.ca"), ["", "problem", code]) => problem(
            "dmoj",
            code,
            format!("https://dmoj.ca/problem/{code}"),
            None,
        ),
        (Some("judge.yosupo.jp"), ["", "problem", name]) => problem(
            "librarychecker",
            name,
            format!("https://judge.yosupo.jp/problem/{name}"),
            None,
        ),
        (Some("atcoder.jp"), ["", "contests", c, "tasks", t]) => {
            RemoteIdentity::parse(&format!("atcoder:{c}"))
                .map_err(|_| fail("unsupported", "url"))?;
            problem(
                "atcoder",
                t,
                format!("https://atcoder.jp/contests/{c}/tasks/{t}"),
                Some((*c).into()),
            )
        }
        (Some("atcoder.jp"), ["", "contests", c] | ["", "contests", c, "tasks"]) => {
            let identity = RemoteIdentity::parse(&format!("atcoder:{c}"))
                .map_err(|_| fail("unsupported", "url"))?;
            Ok(Resolved::Contest(ContestRef {
                identity: identity.to_string(),
                url: format!("https://atcoder.jp/contests/{c}/tasks"),
            }))
        }
        (Some("cses.fi"), ["", "problemset", "task" | "view", n])
            if crate::names::cses_contest_native(n) =>
        {
            problem(
                "cses",
                n,
                format!("https://cses.fi/problemset/task/{n}"),
                None,
            )
        }
        (Some("cses.fi"), ["", c, "task", label])
            if crate::names::cses_contest_native(c) && cses::valid_label(label) =>
        {
            problem(
                "cses",
                &format!("{c}-{}", label.to_ascii_lowercase()),
                format!("https://cses.fi/{c}/task/{label}"),
                Some((*c).into()),
            )
        }
        (Some("cses.fi"), ["", c] | ["", c, "list"]) if crate::names::cses_contest_native(c) => {
            Ok(Resolved::Contest(ContestRef {
                identity: format!("cses:{c}"),
                url: format!("https://cses.fi/{c}/list/"),
            }))
        }
        (Some("cses.fi"), ["", "boi" | "ceoi" | "dt" | "contests" | "courses", ..]) => {
            Err(fail("unsupported", "collection"))
        }
        // The member task is supplied before fetching a section.
        (Some("cses.fi"), ["", "problemset"] | ["", "problemset", "list"]) => {
            Ok(Resolved::Section(SectionRef { task: None }))
        }
        _ => Err(fail("unsupported", "url")),
    }
}

#[derive(Clone, Debug)]
pub struct Provenance {
    pub url: String,
    pub final_url: String,
    pub fetched_at: String,
    pub status: Option<u16>,
    /// Only saved pages carry a source; network and cache results omit it.
    pub source: Option<&'static str>,
    pub body_sha256: String,
    pub from_cache: bool,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Availability {
    pub title: bool,
    pub kind: bool,
    pub time_ms: bool,
    pub memory_bytes: bool,
}
#[derive(Debug)]
pub struct Fetched<T> {
    pub parsed: T,
    pub provenance: Provenance,
    pub warnings: Vec<String>,
    pub availability: Availability,
}
#[derive(Debug)]
pub struct Member {
    pub title: Option<String>,
    pub label: String,
    pub problem: ProblemRef,
}
#[derive(Debug)]
pub struct ParsedContest {
    pub identity: String,
    pub url: String,
    pub title: Option<String>,
    pub members: Vec<Member>,
}
#[derive(Debug)]
pub struct ProblemSet {
    pub site: &'static str,
    pub section: String,
    pub members: Vec<Member>,
}

/// Refusals after enumeration and before any member request or transaction.
#[derive(Debug, Eq, PartialEq)]
pub enum SelectionFailure {
    UnknownLabel(String),
    TooLarge(usize),
}
impl std::fmt::Display for SelectionFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownLabel(label) => write!(f, "unknown_label: {label}"),
            Self::TooLarge(count) => write!(f, "selection_too_large{{{count}}}"),
        }
    }
}
impl std::error::Error for SelectionFailure {}
/// Apply the storage selection bound while preserving enumeration order.
pub fn select_members<'a>(
    members: &'a [Member],
    only: &[String],
) -> Result<Vec<&'a Member>, SelectionFailure> {
    for label in only {
        if !members.iter().any(|m| m.label == *label) {
            return Err(SelectionFailure::UnknownLabel(label.clone()));
        }
    }
    let selected: Vec<_> = members
        .iter()
        .filter(|m| only.is_empty() || only.contains(&m.label))
        .collect();
    if selected.len() > 50 {
        return Err(SelectionFailure::TooLarge(selected.len()));
    }
    Ok(selected)
}

pub(crate) fn fail(class: &'static str, reason: &'static str) -> Failure {
    Failure {
        class,
        reason,
        retry_at_ms: None,
        http_status: None,
    }
}
impl From<ParseFailure> for Failure {
    fn from(value: ParseFailure) -> Self {
        fail(value.class(), value.reason())
    }
}

/// Each site's table contains every selector and text marker, including hints.
#[derive(Clone, Copy, Debug)]
pub struct Marker {
    pub tag: &'static str,
    pub id: &'static str,
    pub class: &'static str,
    pub text: &'static str,
}
impl Marker {
    pub const fn new(
        tag: &'static str,
        id: &'static str,
        class: &'static str,
        text: &'static str,
    ) -> Self {
        Self {
            tag,
            id,
            class,
            text,
        }
    }
    pub(crate) fn matches(self, e: Element<'_>) -> bool {
        (self.tag.is_empty() || e.is_tag(self.tag))
            && (self.id.is_empty()
                || e.attr("id").is_some_and(|id| {
                    self.id
                        .strip_suffix('*')
                        .map_or(id == self.id, |prefix| id.starts_with(prefix))
                }))
            && (self.class.is_empty() || e.has_class(self.class))
            && (self.text.is_empty() || collapse(&e.text()).to_lowercase().contains(self.text))
    }
    pub(crate) fn find(self, doc: &Document) -> Vec<Element<'_>> {
        doc.elements().filter(|&e| self.matches(e)).collect()
    }
}
pub(crate) fn collapse(s: &str) -> String {
    s.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
}
pub(crate) fn unique(marker: Marker, doc: &Document) -> Result<Element<'_>, Failure> {
    let found = marker.find(doc);
    if found.len() != 1 {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(found[0])
}
pub(crate) fn classify(doc: &Document, groups: &[(&str, &[Marker])]) -> Result<(), Failure> {
    for &(class, markers) in groups {
        if markers.iter().any(|m| !m.find(doc).is_empty()) {
            return Err(fail(
                match class {
                    "challenge" => "challenge",
                    "auth_required" => "auth_required",
                    "not_available" => "not_available",
                    _ => "not_found",
                },
                "",
            ));
        }
    }
    Ok(())
}

pub(crate) enum Page<'a> {
    Problem(&'a ProblemRef),
    Contest(&'a ContestRef),
    Section,
}
impl Page<'_> {
    fn host(&self) -> Host {
        debug_assert!(
            !matches!(self, Self::Problem(p) if super::recognized::no_parser(&p.identity))
        );
        match self {
            Self::Problem(p) if p.identity.site().as_str() == "cses" => Host::Cses,
            Self::Contest(c) if c.identity.starts_with("cses:") => Host::Cses,
            Self::Problem(p) if p.identity.site().as_str() == "codeforces" => Host::Codeforces,
            Self::Contest(c) if c.identity.starts_with("codeforces:") => Host::Codeforces,
            Self::Problem(p) if p.identity.site().as_str() == "kattis" => Host::Kattis,
            Self::Problem(p) if p.identity.site().as_str() == "yukicoder" => Host::Yukicoder,
            Self::Contest(c) if c.identity.starts_with("yukicoder:") => Host::Yukicoder,
            Self::Problem(p) if p.identity.site().as_str() == "husc" => Host::Husc,
            Self::Problem(p) if p.identity.site().as_str() == "jutge" => Host::Jutge,
            Self::Problem(p) if p.identity.site().as_str() == "dmoj" => Host::Dmoj,
            Self::Problem(p) if p.identity.site().as_str() == "laptrinhonline" => {
                Host::Laptrinhonline
            }
            Self::Problem(p) if p.identity.site().as_str() == "mcpt" => Host::Mcpt,
            Self::Problem(p) if p.identity.site().as_str() == "timus" => Host::Timus,
            Self::Problem(p) if p.identity.site().as_str() == "algotester" => Host::Algotester,
            Self::Problem(p) if p.identity.site().as_str() == "poj" => Host::Poj,
            Self::Problem(p) if p.identity.site().as_str() == "hackerearth" => Host::HackerEarth,
            Self::Problem(p) if p.identity.site().as_str() == "hackerrank" => Host::HackerRank,
            Self::Problem(p) if p.identity.site().as_str() == "infoarena" => Host::Infoarena,
            Self::Problem(p) if p.identity.site().as_str() == "dotcpp" => Host::Dotcpp,
            Self::Problem(p) if p.identity.site().as_str() == "koistudy" => Host::KoiStudy,
            Self::Problem(p) if p.identity.site().as_str() == "ecnu" => Host::Ecnu,
            Self::Problem(p) if p.identity.site().as_str() == "aceptaelreto" => Host::Aceptaelreto,
            Self::Problem(p) if p.identity.site().as_str() == "acmp" => Host::Acmp,
            Self::Problem(p) if p.identity.site().as_str() == "projecteuler" => Host::ProjectEuler,
            Self::Problem(p) if p.identity.site().as_str() == "qoj" => Host::Qoj,
            Self::Problem(p) if p.identity.site().as_str() == "ucup" => Host::Ucup,
            Self::Contest(c) if c.identity.starts_with("ucup:") => Host::Ucup,
            Self::Problem(p) if p.identity.site().as_str() == "uoj" => Host::Uoj,
            Self::Problem(p) if p.identity.site().as_str() == "usaco" => Host::Usaco,
            Self::Problem(p) if p.identity.site().as_str() == "luogu" => Host::Luogu,
            Self::Problem(p) if p.identity.site().as_str() == "quera" => Host::Quera,
            Self::Problem(p) if p.identity.site().as_str() == "szkopul" => Host::Szkopul,
            Self::Problem(p) if p.identity.site().as_str() == "boj" => Host::Boj,
            Self::Problem(p) if p.identity.site().as_str() == "spoj" => Host::Spoj,
            Self::Problem(p) if p.identity.site().as_str() == "eolymp" => Host::Eolymp,
            Self::Problem(p) if p.identity.site().as_str() == "ojuz" => Host::Ojuz,
            Self::Problem(p) if p.identity.site().as_str() == "tioj" => Host::Tioj,
            Self::Problem(p) if p.identity.site().as_str() == "ntucpc" => Host::Ntucpc,
            Self::Problem(p) if p.identity.site().as_str() == "nthu" => Host::Nthu,
            Self::Contest(c) if c.identity.starts_with("ntucpc:") => Host::Ntucpc,
            Self::Problem(p) if p.identity.site().as_str() == "toph" => Host::Toph,
            Self::Contest(c) if c.identity.starts_with("toph:") => Host::Toph,
            Self::Problem(p) if p.identity.site().as_str() == "nzoi" => Host::Nzoi,
            Self::Problem(p) if p.identity.site().as_str() == "matcom" => Host::Matcom,
            Self::Contest(c) if c.identity.starts_with("matcom:") => Host::Matcom,
            Self::Section => Host::Cses,
            _ => Host::AtCoder,
        }
    }
    fn url(&self) -> &str {
        match self {
            Self::Problem(p) => &p.url,
            Self::Contest(c) => &c.url,
            Self::Section => "https://cses.fi/problemset/",
        }
    }
    fn decode(&self, body: &[u8], content_type: Option<&str>) -> Result<Document, ParseFailure> {
        if self.host() == Host::Acmp {
            Document::parse_legacy(body, content_type, &[encoding_rs::WINDOWS_1251])
        } else {
            Document::parse(body, content_type)
        }
    }
    fn recognize(&self, doc: &Document) -> Result<(), Failure> {
        if self.host() == Host::KoiStudy {
            return koistudy::recognize(doc);
        }
        if self.host() == Host::Codeforces {
            return codeforces::recognize(doc, matches!(self, Self::Contest(_)));
        }
        if self.host() == Host::Yukicoder {
            let number = match self {
                Self::Problem(p) => Some(p.identity.native()),
                _ => None,
            };
            return yukicoder::recognize(doc, number);
        }
        if let Self::Problem(p) = self {
            if self.host() == Host::HackerRank {
                return super::hackerrank::recognize(doc, p.identity.native());
            }
            if self.host() == Host::Dotcpp {
                return dotcpp::recognize(doc, p);
            }
            if self.host() == Host::Nthu {
                return super::nthu::recognize(doc, p.identity.native());
            }
            if self.host() == Host::Ecnu {
                return ecnu::recognize(doc, p);
            }
            if self.host() == Host::Acmp {
                return super::acmp::recognize(doc, p);
            }
            if matches!(self.host(), Host::Tioj | Host::Ntucpc) {
                return super::tioj::recognize(doc, p.identity.native());
            }
            if self.host() == Host::Eolymp {
                return super::eolymp::recognize(doc, p.identity.native());
            }
            if self.host() == Host::Spoj {
                return spoj::recognize(doc, p);
            }
            if self.host() == Host::Szkopul {
                return szkopul::recognize(doc, p);
            }
            if self.host() == Host::Quera {
                return quera::recognize(doc, p.identity.native());
            }
            if self.host() == Host::Luogu {
                return luogu::recognize(doc, p.identity.native());
            }
            if self.host() == Host::ProjectEuler {
                return projecteuler::recognize(doc, p.identity.native());
            }
        }
        if self.host() == Host::Ojuz {
            return super::ojuz::recognize(doc);
        }
        if self.host() == Host::Uoj {
            return uoj::recognize(doc);
        }
        if self.host() == Host::Ntucpc {
            return super::ntucpc::recognize_contest(doc);
        }
        if self.host() == Host::Ucup {
            return if matches!(self, Self::Contest(_)) {
                ucup::recognize_contest(doc)
            } else {
                qoj::recognize(doc, "ucup")
            };
        }
        if self.host() == Host::Qoj {
            return qoj::recognize(doc, "qoj");
        }
        if self.host() == Host::Boj {
            return boj::recognize(doc);
        }
        if self.host() == Host::Usaco {
            return usaco::recognize(doc);
        }
        if self.host() == Host::Infoarena {
            return infoarena::recognize(doc);
        }
        if self.host() == Host::Aceptaelreto {
            return aceptaelreto::recognize(doc);
        }
        if self.host() == Host::Algotester {
            return super::algotester::recognize(doc);
        }
        if self.host() == Host::HackerEarth {
            return super::hackerearth::recognize(doc);
        }
        if self.host() == Host::Poj {
            return poj::recognize(doc);
        }
        if self.host() == Host::Toph {
            return if matches!(self, Self::Contest(_)) {
                toph::recognize_contest(doc)
            } else {
                toph::recognize(doc)
            };
        }
        if self.host() == Host::Matcom {
            return if matches!(self, Self::Contest(_)) {
                matcom::recognize_contest(doc)
            } else {
                matcom::recognize(doc)
            };
        }
        if self.host() == Host::Nzoi {
            return nzoi::recognize(doc);
        }
        if self.host() == Host::Timus {
            return timus::recognize(doc);
        }
        if self.host() == Host::Jutge {
            return jutge::recognize(doc);
        }
        if self.host() == Host::Husc {
            return husc::recognize(doc);
        }
        if self.host() == Host::Dmoj {
            return dmoj::recognize(doc, dmoj::Instance::DmojCa);
        }
        if matches!(self.host(), Host::Laptrinhonline | Host::Mcpt) {
            return dmoj::recognize(doc, dmoj::Instance::Fork);
        }
        if self.host() == Host::Kattis {
            return kattis::recognize(doc);
        }
        match self {
            Self::Problem(_) if self.host() == Host::AtCoder => atcoder::recognize(doc, false),
            Self::Contest(_) if self.host() == Host::AtCoder => atcoder::recognize(doc, true),
            Self::Contest(_) => cses::recognize_contest(doc),
            Self::Problem(_) => cses::recognize(doc, false),
            Self::Section => cses::recognize(doc, true),
        }
    }
}
impl Policy for Page<'_> {
    fn redirect(&self, target: &Url) -> Result<(), Failure> {
        if self.host() == Host::Matcom
            && ["/accounts/login", "/login"]
                .iter()
                .any(|&path| target.path().starts_with(path))
        {
            return Err(fail("auth_required", ""));
        }
        if self.host() == Host::KoiStudy
            && target
                .query_pairs()
                .any(|(key, value)| key == "act" && value == "dispMemberLoginForm")
        {
            return Err(fail("auth_required", ""));
        }
        if self.host() == Host::HackerEarth {
            if target.path().to_ascii_lowercase().contains("login")
                || target
                    .query()
                    .is_some_and(|q| q.to_ascii_lowercase().contains("login"))
                || target.query_pairs().any(|(k, v)| {
                    k.to_ascii_lowercase().contains("login")
                        || v.to_ascii_lowercase().contains("login")
                })
            {
                return Err(fail("auth_required", ""));
            }
            if target.path() == "/practice/" {
                return Err(fail("not_found", ""));
            }
            // Category paths may change independently of the public URL grammar.
            // Native identity omits k, so retain both k and slug in this check.
            if let Self::Problem(want) = self
                && target.host_str() == Some("www.hackerearth.com")
                && want
                    .url
                    .strip_prefix("https://www.hackerearth.com/problem/")
                    .is_some_and(|tail| {
                        target
                            .path()
                            .ends_with(&format!("/practice-problems/{tail}"))
                    })
            {
                return Ok(());
            }
            return match (self, resolve(target.as_str())) {
                (Self::Problem(want), Ok(Resolved::Problem(got))) if want.url == got.url => Ok(()),
                _ => Err(fail("unrecognized", "redirect")),
            };
        }
        if self.host() == Host::Algotester
            && target
                .path()
                .contains(super::algotester::markers::LOGIN_PATH)
        {
            return Err(fail("auth_required", ""));
        }
        if self.host() == Host::Infoarena
            && Url::parse(self.url()).is_ok_and(|url| {
                target.path().strip_suffix('/').unwrap_or(target.path()) == url.path()
            })
            && target
                .query_pairs()
                .any(|(key, value)| key == "action" && value == "edit")
        {
            return Err(fail("not_found", ""));
        }
        if self.host() == Host::Poj
            && poj::markers::LOGIN_PATHS
                .iter()
                .any(|&path| target.path().starts_with(path))
        {
            return Err(fail("auth_required", ""));
        }
        if self.host() == Host::HackerRank
            && super::hackerrank::markers::LOGIN_PATHS.iter().any(|path| {
                target.path() == *path
                    || target
                        .path()
                        .strip_prefix(*path)
                        .is_some_and(|s| s.starts_with('/'))
            })
        {
            return Err(fail("auth_required", ""));
        }
        let login_path = if self.host() == Host::Algotester {
            super::algotester::markers::LOGIN_PATH
        } else if matches!(self.host(), Host::Tioj | Host::Ntucpc) {
            super::tioj::markers::LOGIN_PATH
        } else if self.host() == Host::Aceptaelreto {
            aceptaelreto::markers::LOGIN_PATH
        } else if self.host() == Host::Nthu {
            super::nthu::markers::LOGIN_PATH
        } else if self.host() == Host::Ecnu {
            "/login/"
        } else if self.host() == Host::Dotcpp {
            dotcpp::markers::LOGIN_PATH
        } else if self.host() == Host::Infoarena {
            infoarena::markers::LOGIN_PATH
        } else if self.host() == Host::Toph {
            "/login/"
        } else if self.host() == Host::Nzoi {
            nzoi::markers::LOGIN_PATH
        } else if self.host() == Host::Eolymp {
            "/signin"
        } else if self.host() == Host::Quera {
            quera::markers::LOGIN_PATH
        } else if self.host() == Host::Luogu {
            luogu::markers::LOGIN_PATH
        } else if self.host() == Host::Yukicoder {
            yukicoder::markers::LOGIN_PATH
        } else if self.host() == Host::ProjectEuler {
            projecteuler::markers::LOGIN_PATH
        } else if self.host() == Host::Timus {
            timus::markers::LOGIN_PATH
        } else if matches!(
            self.host(),
            Host::Dmoj | Host::Laptrinhonline | Host::Mcpt | Host::Husc
        ) {
            dmoj::markers::LOGIN_PATH
        } else {
            "/login"
        };
        if self.host() == Host::Codeforces {
            codeforces::redirect(self, target)?;
        } else if self.host() != Host::HackerRank && target.path().starts_with(login_path) {
            return Err(fail("auth_required", ""));
        }
        if self.host() == Host::Dotcpp && target.query().is_some() {
            return Err(fail("unrecognized", "redirect"));
        }
        let resolved = resolve(target.as_str());
        let same = match (self, resolved) {
            (Self::Problem(want), Ok(Resolved::Problem(got))) => want.identity == got.identity,
            (Self::Contest(want), Ok(Resolved::Contest(got))) => {
                if self.host() == Host::AtCoder
                    && want.identity == got.identity
                    && !target.path().trim_end_matches('/').ends_with("/tasks")
                {
                    return Err(fail("not_available", ""));
                }
                want.identity == got.identity
            }
            (Self::Section, _) => {
                target.host_str() == Some("cses.fi")
                    && matches!(
                        target.path().trim_end_matches('/'),
                        "/problemset" | "/problemset/list"
                    )
            }
            _ => false,
        };
        if same {
            Ok(())
        } else {
            Err(fail("unrecognized", "redirect"))
        }
    }
    fn body(&self, status: u16, headers: &HeaderMap, bytes: &[u8]) -> Result<(), Failure> {
        // Rhymix uses 403 for private problems; retain the shared cooldown.
        if self.host() == Host::KoiStudy && status == 403 {
            return Err(fail("auth_required", ""));
        }
        let content_type = headers
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok());
        self.recognize(&self.decode(bytes, content_type)?)
    }
}
pub(crate) fn provenance(url: &str, response: &Response) -> Result<Provenance, Failure> {
    let seconds =
        i64::try_from(response.fetched_at_ms / 1000).map_err(|_| fail("parser_failure", "time"))?;
    let fetched_at = jiff::Timestamp::from_second(seconds)
        .map_err(|_| fail("parser_failure", "time"))?
        .to_string();
    Ok(Provenance {
        url: url.into(),
        final_url: response.final_url.to_string(),
        fetched_at,
        status: Some(response.status),
        source: None,
        body_sha256: response.body_sha256.clone(),
        from_cache: response.from_cache,
    })
}
pub(crate) async fn page(
    http: &mut CachedDispatcher,
    page: &Page<'_>,
    cancel: &CancelToken,
) -> Result<(Document, Provenance), Failure> {
    let response = http.get(page.host(), page.url(), page, cancel).await?;
    page.redirect(&response.final_url)?;
    Ok((
        page.decode(&response.body, response.content_type.as_deref())?,
        if http.is_saved_page() {
            http.last_provenance
                .clone()
                .ok_or_else(|| fail("parser_failure", "provenance"))?
        } else {
            provenance(page.url(), &response)?
        },
    ))
}
/// Only one logical HTML page request can be replaced by a saved document.
/// Keep the allowlist explicit so a new adapter requires a support decision.
pub fn supports_from_html(reference: &ProblemRef) -> Result<(), Failure> {
    if super::recognized::no_parser(&reference.identity) {
        return Err(fail("unsupported", "no_parser"));
    }
    match reference.identity.site().as_str() {
        "atcoder" | "cses" | "codeforces" | "kattis" | "yukicoder" | "dmoj" | "laptrinhonline"
        | "mcpt" | "koistudy" | "husc" | "jutge" | "timus" | "poj" | "ecnu" | "dotcpp"
        | "infoarena" | "aceptaelreto" | "projecteuler" | "usaco" | "quera" | "luogu" | "boj"
        | "spoj" | "tioj" | "ntucpc" | "nthu" | "acmp" | "nzoi" | "algotester" | "hackerearth"
        | "hackerrank" | "toph" | "matcom" => Ok(()),
        _ => Err(fail("unsupported", "from_html")),
    }
}

/// The adapter's decoded page cap (sites §3.3).
pub fn saved_page_cap(reference: &ProblemRef) -> usize {
    Page::Problem(reference).body_limits().1
}

// Inspect the written authority before WHATWG URL parsing can turn the path in
// `https:///problem/code` into a host. MCPT advertises this malformed URL in
// both canonical and Open Graph metadata; it supplies no identity evidence.
fn empty_advertised_host(value: &str) -> bool {
    value
        .trim()
        .split_once("://")
        .is_some_and(|(scheme, rest)| {
            matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https")
                && rest
                    .split(['/', '?', '#', '\\'])
                    .next()
                    .is_none_or(str::is_empty)
        })
}

/// A saved document has no redirect response. Check its advertised identity
/// after recognition; canonical links take precedence over Open Graph metadata.
pub(crate) fn saved_identity(doc: &Document, url: &str) -> Result<(), Failure> {
    let canonical = doc.elements().find_map(|e| {
        (e.is_tag("link")
            && e.attr("rel").is_some_and(|rel| {
                rel.split_ascii_whitespace()
                    .any(|part| part.eq_ignore_ascii_case("canonical"))
            }))
        .then(|| e.attr("href"))
        .flatten()
        .filter(|value| !empty_advertised_host(value))
    });
    let advertised = canonical.or_else(|| {
        doc.elements().find_map(|e| {
            (e.is_tag("meta")
                && e.attr("property")
                    .is_some_and(|p| p.eq_ignore_ascii_case("og:url")))
            .then(|| e.attr("content"))
            .flatten()
            .filter(|value| !empty_advertised_host(value))
        })
    });
    if let Some(target) = advertised.and_then(|value| Url::parse(value.trim()).ok()) {
        if matches!(target.scheme(), "http" | "https") {
            match (resolve(url), resolve(target.as_str())) {
                (Ok(Resolved::Problem(wanted)), Ok(Resolved::Problem(got)))
                    if wanted.identity == got.identity => {}
                _ => return Err(fail("unrecognized", "redirect")),
            }
        }
    }
    Ok(())
}

pub async fn fetch_problem(
    http: &mut CachedDispatcher,
    reference: &ProblemRef,
    language: atcoder::Language,
    cancel: &CancelToken,
) -> Result<Fetched<Box<ParsedProblem>>, Failure> {
    if http.is_saved_page() {
        supports_from_html(reference)?;
    }
    if super::recognized::no_parser(&reference.identity) {
        return Err(fail("unsupported", "no_parser"));
    }
    if reference.identity.site().as_str() == "informatics" {
        return super::informatics::fetch(http, reference, cancel).await;
    }
    if reference.identity.site().as_str() == "codechef" {
        return super::codechef::fetch(http, reference, cancel).await;
    }
    if reference.identity.site().as_str() == "zerojudge" {
        return super::zerojudge::fetch(http, reference, cancel).await;
    }
    if reference.identity.site().as_str() == "ojuz" {
        return super::ojuz::fetch(http, reference, cancel).await;
    }
    if reference.identity.site().as_str() == "eolymp" {
        return super::eolymp::fetch(http, reference, cancel).await;
    }
    if reference.identity.site().as_str() == "szkopul" {
        return szkopul::fetch(http, reference, cancel).await;
    }
    if reference.identity.site().as_str() == "loj" {
        return super::loj::fetch(http, reference, cancel).await;
    }
    if reference.identity.site().as_str() == "aoj" {
        return super::aoj::fetch(http, reference, cancel).await;
    }
    if reference.identity.site().as_str() == "uoj" {
        return uoj::fetch(http, reference, cancel).await;
    }
    if reference.identity.site().as_str() == "qoj" {
        return qoj::fetch(http, reference, cancel, Host::Qoj).await;
    }
    if reference.identity.site().as_str() == "ucup" {
        return qoj::fetch(http, reference, cancel, Host::Ucup).await;
    }
    if reference.identity.site().as_str() == "librarychecker" {
        return super::librarychecker::fetch(http, reference, cancel).await;
    }
    let (doc, provenance) = page(http, &Page::Problem(reference), cancel).await?;
    let (mut parsed, warnings) = if reference.identity.site().as_str() == "atcoder" {
        atcoder::parse(&doc, reference, language)?
    } else if reference.identity.site().as_str() == "codeforces" {
        codeforces::parse(&doc, reference)?
    } else if reference.identity.site().as_str() == "yukicoder" {
        yukicoder::parse(&doc, reference)?
    } else if matches!(
        reference.identity.site().as_str(),
        "dmoj" | "laptrinhonline" | "mcpt"
    ) {
        dmoj::parse(
            &doc,
            reference,
            dmoj::Instance::of(reference.identity.site().as_str()),
        )?
    } else if reference.identity.site().as_str() == "jutge" {
        jutge::parse(&doc, reference)?
    } else if reference.identity.site().as_str() == "husc" {
        husc::parse(&doc, reference)?
    } else if reference.identity.site().as_str() == "projecteuler" {
        projecteuler::parse(&doc, reference)?
    } else if reference.identity.site().as_str() == "usaco" {
        usaco::parse(&doc, reference)?
    } else if reference.identity.site().as_str() == "acmp" {
        super::acmp::parse(&doc, reference)?
    } else if reference.identity.site().as_str() == "aceptaelreto" {
        aceptaelreto::parse(&doc, reference)?
    } else if reference.identity.site().as_str() == "ecnu" {
        ecnu::parse(&doc, reference)?
    } else if reference.identity.site().as_str() == "koistudy" {
        koistudy::parse(&doc, reference)?
    } else if reference.identity.site().as_str() == "dotcpp" {
        dotcpp::parse(&doc, reference)?
    } else if reference.identity.site().as_str() == "infoarena" {
        infoarena::parse(&doc, reference)?
    } else if reference.identity.site().as_str() == "nthu" {
        super::nthu::parse(&doc, reference)?
    } else if reference.identity.site().as_str() == "algotester" {
        super::algotester::parse(&doc, reference)?
    } else if reference.identity.site().as_str() == "hackerrank" {
        super::hackerrank::parse(&doc, reference)?
    } else if reference.identity.site().as_str() == "hackerearth" {
        super::hackerearth::parse(&doc, reference)?
    } else if reference.identity.site().as_str() == "poj" {
        poj::parse(&doc, reference)?
    } else if reference.identity.site().as_str() == "timus" {
        timus::parse(&doc, reference)?
    } else if matches!(reference.identity.site().as_str(), "tioj" | "ntucpc") {
        super::tioj::parse(&doc, reference)?
    } else if reference.identity.site().as_str() == "toph" {
        toph::parse(&doc, reference)?
    } else if reference.identity.site().as_str() == "matcom" {
        matcom::parse(&doc, reference)?
    } else if reference.identity.site().as_str() == "nzoi" {
        nzoi::parse(&doc, reference)?
    } else if reference.identity.site().as_str() == "spoj" {
        spoj::parse(&doc, reference)?
    } else if reference.identity.site().as_str() == "boj" {
        boj::parse(&doc, reference)?
    } else if reference.identity.site().as_str() == "quera" {
        quera::parse(&doc, reference)?
    } else if reference.identity.site().as_str() == "luogu" {
        luogu::parse(&doc, reference)?
    } else if reference.identity.site().as_str() == "kattis" {
        kattis::parse(&doc, reference)?
    } else {
        cses::parse(&doc, reference)?
    };
    parsed.fetched_at.clone_from(&provenance.fetched_at);
    let availability = Availability {
        title: parsed.title.is_some(),
        kind: parsed.kind.is_some(),
        time_ms: parsed.time_ms.is_some(),
        memory_bytes: parsed.memory_bytes.is_some(),
    };
    Ok(Fetched {
        parsed,
        provenance,
        warnings,
        availability,
    })
}
pub async fn fetch_contest(
    http: &mut CachedDispatcher,
    reference: &ContestRef,
    cancel: &CancelToken,
) -> Result<Fetched<ParsedContest>, Failure> {
    let (doc, provenance) = page(http, &Page::Contest(reference), cancel).await?;
    let (parsed, warnings) = if reference.identity.starts_with("cses:") {
        cses::contest(&doc, reference)?
    } else if reference.identity.starts_with("codeforces:") {
        codeforces::contest(&doc, reference)?
    } else if reference.identity.starts_with("ntucpc:") {
        super::ntucpc::contest(&doc, reference)?
    } else if reference.identity.starts_with("toph:") {
        toph::contest(&doc, reference)?
    } else if reference.identity.starts_with("matcom:") {
        matcom::contest(&doc, reference)?
    } else if reference.identity.starts_with("ucup:") {
        ucup::contest(&doc, reference)?
    } else if reference.identity.starts_with("yukicoder:") {
        yukicoder::contest(&doc, reference)?
    } else {
        atcoder::contest(&doc, reference)?
    };
    let availability = Availability {
        title: parsed.title.is_some(),
        ..Availability::default()
    };
    Ok(Fetched {
        parsed,
        provenance,
        warnings,
        availability,
    })
}
pub async fn fetch_section(
    http: &mut CachedDispatcher,
    reference: &SectionRef,
    cancel: &CancelToken,
) -> Result<Fetched<ProblemSet>, Failure> {
    if reference
        .task
        .as_ref()
        .is_none_or(|p| p.identity.site().as_str() != "cses" || p.contest.is_some())
    {
        return Err(fail("unsupported", "url"));
    }
    let (doc, provenance) = page(http, &Page::Section, cancel).await?;
    Ok(Fetched {
        parsed: cses::section(&doc, reference)?,
        provenance,
        warnings: Vec::new(),
        availability: Availability::default(),
    })
}

pub(crate) fn metadata(
    reference: &ProblemRef,
    title: &str,
    limits: &[Element<'_>],
    units: &[(&str, u64)],
    warnings: &mut Vec<String>,
) -> Box<ParsedProblem> {
    let title = collapse(title);
    let title = title
        .split_once(" - ")
        .filter(|(label, _)| crate::add::validate_label(label).is_ok())
        .map_or(title.as_str(), |(_, rest)| rest)
        .to_owned();
    let title = if title.is_empty() || title.len() > 1024 {
        warnings.push("title_unparsed".into());
        None
    } else {
        Some(title)
    };
    let text = limits
        .iter()
        .map(|e| {
            let mut text = String::new();
            e.visit_text(|s| text.push_str(s), true);
            collapse(&text)
        })
        .collect::<Vec<_>>()
        .join(" ");
    let time_ms = quantity(&text, units);
    let memory_bytes = quantity(
        &text,
        &[
            ("KB", 1 << 10),
            ("KiB", 1 << 10),
            ("MB", 1 << 20),
            ("MiB", 1 << 20),
            ("GB", 1 << 30),
            ("GiB", 1 << 30),
        ],
    );
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    Box::new(ParsedProblem {
        io: Some(crate::report::FileIo::default()),
        identity: reference.identity.to_string(),
        url: reference.url.clone(),
        title,
        kind: Some("batch".into()),
        time_ms,
        memory_bytes,
        samples: Vec::new(),
        checker: None,
        attachment: None,
        fetched_at: String::new(),
    })
}
// Decimal arithmetic avoids rounding a fractional millisecond or crossing 2^53.
pub(crate) fn quantity(text: &str, units: &[(&str, u64)]) -> Option<i64> {
    let words: Vec<_> = text.split_ascii_whitespace().collect();
    for pair in words.windows(2) {
        let unit = pair[1].trim_end_matches([';', ',', '.', ')']);
        let Some((_, scale)) = units.iter().find(|(name, _)| *name == unit) else {
            continue;
        };
        let number = pair[0];
        let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
        let fraction = fraction.trim_end_matches('0');
        if whole.is_empty()
            || !whole
                .bytes()
                .chain(fraction.bytes())
                .all(|b| b.is_ascii_digit())
            || fraction.len() > 30
        {
            return None;
        }
        let denominator = 10u128.checked_pow(fraction.len() as u32)?;
        let numerator = whole
            .parse::<u128>()
            .ok()?
            .checked_mul(denominator)?
            .checked_add(if fraction.is_empty() {
                0
            } else {
                fraction.parse().ok()?
            })?;
        let scaled = numerator.checked_mul(u128::from(*scale))?;
        if scaled % denominator != 0 {
            return None;
        }
        let value = scaled / denominator;
        return (value > 0 && value <= (1 << 53)).then_some(value as i64);
    }
    None
}
pub(crate) fn hints(text: &str, tolerance: &[&str], multiple: &[&str], warnings: &mut Vec<String>) {
    let text = collapse(text).to_lowercase();
    if tolerance.iter().any(|s| text.contains(s)) {
        warnings.push("tolerance_hint".into());
    }
    if multiple.iter().any(|s| text.contains(s)) {
        warnings.push("multiple_answers_hint".into());
    }
}
pub(crate) fn member(base: &str, href: &str) -> Result<ProblemRef, Failure> {
    let authority = href
        .split_once(':')
        .map(|(_, rest)| rest)
        .or_else(|| href.starts_with("//").then_some(href));
    if authority.is_some_and(|rest| {
        rest.trim_start_matches(['/', '\\'])
            .split(['/', '\\', '?', '#'])
            .next()
            .unwrap_or("")
            .contains('@')
    }) {
        return Err(fail("parser_failure", "member"));
    }

    let url = Url::parse(base)
        .and_then(|u| u.join(href))
        .map_err(|_| fail("parser_failure", "member"))?;
    match resolve(url.as_str()) {
        Ok(Resolved::Problem(p)) => Ok(p),
        _ => Err(fail("parser_failure", "member")),
    }
}
