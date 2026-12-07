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
            redirect_url(&url, &location(&[value]), 0, &Identity)
                .unwrap_err()
                .reason,
            reason
        );
    }
    assert_eq!(
        redirect_url(&url, &location(&["/login"]), 0, &Identity)
            .unwrap_err()
            .class,
        "auth_required"
    );
    assert_eq!(
        redirect_url(&url, &location(&["/other-task"]), 0, &Identity)
            .unwrap_err()
            .reason,
        "redirect"
    );
    for values in [vec![], vec![""], vec!["/a", "/b"]] {
        assert_eq!(
            redirect_url(&url, &location(&values), 0, &Identity)
                .unwrap_err()
                .reason,
            "protocol"
        );
    }
    assert_eq!(
        redirect_url(&url, &location(&["../task/1"]), 4, &Identity).unwrap(),
        url
    );
    assert_eq!(
        redirect_url(&url, &location(&["/task/1"]), 5, &Identity)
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
