use super::*;

#[test]
fn tls_errors_survive_nested_io_payloads() {
    for error in [
        rustls::Error::NoApplicationProtocol,
        rustls::Error::AlertReceived(rustls::AlertDescription::NoApplicationProtocol),
        rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer),
    ] {
        assert_eq!(transport_source_reason(&error), "tls");
        let io = std::io::Error::new(std::io::ErrorKind::InvalidData, error);
        assert_eq!(transport_source_reason(&io), "tls");
        // The pinned hyper-rustls connector adds this outer I/O wrapper.
        let outer = std::io::Error::other(io);
        assert_eq!(transport_source_reason(&outer), "tls");
        assert!(!retryable(&Failure::network(transport_source_reason(
            &outer
        ))));
    }
}

#[test]
fn socket_errors_are_classified_by_type_instead_of_tls_diagnostics() {
    use std::io::{Error, ErrorKind};
    for kind in [
        ErrorKind::ConnectionRefused,
        ErrorKind::ConnectionReset,
        ErrorKind::ConnectionAborted,
        ErrorKind::NotConnected,
        ErrorKind::BrokenPipe,
        ErrorKind::UnexpectedEof,
    ] {
        let error = Error::new(
            kind,
            "peer closed connection without sending TLS close_notify",
        );
        assert_eq!(transport_source_reason(&error), "transport");
        let outer = Error::other(error);
        assert_eq!(transport_source_reason(&outer), "transport");
        assert!(retryable(&Failure::network(transport_source_reason(
            &outer
        ))));
    }
    for text in ["TLS handshake EOF", "certificate", "ALPN", "DNS lookup"] {
        assert_eq!(transport_source_reason(&Error::other(text)), "transport");
    }
    let timeout = Error::new(ErrorKind::TimedOut, "TLS handshake timed out");
    assert_eq!(transport_source_reason(&timeout), "timeout");
    let outer = Error::other(timeout);
    assert_eq!(transport_source_reason(&outer), "timeout");
    assert!(retryable(&Failure::network(transport_source_reason(
        &outer
    ))));
}

struct Identity;
impl Policy for Identity {
    fn redirect(&self, target: &Url) -> Result<(), Failure> {
        match target.path() {
            "/login" => Err(Failure::classified("auth_required")),
            "/other-task" => Err(Failure {
                class: "unrecognized",
                reason: "redirect",
                retry_at_ms: None,
                http_status: None,
            }),
            _ => Ok(()),
        }
    }
    fn body(&self, _: u16, _: &HeaderMap, _: &[u8]) -> Result<(), Failure> {
        Ok(())
    }
}
fn location(values: &[&str]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for value in values {
        headers.append(
            header::LOCATION,
            header::HeaderValue::from_str(value).unwrap(),
        );
    }
    headers
}
#[test]
fn redirects_validate_authority_identity_and_hop_bound() {
    let url = Url::parse("https://cses.fi/task/1").unwrap();
    for (value, reason) in [
        ("https://other.test/a", "redirect_offsite"),
        ("http://cses.fi/a", "redirect_offsite"),
        ("https://cses.fi:444/a", "redirect_offsite"),
        ("https://u:p@cses.fi/a", "redirect_userinfo"),
        ("https://@cses.fi/a", "redirect_userinfo"),
        ("//u@cses.fi/a", "redirect_userinfo"),
    ] {
        assert_eq!(
            redirect_url(&url, 302, &location(&[value]), 0, &Identity)
                .unwrap_err()
                .reason,
            reason
        );
    }
    assert_eq!(
        redirect_url(&url, 302, &location(&["/login"]), 0, &Identity)
            .unwrap_err()
            .class,
        "auth_required"
    );
    assert_eq!(
        redirect_url(&url, 302, &location(&["/other-task"]), 0, &Identity)
            .unwrap_err()
            .reason,
        "redirect"
    );
    for values in [vec![], vec![""], vec!["/a", "/b"]] {
        assert_eq!(
            redirect_url(&url, 302, &location(&values), 0, &Identity)
                .unwrap_err()
                .reason,
            "protocol"
        );
    }
    assert_eq!(
        redirect_url(&url, 302, &location(&["../task/1"]), 4, &Identity).unwrap(),
        url
    );
    assert_eq!(
        redirect_url(&url, 302, &location(&["/task/1"]), 5, &Identity)
            .unwrap_err()
            .reason,
        "too_many_redirects"
    );
}
#[test]
fn unsupported_urls_fail_before_any_permit() {
    for value in [
        "https://@cses.fi/task/1",
        "https://u@cses.fi/task/1",
        "https://:@cses.fi/task/1",
    ] {
        let error = initial_url(Host::Cses, value).unwrap_err();
        assert_eq!((error.class, error.reason), ("unsupported", "userinfo"));
    }
    for value in [
        "http://cses.fi/task/1",
        "https://cses.fi:444/task/1",
        "https://atcoder.jp/task/1",
    ] {
        assert_eq!(initial_url(Host::Cses, value).unwrap_err().reason, "url");
    }
}
#[test]
fn classified_failures_use_site_exit_and_api_cancellation() {
    use crate::error::FailureClass;
    let site = Failure::network("budget").into_error();
    assert_eq!(site.class(), FailureClass::Site);
    assert_eq!(site.exit_code() as i32, 12);
    let cancel = Failure::cancelled().into_error();
    assert_eq!(cancel.class(), FailureClass::Cancelled);
    assert_eq!(cancel.exit_code() as i32, 6);
}

#[tokio::test]
async fn exhausted_budget_is_sticky_even_for_later_logical_requests() {
    let mut dispatcher = Dispatcher::new(PermitStore::new(
        std::path::PathBuf::new(),
        Default::default(),
    ));
    dispatcher.exhausted = true;
    let cancel = CancelToken::new();
    for url in ["https://cses.fi/task/1", "https://cses.fi/task/2"] {
        let error = dispatcher
            .get(Host::Cses, url, &Identity, None, &cancel)
            .await
            .unwrap_err();
        assert_eq!(error.reason, "budget");
    }
    assert_eq!(dispatcher.wire_requests(), 0);
}

#[cfg(feature = "http-test-hooks")]
#[tokio::test]
async fn replay_receives_and_decodes_after_the_attempt_deadline() {
    use crate::http::{
        permit::Timing,
        test_hooks::{Exchange, Replay, Transport},
    };
    use std::time::Duration;

    tokio::time::timeout(Duration::from_secs(10), async {
        // Expire the attempt without sleeping or relying on runner load. Use
        // several chunks so both receive and incremental decoding are covered.
        let body = vec![b'x'; super::super::body::WIRE_STEP * 2 + 1];
        let replay = Replay::new(vec![Exchange {
            method: reqwest::Method::GET,
            request_body: Vec::new(),
            request_language: None,
            url: "https://cses.fi/task/1".into(),
            conditional: false,
            status: 200,
            headers: HeaderMap::new(),
            body: body.clone(),
        }]);
        let transport = Transport::replay(replay.clone()).unwrap();
        let timing = Timing::default();
        let budget = Instant::now() + Duration::from_secs(60);
        let expired_attempt = Instant::now() - Duration::from_secs(1);
        let attempt = transport.attempt_deadline(expired_attempt, budget);
        assert_eq!(attempt, budget);
        let cancel = CancelToken::new();
        let request = transport
            .client()
            .get("https://cses.fi/task/1")
            .unwrap()
            .build()
            .unwrap();
        let mut connect_failed = false;
        let wire = bounded(
            transport.execute(request, &mut connect_failed, &timing),
            budget,
            attempt,
            &cancel,
        )
        .await
        .unwrap();
        assert!(!connect_failed);
        let WireResponse::Replay(mut wire) = wire else {
            panic!("expected replay response");
        };
        let mut wire_bytes = 0;
        let decoded = read_body(
            wire.as_mut(),
            200,
            budget,
            attempt,
            &cancel,
            &timing,
            &mut wire_bytes,
            (
                super::super::body::WIRE_CAP,
                super::super::body::DECODED_CAP,
            ),
        )
        .await
        .unwrap();
        assert_eq!(decoded, body);
        assert_eq!(wire_bytes, body.len() as u64);
        replay.assert_finished(1);

        // Exempting the attempt must not exempt the invocation budget or
        // cancellation, including while consuming the replayed body.
        let expired_budget = Instant::now() - Duration::from_secs(1);
        assert_eq!(
            read_body(
                wire.as_mut(),
                200,
                expired_budget,
                transport.attempt_deadline(expired_attempt, expired_budget),
                &cancel,
                &timing,
                &mut wire_bytes,
                (
                    super::super::body::WIRE_CAP,
                    super::super::body::DECODED_CAP
                ),
            )
            .await
            .unwrap_err()
            .reason,
            "budget"
        );
        cancel.cancel();
        assert_eq!(
            read_body(
                wire.as_mut(),
                200,
                budget,
                attempt,
                &cancel,
                &timing,
                &mut wire_bytes,
                (
                    super::super::body::WIRE_CAP,
                    super::super::body::DECODED_CAP
                ),
            )
            .await
            .unwrap_err()
            .class,
            "cancelled"
        );
    })
    .await
    .expect("replay deadline watchdog");
}

#[test]
fn smoke_budget_only_reduces_the_request_ceiling() {
    use std::ffi::OsStr;
    assert_eq!(smoke_request_limit(None), REQUESTS);
    for (value, expected) in [
        ("1", 1),
        ("24", 24),
        ("0", 0),
        ("25", 0),
        ("200", 0),
        ("invalid", 0),
    ] {
        assert_eq!(smoke_request_limit(Some(OsStr::new(value))), expected);
    }
}

#[tokio::test]
async fn smoke_budget_refuses_before_another_request() {
    let mut dispatcher = Dispatcher::new(PermitStore::new(
        std::path::PathBuf::new(),
        Default::default(),
    ));
    dispatcher.request_limit = 1;
    dispatcher.counts.wire_requests = 1;
    let cancel = CancelToken::new();
    for url in ["https://cses.fi/task/1", "https://cses.fi/task/2"] {
        assert_eq!(
            dispatcher
                .get(Host::Cses, url, &Identity, None, &cancel)
                .await
                .unwrap_err()
                .reason,
            "budget"
        );
    }
    assert_eq!(dispatcher.wire_requests(), 1);
}
