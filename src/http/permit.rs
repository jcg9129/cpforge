//! One lock and durable reservation for every wire request, including hops.
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs::File,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{sync::OwnedMutexGuard, time::Instant};

use super::{Failure, Warning};
use crate::{storage::http as disk, supervisor::CancelToken};

pub const ATTEMPT: u64 = 30_000;
pub const FALLBACK: u64 = ATTEMPT + 60_000;
pub const LOCK_WAIT: u64 = 120_000;
pub const BUDGET_TIME: u64 = 900_000;
pub const REQUESTS: u32 = 200;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Host {
    AtCoder,
    Codeforces,
    Kattis,
    Yukicoder,
    Dmoj,
    Timus,
    Poj,
    HackerEarth,
    HackerRank,
    Algotester,
    Infoarena,
    Dotcpp,
    KoiStudy,
    Ecnu,
    Aceptaelreto,
    Jutge,
    Laptrinhonline,
    Mcpt,
    Husc,
    Acmp,
    Usaco,
    ProjectEuler,
    Qoj,
    Ucup,
    Uoj,
    Loj,
    Luogu,
    Quera,
    Eolymp,
    EolympContent,
    Ojuz,
    OjuzStatic,
    Szkopul,
    Boj,
    Spoj,
    Tioj,
    Ntucpc,
    Nthu,
    Nzoi,
    Toph,
    Matcom,
    CodeChef,
    ZeroJudge,
    Informatics,
    AojDescriptions,
    AojSamples,
    LibraryCheckerApi,
    LibraryCheckerBucket,
    Cses,
}
impl Host {
    /// Per-adapter transport declaration; POJ is the sole HTTP exception.
    pub fn scheme(self) -> &'static str {
        if self == Self::Poj { "http" } else { "https" }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::AtCoder => "atcoder.jp",
            Self::Codeforces => "codeforces.com",
            Self::Kattis => "open.kattis.com",
            Self::Yukicoder => "yukicoder.me",
            Self::Dmoj => "dmoj.ca",
            Self::Poj => "poj.org",
            Self::HackerRank => "www.hackerrank.com",
            Self::HackerEarth => "www.hackerearth.com",
            Self::Algotester => "algotester.com",
            Self::Infoarena => "infoarena.ro",
            Self::Dotcpp => "www.dotcpp.com",
            Self::KoiStudy => "koistudy.net",
            Self::Ecnu => "acm.ecnu.edu.cn",
            Self::Jutge => "jutge.org",
            Self::Aceptaelreto => "aceptaelreto.com",
            Self::Laptrinhonline => "laptrinhonline.club",
            Self::Mcpt => "mcpt.ca",
            Self::Husc => "coder.husc.edu.vn",
            Self::Timus => "acm.timus.ru",
            Self::Acmp => "acmp.ru",
            Self::Usaco => "usaco.org",
            Self::ProjectEuler => "projecteuler.net",
            Self::Qoj => "qoj.ac",
            Self::Ucup => "contest.ucup.ac",
            Self::Uoj => "uoj.ac",
            Self::Loj => "api.loj.ac",
            Self::Boj => "acmicpc.net",
            Self::Tioj => "tioj.ck.tp.edu.tw",
            Self::Ntucpc => "oj.ntucpc.org",
            Self::Nthu => "acm.cs.nthu.edu.tw",
            Self::Nzoi => "train.nzoi.org.nz",
            Self::Toph => "toph.co",
            Self::Matcom => "matcomgrader.com",
            Self::CodeChef => "www.codechef.com",
            Self::ZeroJudge => "zerojudge.tw",
            Self::Informatics => "informatics.msk.ru",
            Self::Spoj => "www.spoj.com",
            Self::Szkopul => "szkopul.edu.pl",
            Self::Eolymp => "eolymp.com",
            Self::Ojuz => "oj.uz",
            Self::OjuzStatic => "static.oj.uz",
            Self::EolympContent => "eolympusercontent.com",
            Self::Luogu => "www.luogu.com.cn",
            Self::Quera => "quera.org",
            Self::AojDescriptions => "judgeapi.u-aizu.ac.jp",
            Self::AojSamples => "judgedat.u-aizu.ac.jp",
            Self::LibraryCheckerApi => "v3.api.judge.yosupo.jp",
            Self::LibraryCheckerBucket => "storage.googleapis.com",
            Self::Cses => "cses.fi",
        }
    }
    pub fn spacing_ms(self) -> u64 {
        match self {
            Self::AtCoder
            | Self::Codeforces
            | Self::Kattis
            | Self::Dmoj
            | Self::Uoj
            | Self::Qoj
            | Self::Ucup
            | Self::Loj
            | Self::Boj
            | Self::Spoj
            | Self::Tioj
            | Self::Nthu
            | Self::Ntucpc
            | Self::Toph
            | Self::Matcom
            | Self::Nzoi
            | Self::CodeChef
            | Self::ZeroJudge
            | Self::Szkopul
            | Self::Eolymp
            | Self::Ojuz
            | Self::OjuzStatic
            | Self::EolympContent
            | Self::Luogu
            | Self::Quera
            | Self::Usaco
            | Self::Acmp
            | Self::Jutge
            | Self::Aceptaelreto
            | Self::Ecnu
            | Self::KoiStudy
            | Self::Dotcpp
            | Self::Infoarena
            | Self::HackerRank
            | Self::HackerEarth
            | Self::Poj
            | Self::Algotester
            | Self::Husc
            | Self::Laptrinhonline
            | Self::Mcpt
            | Self::Timus
            | Self::Yukicoder
            | Self::AojDescriptions
            | Self::AojSamples
            | Self::LibraryCheckerApi
            | Self::LibraryCheckerBucket => 2000,
            Self::Cses => 1000,
            Self::ProjectEuler => 5000,
            Self::Informatics => 10_000,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Timing {
    #[cfg(feature = "http-test-hooks")]
    pub test: TestTiming,
}

/// A test barrier called with a point name.
#[cfg(feature = "http-test-hooks")]
pub type TestBarrier = Arc<dyn Fn(&str) + Send + Sync>;
/// A test recorder called with a sample name and its wall-clock value.
#[cfg(feature = "http-test-hooks")]
pub type TestRecorder = Arc<dyn Fn(&str, u64) + Send + Sync>;

#[cfg(feature = "http-test-hooks")]
#[derive(Clone, Default)]
pub struct TestTiming {
    pub diagnostics: super::test_hooks::Diagnostics,
    /// Integration fixtures use ten; zero means production time.
    pub divisor: u32,
    /// Spacing fixtures accelerate waits, without turning runner scheduling or
    /// durable permit writes into an artificially short timeout test.
    pub unscaled_timeouts: bool,
    /// Binary replays keep fast waits but allow time for durable transactions.
    pub budget: Option<Duration>,
    pub wall_offset_ms: Option<Arc<std::sync::atomic::AtomicI64>>,
    /// Anchor permit wall time to Tokio time for paused-clock replay fixtures.
    pub clock: Option<(u64, Instant)>,
    pub barrier: Option<TestBarrier>,
    /// Exact wall-clock samples used in expiry calculations, not later reads.
    pub record: Option<TestRecorder>,
    pub refuse_filesystem: bool,
    pub filesystem: Option<TestFilesystem>,
    pub fail_writes: Option<Arc<std::sync::atomic::AtomicBool>>,
    pub fail_sync: bool,
}
#[cfg(feature = "http-test-hooks")]
#[derive(Clone, Copy, Debug)]
pub enum TestFilesystem {
    Linux(u64),
    MacOs(&'static str),
    Windows { remote: bool, unc: bool },
}
#[cfg(feature = "http-test-hooks")]
impl TestFilesystem {
    fn refused(self) -> bool {
        match self {
            Self::Linux(kind) => disk::refused_linux(kind),
            Self::MacOs(name) => disk::refused_macos(name.as_bytes()),
            Self::Windows { remote, unc } => disk::refused_windows(remote, unc),
        }
    }
}
#[cfg(feature = "http-test-hooks")]
impl std::fmt::Debug for TestTiming {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestTiming")
            .field("divisor", &self.divisor)
            .finish_non_exhaustive()
    }
}
impl Timing {
    pub(crate) fn ms(&self, milliseconds: u64) -> u64 {
        #[cfg(feature = "http-test-hooks")]
        {
            milliseconds / u64::from(self.test.divisor.max(1))
        }
        #[cfg(not(feature = "http-test-hooks"))]
        {
            milliseconds
        }
    }
    pub(crate) fn duration(&self, milliseconds: u64) -> Duration {
        Duration::from_millis(self.ms(milliseconds))
    }
    pub(crate) fn timeout(&self, milliseconds: u64) -> Duration {
        #[cfg(feature = "http-test-hooks")]
        if self.test.unscaled_timeouts {
            return Duration::from_millis(milliseconds);
        }
        self.duration(milliseconds)
    }
    pub(crate) fn budget(&self) -> Duration {
        #[cfg(feature = "http-test-hooks")]
        if let Some(budget) = self.test.budget {
            return budget;
        }
        self.timeout(BUDGET_TIME)
    }
    pub(crate) fn now(&self) -> u64 {
        #[cfg(feature = "http-test-hooks")]
        if let Some((wall, start)) = self.test.clock {
            return wall.saturating_add(start.elapsed().as_millis().min(u64::MAX as u128) as u64);
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .min(i64::MAX as u128) as u64;
        #[cfg(feature = "http-test-hooks")]
        if let Some(offset) = &self.test.wall_offset_ms {
            return now.saturating_add_signed(offset.load(std::sync::atomic::Ordering::SeqCst));
        }
        now
    }
    pub(crate) fn record(&self, _name: &str, _at: u64) {
        #[cfg(feature = "http-test-hooks")]
        if let Some(record) = &self.test.record {
            record(_name, _at);
        }
    }
    pub(crate) fn point(&self, _name: &str) {
        #[cfg(feature = "http-test-hooks")]
        if let Some(barrier) = &self.test.barrier {
            barrier(_name);
        }
    }
}

/// Resolve without mutating the environment. `configured` is the user layer.
pub fn cache_base(configured: Option<&Path>) -> Result<PathBuf, Failure> {
    cache_base_with(configured, |name| std::env::var_os(name))
}
pub(crate) fn cache_base_with(
    configured: Option<&Path>,
    mut env: impl FnMut(&str) -> Option<OsString>,
) -> Result<PathBuf, Failure> {
    fn absolute(value: OsString) -> Result<PathBuf, Failure> {
        let path = PathBuf::from(value);
        if path.is_absolute() {
            Ok(path)
        } else {
            Err(Failure::network("permit"))
        }
    }
    if let Some(value) = env("CPF_CACHE_DIR") {
        return absolute(value);
    }
    if let Some(value) = configured {
        return absolute(value.as_os_str().to_owned());
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(value) = env("XDG_CACHE_HOME").filter(|value| Path::new(value).is_absolute()) {
            return Ok(PathBuf::from(value).join("cpforge"));
        }
        Ok(
            absolute(env("HOME").ok_or_else(|| Failure::network("permit"))?)?
                .join(".cache")
                .join("cpforge"),
        )
    }
    #[cfg(target_os = "macos")]
    {
        Ok(
            absolute(env("HOME").ok_or_else(|| Failure::network("permit"))?)?
                .join("Library")
                .join("Caches")
                .join("cpforge"),
        )
    }
    #[cfg(windows)]
    {
        Ok(
            absolute(env("LOCALAPPDATA").ok_or_else(|| Failure::network("permit"))?)?
                .join("cpforge"),
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Pending {
    Request(u64),
    Body(u64),
}
impl Pending {
    fn since(self) -> u64 {
        match self {
            Self::Request(since) | Self::Body(since) => since,
        }
    }
}
#[derive(Clone, Debug, Default)]
struct State {
    next: u64,
    written: u64,
    pending: Option<Pending>,
}
impl State {
    fn parse(bytes: &[u8], timing: &Timing) -> Result<Self, Failure> {
        let bad = || Failure::network("malformed_state");
        if bytes.len() > 4096 {
            return Err(bad());
        }
        let doc: toml_edit::DocumentMut = std::str::from_utf8(bytes)
            .map_err(|_| bad())?
            .parse()
            .map_err(|_| bad())?;
        let schema = doc
            .get("schema")
            .and_then(toml_edit::Item::as_integer)
            .ok_or_else(bad)?;
        if schema > 1 {
            return Err(Failure::network("permit_state"));
        }
        if schema != 1 {
            return Err(bad());
        }
        let number = |item: Option<&toml_edit::Item>| {
            item.and_then(toml_edit::Item::as_integer)
                .and_then(|n| u64::try_from(n).ok())
                .ok_or_else(bad)
        };
        let next = number(doc.get("next_allowed_at_ms"))?;
        let written = number(doc.get("written_at_ms"))?;
        let pending = if let Some(value) = doc.get("pending") {
            let since = number(value.get("since_ms"))?;
            if since > written {
                return Err(bad());
            }
            Some(match value.get("kind").and_then(toml_edit::Item::as_str) {
                Some("request") => Pending::Request(since),
                Some("body") => Pending::Body(since),
                _ => return Err(bad()),
            })
        } else {
            None
        };
        if next < written || next > written.saturating_add(timing.ms(3_600_000 + FALLBACK + 2000)) {
            return Err(bad());
        }
        Ok(Self {
            next,
            written,
            pending,
        })
    }
    fn recover(&mut self, now: u64, timing: &Timing) -> bool {
        let mut changed = false;
        if let Some(pending) = self.pending.take() {
            self.next = self
                .next
                .max(pending.since().saturating_add(timing.ms(FALLBACK)));
            changed = true;
        }
        if now.saturating_add(timing.ms(1000)) < self.written {
            self.next = now.saturating_add(self.next.saturating_sub(self.written));
            self.written = now;
            changed = true;
        }
        changed
    }
    fn extend(&mut self, expiry: u64) {
        self.next = self.next.max(expiry);
    }
    fn render(&self) -> Vec<u8> {
        let mut text = format!(
            "schema = 1\nnext_allowed_at_ms = {}\nwritten_at_ms = {}\n",
            self.next, self.written
        );
        if let Some(pending) = self.pending {
            let kind = match pending {
                Pending::Request(_) => "request",
                Pending::Body(_) => "body",
            };
            text.push_str(&format!(
                "[pending]\nkind = \"{kind}\"\nsince_ms = {}\n",
                pending.since()
            ));
        }
        text.into_bytes()
    }
}

type Registry = HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>;
static LOCAL: OnceLock<Mutex<Registry>> = OnceLock::new();

#[derive(Debug)]
pub struct PermitStore {
    base: PathBuf,
    pub timing: Timing,
    blocked: Mutex<HashSet<&'static str>>,
    warnings: Mutex<Vec<Warning>>,
}
impl PermitStore {
    pub fn new(base: PathBuf, timing: Timing) -> Self {
        Self {
            base,
            timing,
            blocked: Mutex::default(),
            warnings: Mutex::default(),
        }
    }
    pub fn take_warnings(&self) -> Vec<Warning> {
        std::mem::take(&mut *self.warnings.lock().unwrap_or_else(|p| p.into_inner()))
    }
    pub(crate) async fn acquire(
        &self,
        host: Host,
        deadline: Instant,
        cancel: &CancelToken,
    ) -> Result<Permit<'_>, Failure> {
        check(deadline, cancel)?;
        if self
            .blocked
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(host.name())
        {
            return Err(Failure::network("permit"));
        }
        let root = disk::directory(&self.base).map_err(|_| Failure::network("permit"))?;
        #[cfg(feature = "http-test-hooks")]
        if self.timing.test.refuse_filesystem
            || self
                .timing
                .test
                .filesystem
                .is_some_and(TestFilesystem::refused)
        {
            return Err(Failure::network("permit_fs"));
        }
        if disk::refused_filesystem(&root).map_err(|_| Failure::network("permit"))? {
            return Err(Failure::network("permit_fs"));
        }
        let path = root.join(format!("{}.lock", host.name()));
        let local = LOCAL
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(path.clone())
            .or_default()
            .clone();
        let lock_deadline = (Instant::now() + self.timing.timeout(LOCK_WAIT)).min(deadline);
        let local = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(Failure::cancelled()),
            _ = tokio::time::sleep_until(lock_deadline) => return Err(lock_expiry(deadline)),
            guard = local.lock_owned() => guard,
        };
        let file = disk::open_lock(&path).map_err(|_| Failure::network("permit"))?;
        loop {
            check(deadline, cancel)?;
            if Instant::now() >= lock_deadline {
                return Err(lock_expiry(deadline));
            }
            if disk::try_lock(&file, &path).map_err(|_| Failure::network("permit"))? {
                break;
            }
            wait(
                (Instant::now() + self.timing.duration(50)).min(lock_deadline),
                deadline,
                cancel,
            )
            .await?;
        }
        if self
            .blocked
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(host.name())
        {
            disk::unlock(&file);
            return Err(Failure::network("permit"));
        }
        let mut permit = Permit {
            store: self,
            root,
            file,
            _local: local,
            host,
            state: State::default(),
            start: Instant::now(),
            since: 0,
            header_expiry: None,
            failed: false,
        };
        let bytes = disk::read(&permit.root, &permit.state_path())
            .map_err(|_| Failure::network("permit"))?;
        let now = self.timing.now();
        let (mut state, mut changed) = match bytes {
            None => (State::default(), false),
            Some(bytes) => match State::parse(&bytes, &self.timing) {
                Ok(state) => (state, false),
                Err(error) if error.reason == "permit_state" => return Err(error),
                Err(_) => (
                    State {
                        next: now.saturating_add(self.timing.ms(FALLBACK)),
                        written: now,
                        pending: None,
                    },
                    true,
                ),
            },
        };
        changed |= state.recover(now, &self.timing);
        permit.state = state;
        let remaining = permit.state.next.saturating_sub(now);
        if remaining > self.timing.ms(60_000) {
            if changed {
                permit.write(None)?;
            }
            return Err(Failure::rate(permit.state.next));
        }
        if remaining != 0 {
            let until = Instant::now() + Duration::from_millis(remaining);
            let result = wait(until, deadline, cancel).await;
            if let Err(error) = result {
                if changed {
                    let written = permit.write(None);
                    if error.class != "cancelled" {
                        written?;
                    }
                }
                return Err(error);
            }
        }
        if let Err(error) = check(deadline, cancel) {
            if changed {
                let _ = permit.write(None);
            }
            return Err(error);
        }
        // t_start is sampled in the rendering callback, at the reservation.
        permit.write(Some(Pending::Request(0)))?;
        self.timing.point("http.after_reserve");
        Ok(permit)
    }
}

#[derive(Debug)]
pub(crate) struct Permit<'a> {
    store: &'a PermitStore,
    root: PathBuf,
    file: File,
    _local: OwnedMutexGuard<()>,
    host: Host,
    state: State,
    pub(crate) start: Instant,
    since: u64,
    header_expiry: Option<u64>,
    failed: bool,
}
impl Permit<'_> {
    fn state_path(&self) -> PathBuf {
        self.root.join(format!("{}.next", self.host.name()))
    }
    fn write(&mut self, pending: Option<Pending>) -> Result<(), Failure> {
        if self.failed {
            return Err(Failure::network("permit"));
        }
        let path = self.state_path();
        let tries = if self.since == 0 { 1 } else { 3 };
        for _ in 0..tries {
            self.store.timing.point("http.write_try");
            #[cfg(feature = "http-test-hooks")]
            if self
                .store
                .timing
                .test
                .fail_writes
                .as_ref()
                .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::SeqCst))
            {
                continue;
            }
            let result = disk::replace(&self.root, &path, || {
                let now = self.store.timing.now().max(self.state.written);
                if matches!(pending, Some(Pending::Request(0))) && self.since == 0 {
                    self.since = now;
                    self.start = Instant::now();
                    self.store.timing.record("http.t_start", now);
                }
                self.state.written = now;
                self.state
                    .extend(now.saturating_add(self.store.timing.ms(self.host.spacing_ms())));
                self.state.pending = match pending {
                    Some(Pending::Request(0)) => Some(Pending::Request(self.since)),
                    other => other,
                };
                match pending {
                    Some(Pending::Body(_)) => self.store.timing.record("http.t_wh", now),
                    None => self.store.timing.record("http.t_wo", now),
                    Some(Pending::Request(_)) => {}
                }
                self.state.render()
            });
            if let Ok(uncertain) = result {
                #[cfg(feature = "http-test-hooks")]
                let uncertain = uncertain || self.store.timing.test.fail_sync;
                if uncertain {
                    self.store
                        .warnings
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .push(Warning::DurabilityUncertain {
                            host: self.host.name(),
                        });
                }
                return Ok(());
            }
        }
        self.failed = true;
        self.store
            .blocked
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(self.host.name());
        Err(Failure::network("permit"))
    }
    pub(crate) fn failed(&self) -> bool {
        self.failed
    }
    pub(crate) fn deadline(&self, budget: Instant) -> Instant {
        (self.start + self.store.timing.timeout(ATTEMPT)).min(budget)
    }
    /// Use the transport's selected attempt deadline here as well as during
    /// receipt and decoding, so replay cannot expire before consuming its entry.
    pub(crate) fn before_send(
        &self,
        budget: Instant,
        attempt: Instant,
        cancel: &CancelToken,
    ) -> Result<(), Failure> {
        self.store.timing.point("http.before_send");
        check(budget, cancel)?;
        if attempt < budget && Instant::now() >= attempt {
            return Err(Failure::network("timeout"));
        }
        Ok(())
    }
    /// Must be called immediately upon receipt of headers, without an await.
    pub(crate) fn headers(&mut self, expiry: Option<u64>) -> Result<(), Failure> {
        self.store.timing.point("http.after_headers");
        self.header_expiry = expiry;
        if let Some(expiry) = expiry {
            self.state.extend(expiry);
        }
        self.store.timing.point("http.before_header_write");
        let result = self.write(Some(Pending::Body(self.since)));
        if result.is_err() {
            self.warn_cooldown(expiry);
        }
        self.store.timing.point("http.after_header_write");
        result
    }
    fn warn_cooldown(&self, expiry: Option<u64>) {
        if let Some(retry_at_ms) = expiry {
            self.store
                .warnings
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(Warning::CooldownNotPersisted {
                    host: self.host.name(),
                    retry_at_ms,
                });
        }
    }
    pub(crate) fn finish(
        &mut self,
        end: u64,
        backoff: Option<u64>,
        body_expiry: Option<u64>,
        cancelled: bool,
    ) {
        self.store.timing.point("http.after_classify");
        if self.failed {
            return;
        }
        if let Some(expiry) = body_expiry {
            self.state.extend(expiry);
        }
        if let Some(backoff) = backoff {
            self.state.extend(end.saturating_add(backoff));
        }
        if cancelled && matches!(self.state.pending, Some(Pending::Request(_))) {
            self.state.next = self
                .state
                .next
                .max(self.since.saturating_add(self.store.timing.ms(FALLBACK)));
        }
        self.store.timing.point("http.before_outcome_write");
        if self.write(None).is_err() {
            self.warn_cooldown(body_expiry.into_iter().chain(self.header_expiry).max());
        }
        self.store.timing.point("http.after_outcome_write");
    }
}
impl Drop for Permit<'_> {
    fn drop(&mut self) {
        disk::unlock(&self.file);
    }
}

pub(crate) fn check(deadline: Instant, cancel: &CancelToken) -> Result<(), Failure> {
    if cancel.is_cancelled() {
        Err(Failure::cancelled())
    } else if Instant::now() >= deadline {
        Err(Failure::network("budget"))
    } else {
        Ok(())
    }
}
fn lock_expiry(deadline: Instant) -> Failure {
    Failure::network(if Instant::now() >= deadline {
        "budget"
    } else {
        "permit_busy"
    })
}
pub(crate) async fn wait(
    until: Instant,
    deadline: Instant,
    cancel: &CancelToken,
) -> Result<(), Failure> {
    check(deadline, cancel)?;
    if until > deadline {
        return Err(Failure::network("budget"));
    }
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(Failure::cancelled()),
        _ = tokio::time::sleep_until(until) => check(deadline, cancel),
    }
}

#[cfg(test)]
mod tests;
