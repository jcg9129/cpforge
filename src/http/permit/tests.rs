use super::*;

#[test]
fn constants_and_host_spacing_are_unscaled() {
    assert_eq!(
        (ATTEMPT, FALLBACK, LOCK_WAIT, BUDGET_TIME, REQUESTS),
        (30_000, 90_000, 120_000, 900_000, 200)
    );
    assert_eq!(Host::Codeforces.name(), "codeforces.com");
    assert_eq!(Host::Codeforces.spacing_ms(), 2000);
    assert_eq!(Host::Kattis.name(), "open.kattis.com");
    assert_eq!(Host::Kattis.spacing_ms(), 2000);
    assert_eq!(Host::ProjectEuler.name(), "projecteuler.net");
    assert_eq!(Host::ProjectEuler.spacing_ms(), 5000);
    assert_eq!(Host::Ucup.name(), "contest.ucup.ac");
    assert_eq!(Host::Ucup.spacing_ms(), 2000);
    assert_eq!(Host::Qoj.name(), "qoj.ac");
    assert_eq!(Host::Qoj.spacing_ms(), 2000);
    assert_eq!(Host::Uoj.name(), "uoj.ac");
    assert_eq!(Host::Uoj.spacing_ms(), 2000);
    assert_eq!(Host::Loj.name(), "api.loj.ac");
    assert_eq!(Host::Loj.spacing_ms(), 2000);
    assert_eq!(Host::Boj.name(), "acmicpc.net");
    assert_eq!(Host::Ojuz.name(), "oj.uz");
    assert_eq!(Host::OjuzStatic.name(), "static.oj.uz");
    assert_eq!(Host::Ojuz.spacing_ms(), 2000);
    assert_eq!(Host::OjuzStatic.spacing_ms(), 2000);
    assert_eq!(Host::Eolymp.name(), "eolymp.com");
    assert_eq!(Host::EolympContent.name(), "eolympusercontent.com");
    assert_eq!(Host::Eolymp.spacing_ms(), 2000);
    assert_eq!(Host::EolympContent.spacing_ms(), 2000);
    assert_eq!(Host::Aceptaelreto.name(), "aceptaelreto.com");
    assert_eq!(Host::Aceptaelreto.scheme(), "https");
    assert_eq!(Host::Aceptaelreto.spacing_ms(), 2000);
    assert_eq!(Host::Ecnu.name(), "acm.ecnu.edu.cn");
    assert_eq!(Host::Ecnu.scheme(), "https");
    assert_eq!(Host::Ecnu.spacing_ms(), 2000);
    assert_eq!(Host::KoiStudy.name(), "koistudy.net");
    assert_eq!(Host::KoiStudy.scheme(), "https");
    assert_eq!(Host::KoiStudy.spacing_ms(), 2000);
    assert_eq!(Host::Dotcpp.name(), "www.dotcpp.com");
    assert_eq!(Host::Dotcpp.scheme(), "https");
    assert_eq!(Host::Dotcpp.spacing_ms(), 2000);
    assert_eq!(Host::Infoarena.name(), "infoarena.ro");
    assert_eq!(Host::Infoarena.scheme(), "https");
    assert_eq!(Host::Infoarena.spacing_ms(), 2000);
    assert_eq!(Host::Spoj.name(), "www.spoj.com");
    assert_eq!(Host::Spoj.spacing_ms(), 2000);
    assert_eq!(Host::Boj.spacing_ms(), 2000);
    assert_eq!(Host::Szkopul.name(), "szkopul.edu.pl");
    assert_eq!(Host::Szkopul.spacing_ms(), 2000);
    assert_eq!(Host::Luogu.name(), "www.luogu.com.cn");
    assert_eq!(Host::Luogu.spacing_ms(), 2000);
    assert_eq!(Host::Quera.name(), "quera.org");
    assert_eq!(Host::Quera.spacing_ms(), 2000);
    assert_eq!(Host::Usaco.name(), "usaco.org");
    assert_eq!(Host::Usaco.spacing_ms(), 2000);
    assert_eq!(Host::Timus.name(), "acm.timus.ru");
    assert_eq!(Host::Timus.spacing_ms(), 2000);
    assert_eq!(Host::Dmoj.name(), "dmoj.ca");
    assert_eq!(Host::Dmoj.spacing_ms(), 2000);
    assert_eq!(Host::Mcpt.name(), "mcpt.ca");
    assert_eq!(Host::Mcpt.scheme(), "https");
    assert_eq!(Host::Mcpt.spacing_ms(), 2000);
    assert_eq!(Host::Yukicoder.name(), "yukicoder.me");
    assert_eq!(Host::Yukicoder.spacing_ms(), 2000);
    assert_eq!(Host::AojDescriptions.name(), "judgeapi.u-aizu.ac.jp");
    assert_eq!(Host::AojDescriptions.spacing_ms(), 2000);
    assert_eq!(Host::AojSamples.name(), "judgedat.u-aizu.ac.jp");
    assert_eq!(Host::AojSamples.spacing_ms(), 2000);
    assert_eq!(Host::LibraryCheckerApi.name(), "v3.api.judge.yosupo.jp");
    assert_eq!(Host::LibraryCheckerApi.spacing_ms(), 2000);
    assert_eq!(Host::LibraryCheckerBucket.name(), "storage.googleapis.com");
    assert_eq!(Host::LibraryCheckerBucket.spacing_ms(), 2000);
    assert_eq!(
        (Host::Cses.spacing_ms(), Host::AtCoder.spacing_ms()),
        (1000, 2000)
    );
}

#[test]
fn unfinished_attempts_keep_header_cooldown_and_short_fallback() {
    let timing = Timing::default();
    for pending in [Pending::Request(10_000), Pending::Body(10_000)] {
        for next in [11_000, 130_000, 3_610_000] {
            let mut state = State {
                next,
                written: 11_000,
                pending: Some(pending),
            };
            assert!(state.recover(20_000, &timing));
            assert_eq!(state.next, next.max(100_000));
            assert_eq!(state.pending, None);
            assert!(State::parse(&state.render(), &timing).is_ok());
        }
    }
}

#[test]
fn rollback_preserves_the_duration_at_the_write() {
    let timing = Timing::default();
    for rollback in [3000, 2 * 86_400_000] {
        let written = 3 * 86_400_000;
        let mut state = State {
            written,
            next: written + 3_600_000,
            pending: None,
        };
        assert!(state.recover(written - rollback, &timing));
        assert_eq!(state.next, written - rollback + 3_600_000);
    }
    let mut state = State {
        written: 10_000,
        next: 3_610_000,
        pending: None,
    };
    assert!(!state.recover(1_810_000, &timing));
    assert_eq!(state.next, 3_610_000);
}

#[test]
fn invalid_state_and_future_schema_are_distinct() {
    let timing = Timing::default();
    for bytes in [b"garbage".as_slice(), b"schema = 1\n", b"schema = 1\nwritten_at_ms = 1000\nnext_allowed_at_ms = 999\n", b"schema = 1\nwritten_at_ms = 1000\nnext_allowed_at_ms = 10801000\n", b"schema = 1\nwritten_at_ms = 1000\nnext_allowed_at_ms = 2000\n[pending]\nkind = 'body'\nsince_ms = 2000\n"] {
        assert_eq!(State::parse(bytes, &timing).unwrap_err().reason, "malformed_state");
    }
    assert_eq!(
        State::parse(b"schema = 2\n", &timing).unwrap_err().reason,
        "permit_state"
    );
}

#[test]
fn expiry_merge_is_monotonic() {
    for old in (0..100_000).step_by(997) {
        for term in (0..100_000).step_by(991) {
            let mut state = State {
                next: old,
                written: 0,
                pending: None,
            };
            state.extend(term);
            state.extend(1000);
            assert!(state.next >= old);
            assert_eq!(state.next, old.max(term).max(1000));
        }
    }
}

#[test]
fn cache_override_priority_and_invalid_values() {
    let absolute = std::env::current_dir().unwrap();
    let configured = absolute.join("user-cache");
    assert_eq!(
        cache_base_with(Some(&configured), |_| None).unwrap(),
        configured
    );
    assert_eq!(
        cache_base_with(Some(&configured), |key| (key == "CPF_CACHE_DIR")
            .then(|| absolute.as_os_str().to_owned()))
        .unwrap(),
        absolute
    );
    for value in ["", "relative"] {
        assert_eq!(
            cache_base_with(Some(&configured), |key| (key == "CPF_CACHE_DIR")
                .then(|| value.into()))
            .unwrap_err()
            .reason,
            "permit"
        );
    }
    #[cfg(target_os = "linux")]
    for value in ["", "relative"] {
        let result = cache_base_with(None, |key| match key {
            "XDG_CACHE_HOME" => Some(value.into()),
            "HOME" => Some(absolute.as_os_str().to_owned()),
            _ => None,
        })
        .unwrap();
        assert_eq!(result, absolute.join(".cache").join("cpforge"));
    }
    assert!(cache_base_with(None, |_| None).is_err());
}

#[test]
fn all_refused_linux_filesystems_and_local_types() {
    for kind in [
        0x6969, 0x517b, 0xff534d42, 0xfe534d42, 0x5346414f, 0x00c36400, 0x01021997,
    ] {
        assert!(disk::refused_linux(kind));
    }
    for kind in [0xef53, 0x58465342, 0x9123683e, 0x01021994, 0x65735546] {
        assert!(!disk::refused_linux(kind));
    }
}

#[cfg(feature = "http-test-hooks")]
mod store {
    use super::*;
    use std::{
        fs,
        sync::atomic::{AtomicBool, Ordering},
    };

    struct Directory(PathBuf);
    impl Directory {
        fn new() -> Self {
            // All test artifacts stay below the checkout and are removed on drop.
            let mut random = [0; 16];
            getrandom::fill(&mut random).unwrap();
            let path = std::env::current_dir().unwrap().join(format!(
                ".cpf-test-http-{:032x}",
                u128::from_le_bytes(random)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn state_path(&self) -> PathBuf {
            self.0.join("http").join("cses.fi.next")
        }
        fn seed(&self, state: &State) {
            fs::create_dir(self.0.join("http")).unwrap();
            fs::write(self.state_path(), state.render()).unwrap();
        }
        fn state(&self, timing: &Timing) -> State {
            State::parse(&fs::read(self.state_path()).unwrap(), timing).unwrap()
        }
    }
    impl Drop for Directory {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
    fn timing() -> Timing {
        Timing {
            test: TestTiming {
                divisor: 10,
                ..TestTiming::default()
            },
        }
    }
    fn deadline() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    #[tokio::test]
    async fn reservation_headers_and_outcome_persist_their_own_spacing() {
        let directory = Directory::new();
        let timing = timing();
        let store = PermitStore::new(directory.0.clone(), timing.clone());
        let cancel = CancelToken::new();
        let mut permit = store
            .acquire(Host::Cses, deadline(), &cancel)
            .await
            .unwrap();
        let state = directory.state(&timing);
        assert_eq!(state.pending, Some(Pending::Request(state.written)));
        assert_eq!(state.next, state.written + 100);
        let since = state.written;
        let expiry = timing.now() + 500;
        permit.headers(Some(expiry)).unwrap();
        let state = directory.state(&timing);
        assert_eq!(state.pending, Some(Pending::Body(since)));
        assert_eq!(state.next, expiry.max(state.written + 100));
        let end = timing.now();
        permit.finish(end, Some(800), Some(end + 6000), false);
        let state = directory.state(&timing);
        assert_eq!(state.pending, None);
        assert_eq!(
            state.next,
            (end + 6000)
                .max(end + 800)
                .max(expiry)
                .max(state.written + 100)
        );
        drop(permit);
        assert!(store.take_warnings().is_empty());
    }

    #[tokio::test]
    async fn dropped_attempt_recovers_to_short_fallback_before_any_new_reservation() {
        let directory = Directory::new();
        let timing = timing();
        let store = PermitStore::new(directory.0.clone(), timing.clone());
        let cancel = CancelToken::new();
        let permit = store
            .acquire(Host::Cses, deadline(), &cancel)
            .await
            .unwrap();
        let since = permit.since;
        drop(permit); // A process death also releases the OS lock, leaving pending.
        let other = PermitStore::new(directory.0.clone(), timing.clone());
        let error = other
            .acquire(Host::Cses, deadline(), &cancel)
            .await
            .unwrap_err();
        assert_eq!(error, Failure::rate(since + 9000));
        assert_eq!(directory.state(&timing).pending, None);
        assert_eq!(directory.state(&timing).next, since + 9000);
    }

    #[tokio::test]
    async fn header_failure_keeps_reservation_and_poisoned_host_does_no_more_writes() {
        let directory = Directory::new();
        let mut timing = timing();
        let fail = Arc::new(AtomicBool::new(false));
        timing.test.fail_writes = Some(fail.clone());
        let store = PermitStore::new(directory.0.clone(), timing.clone());
        let cancel = CancelToken::new();
        let mut permit = store
            .acquire(Host::Cses, deadline(), &cancel)
            .await
            .unwrap();
        let original = fs::read(directory.state_path()).unwrap();
        fail.store(true, Ordering::SeqCst);
        let expiry = timing.now() + 360_000;
        assert_eq!(permit.headers(Some(expiry)).unwrap_err().reason, "permit");
        permit.finish(timing.now(), None, None, false);
        drop(permit);
        fail.store(false, Ordering::SeqCst);
        assert_eq!(
            store
                .acquire(Host::Cses, deadline(), &cancel)
                .await
                .unwrap_err()
                .reason,
            "permit"
        );
        assert!(fs::read(directory.state_path()).unwrap() == original);
        assert_eq!(
            store.take_warnings(),
            vec![Warning::CooldownNotPersisted {
                host: "cses.fi",
                retry_at_ms: expiry
            }]
        );
    }

    #[tokio::test]
    async fn outcome_failure_retains_body_pending_but_sync_failure_is_only_a_warning() {
        let directory = Directory::new();
        let mut timing = timing();
        let fail = Arc::new(AtomicBool::new(false));
        timing.test.fail_writes = Some(fail.clone());
        timing.test.fail_sync = true;
        let store = PermitStore::new(directory.0.clone(), timing.clone());
        let cancel = CancelToken::new();
        let mut permit = store
            .acquire(Host::Cses, deadline(), &cancel)
            .await
            .unwrap();
        permit.headers(None).unwrap();
        let original = fs::read(directory.state_path()).unwrap();
        fail.store(true, Ordering::SeqCst);
        permit.finish(timing.now(), None, None, false);
        drop(permit);
        assert!(fs::read(directory.state_path()).unwrap() == original);
        assert!(matches!(
            directory.state(&timing).pending,
            Some(Pending::Body(_))
        ));
        assert_eq!(store.take_warnings().len(), 2);
    }

    #[tokio::test]
    async fn cancellation_before_and_after_headers_clears_pending_conservatively() {
        for headers in [false, true] {
            let directory = Directory::new();
            let timing = timing();
            let store = PermitStore::new(directory.0.clone(), timing.clone());
            let cancel = CancelToken::new();
            let mut permit = store
                .acquire(Host::Cses, deadline(), &cancel)
                .await
                .unwrap();
            let since = permit.since;
            let expiry = timing.now() + 3000;
            if headers {
                permit.headers(Some(expiry)).unwrap();
            }
            cancel.cancel();
            permit.finish(timing.now(), None, None, true);
            let state = directory.state(&timing);
            assert_eq!(state.pending, None);
            assert_eq!(
                state.next,
                if headers {
                    expiry.max(state.written + 100)
                } else {
                    (since + 9000).max(state.written + 100)
                }
            );
        }
    }

    #[tokio::test]
    async fn cancellation_and_budget_bound_spacing_and_lock_waits() {
        let directory = Directory::new();
        let timing = timing();
        let now = timing.now();
        directory.seed(&State {
            next: now + 3000,
            written: now,
            pending: None,
        });
        let store = PermitStore::new(directory.0.clone(), timing.clone());
        let cancel = CancelToken::new();
        let cancel_later = cancel.clone();
        let operation = async {
            let trigger = async move {
                tokio::time::sleep(Duration::from_millis(20)).await;
                cancel_later.cancel();
            };
            let acquire = store.acquire(Host::Cses, deadline(), &cancel);
            let (result, ()) = tokio::join!(acquire, trigger);
            assert_eq!(result.unwrap_err().class, "cancelled");
        };
        tokio::time::timeout(Duration::from_secs(1), operation)
            .await
            .unwrap();
        let cancel = CancelToken::new();
        assert_eq!(
            store
                .acquire(
                    Host::Cses,
                    Instant::now() + Duration::from_millis(50),
                    &cancel
                )
                .await
                .unwrap_err()
                .reason,
            "budget"
        );
        fs::remove_file(directory.state_path()).unwrap();
        let permit = store
            .acquire(Host::Cses, deadline(), &cancel)
            .await
            .unwrap();
        let error = tokio::time::timeout(
            Duration::from_secs(1),
            store.acquire(
                Host::Cses,
                Instant::now() + Duration::from_millis(50),
                &cancel,
            ),
        )
        .await
        .unwrap()
        .unwrap_err();
        assert_eq!(error.reason, "budget");
        drop(permit);
    }

    #[tokio::test]
    async fn malformed_state_is_repaired_but_future_schema_is_never_replaced() {
        for original in [b"bad state".as_slice(), b"schema = 2\n"] {
            let directory = Directory::new();
            let timing = timing();
            fs::create_dir(directory.0.join("http")).unwrap();
            fs::write(directory.state_path(), original).unwrap();
            let store = PermitStore::new(directory.0.clone(), timing.clone());
            let cancel = CancelToken::new();
            let before = timing.now();
            let error = store
                .acquire(Host::Cses, deadline(), &cancel)
                .await
                .unwrap_err();
            if original == b"bad state" {
                assert_eq!(error.class, "rate_limited");
                let state = directory.state(&timing);
                assert!(state.next >= before + 9000 && state.next <= timing.now() + 9000);
            } else {
                assert_eq!(error.reason, "permit_state");
                assert!(fs::read(directory.state_path()).unwrap() == original);
            }
        }
    }

    #[tokio::test]
    async fn directory_lock_and_refused_filesystem_fail_closed() {
        let directory = Directory::new();
        fs::create_dir(directory.0.join("http")).unwrap();
        fs::create_dir(directory.0.join("http").join("cses.fi.lock")).unwrap();
        let cancel = CancelToken::new();
        let store = PermitStore::new(directory.0.clone(), timing());
        assert_eq!(
            store
                .acquire(Host::Cses, deadline(), &cancel)
                .await
                .unwrap_err()
                .reason,
            "permit"
        );
        assert!(!directory.state_path().exists());
        let mut timing = timing();
        timing.test.refuse_filesystem = true;
        let store = PermitStore::new(directory.0.clone(), timing);
        assert_eq!(
            store
                .acquire(Host::Cses, deadline(), &cancel)
                .await
                .unwrap_err()
                .reason,
            "permit_fs"
        );
    }
    #[tokio::test]
    async fn persisted_cooldown_refusal_and_short_wait_use_the_same_state() {
        let directory = Directory::new();
        let timing = timing();
        let now = timing.now();
        directory.seed(&State {
            next: now + 6100,
            written: now,
            pending: None,
        });
        let store = PermitStore::new(directory.0.clone(), timing.clone());
        let cancel = CancelToken::new();
        let original = fs::read(directory.state_path()).unwrap();
        assert_eq!(
            store
                .acquire(Host::Cses, deadline(), &cancel)
                .await
                .unwrap_err(),
            Failure::rate(now + 6100)
        );
        assert!(fs::read(directory.state_path()).unwrap() == original);
        let next = timing.now() + 100;
        fs::write(
            directory.state_path(),
            State {
                next,
                written: timing.now(),
                pending: None,
            }
            .render(),
        )
        .unwrap();
        let permit = tokio::time::timeout(
            Duration::from_secs(1),
            store.acquire(Host::Cses, deadline(), &cancel),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(permit.since >= next);
    }

    #[tokio::test]
    async fn reservation_failure_leaves_no_marker_and_delayed_send_expires() {
        let directory = Directory::new();
        let mut timing = timing();
        let fail = Arc::new(AtomicBool::new(true));
        timing.test.fail_writes = Some(fail.clone());
        let store = PermitStore::new(directory.0.clone(), timing.clone());
        let cancel = CancelToken::new();
        assert_eq!(
            store
                .acquire(Host::Cses, deadline(), &cancel)
                .await
                .unwrap_err()
                .reason,
            "permit"
        );
        assert!(!directory.state_path().exists());
        fail.store(false, Ordering::SeqCst);
        let other = PermitStore::new(directory.0.clone(), timing.clone());
        let mut permit = other
            .acquire(Host::Cses, deadline(), &cancel)
            .await
            .unwrap();
        permit.start = Instant::now() - timing.duration(ATTEMPT);
        let budget = deadline();
        let attempt = permit.deadline(budget);
        assert_eq!(
            permit
                .before_send(budget, attempt, &cancel)
                .unwrap_err()
                .reason,
            "timeout"
        );
        // In-process replay uses the invocation budget as its only deadline,
        // including when scheduling has already exhausted the attempt deadline.
        let replay = crate::http::test_hooks::Transport::replay(
            crate::http::test_hooks::Replay::new(Vec::new()),
        )
        .unwrap();
        permit
            .before_send(budget, replay.attempt_deadline(attempt, budget), &cancel)
            .unwrap();
    }
}

#[test]
fn c34_courtesy_uses_separate_two_second_hosts() {
    for (host, name) in [
        (Host::Acmp, "acmp.ru"),
        (Host::Laptrinhonline, "laptrinhonline.club"),
        (Host::Mcpt, "mcpt.ca"),
        (Host::Husc, "coder.husc.edu.vn"),
        (Host::Jutge, "jutge.org"),
        (Host::Algotester, "algotester.com"),
        (Host::Tioj, "tioj.ck.tp.edu.tw"),
        (Host::KoiStudy, "koistudy.net"),
        (Host::Ntucpc, "oj.ntucpc.org"),
        (Host::Nthu, "acm.cs.nthu.edu.tw"),
        (Host::Nzoi, "train.nzoi.org.nz"),
        (Host::Toph, "toph.co"),
        (Host::Matcom, "matcomgrader.com"),
        (Host::CodeChef, "www.codechef.com"),
        (Host::ZeroJudge, "zerojudge.tw"),
    ] {
        assert_eq!(host.name(), name);
        assert_eq!(host.spacing_ms(), 2000);
    }
}

#[test]
fn poj_declares_the_only_plain_http_host_and_two_second_spacing() {
    assert_eq!(Host::Poj.name(), "poj.org");
    assert_eq!(Host::Poj.scheme(), "http");
    assert_eq!(Host::Poj.spacing_ms(), 2000);
    assert_eq!(Host::Timus.scheme(), "https");
}

#[test]
fn informatics_obeys_ten_second_robots_crawl_delay() {
    assert_eq!(Host::Informatics.name(), "informatics.msk.ru");
    assert_eq!(Host::Informatics.scheme(), "https");
    assert_eq!(Host::Informatics.spacing_ms(), 10_000);
}
