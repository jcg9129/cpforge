//! One credential-free, HTTP/1.1 client per process.

use reqwest::{Client, ClientBuilder, Proxy, header};
use rustls_platform_verifier::Verifier;
use std::{ffi::OsString, fmt, sync::OnceLock, time::Duration};

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const PROXY_VARIABLES: [&str; 6] = [
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
    "HTTP_PROXY",
    "http_proxy",
];

#[derive(Clone, Debug)]
pub enum ClientError {
    ProxyCredentials,
    InvalidProxy,
    InvalidUrl,
    Userinfo,
    HttpsOnly,
    Tls(std::sync::Arc<rustls::Error>),
    Build(std::sync::Arc<reqwest::Error>),
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never include proxy URLs or the environment's values in diagnostics.
        f.write_str(match self {
            Self::ProxyCredentials => "proxy_credentials",
            Self::InvalidProxy => "proxy",
            Self::InvalidUrl => "url",
            Self::Userinfo => "userinfo",
            Self::HttpsOnly => "https_only",
            Self::Tls(_) => "tls",
            Self::Build(_) => "client",
        })
    }
}

impl std::error::Error for ClientError {}

/// The dispatcher prepares GETs here and constructs LibreOJ's fixed POST itself.
#[derive(Debug)]
pub struct HttpClient {
    client: Client,
}

impl HttpClient {
    #[cfg(feature = "http-test-hooks")]
    pub(crate) fn from_test_client(client: Client) -> Self {
        Self { client }
    }
    pub(crate) async fn execute(
        &self,
        request: reqwest::Request,
    ) -> Result<reqwest::Response, reqwest::Error> {
        self.client.execute(request).await
    }

    /// Adapter host/identity policy belongs to the dispatcher. Reject userinfo
    /// here before reqwest can synthesize an Authorization header from a URL.
    pub fn get(&self, url: &str) -> Result<reqwest::RequestBuilder, ClientError> {
        let parsed = reqwest::Url::parse(url).map_err(|_| ClientError::InvalidUrl)?;
        let authority = url
            .trim()
            .split_once(':')
            .map(|(_, rest)| rest.trim_start_matches(['/', '\\']))
            .unwrap_or("")
            .split(['/', '\\', '?', '#'])
            .next()
            .unwrap_or("");
        if authority.contains('@') || !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(ClientError::Userinfo);
        }
        if parsed.scheme() != "https" {
            return Err(ClientError::HttpsOnly);
        }
        Ok(self.client.get(parsed))
    }
}

static CLIENT: OnceLock<Result<HttpClient, ClientError>> = OnceLock::new();

/// Snapshot proxies and build once. A proxy refusal is sticky for the process,
/// so every later request fails before any connection can be made.
pub fn shared() -> Result<&'static HttpClient, ClientError> {
    CLIENT.get_or_init(build).as_ref().map_err(Clone::clone)
}

fn build() -> Result<HttpClient, ClientError> {
    // Check all variables, even an overridden or HTTP-only setting, before TLS
    // initialization or constructing a transport. Never mutate the environment.
    let proxy = environment_proxy(|name| std::env::var_os(name))?;
    let tls = tls_config()?;
    let mut builder = builder(tls);
    if let Some(proxy) = proxy {
        builder = builder.proxy(proxy);
    }
    // Address-only routing for isolated singleton tests. Proxy validation above
    // remains the production path, including overridden environment variables.
    #[cfg(all(test, feature = "http-test-hooks"))]
    if let Ok(address) = std::env::var("CPF_HTTP_PROCESS_ADDRESS") {
        let address: std::net::SocketAddr = address.parse().expect("fixture address");
        assert!(address.ip().is_loopback());
        builder = builder.resolve("cses.fi", address);
    }
    builder
        .build()
        .map(|client| HttpClient { client })
        .map_err(|error| ClientError::Build(error.into()))
}

fn tls_config() -> Result<rustls::ClientConfig, ClientError> {
    // This is the same constructor used by BuilderVerifierExt; production
    // always uses platform trust without additional roots.
    tls_config_with_verifier(Verifier::new)
}

fn tls_config_with_verifier(
    verifier: impl FnOnce(
        std::sync::Arc<rustls::crypto::CryptoProvider>,
    ) -> Result<Verifier, rustls::Error>,
) -> Result<rustls::ClientConfig, ClientError> {
    // Select ring on this configuration explicitly, independent of any global
    // provider installed by another library in the process.
    let builder = rustls::ClientConfig::builder_with_provider(
        rustls::crypto::ring::default_provider().into(),
    )
    .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
    .map_err(|error| ClientError::Tls(error.into()))?;
    let verifier = verifier(builder.crypto_provider().clone())
        .map_err(|error| ClientError::Tls(error.into()))?;
    let mut config = builder
        .dangerous()
        .with_custom_certificate_verifier(std::sync::Arc::new(verifier))
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(config)
}

fn builder(tls: rustls::ClientConfig) -> ClientBuilder {
    let mut headers = header::HeaderMap::new();
    headers.insert(
        header::ACCEPT,
        header::HeaderValue::from_static("text/html"),
    );
    headers.insert(
        header::ACCEPT_ENCODING,
        header::HeaderValue::from_static("gzip"),
    );
    Client::builder()
        .tls_backend_preconfigured(tls)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .pool_max_idle_per_host(0)
        .http1_only()
        .https_only(true)
        .connect_timeout(CONNECT_TIMEOUT)
        // The dispatcher owns the total attempt deadline; reqwest defaults to
        // no total/read timeout. Decompression/cookies are absent from features.
        .default_headers(headers)
        .user_agent(concat!("cpforge/", env!("CARGO_PKG_VERSION")))
        // hyper-util 0.1.21 passes Windows ProxyServer strings through verbatim
        // and macOS host strings without validating their authority. Use only
        // the validated environment snapshot, never automatic proxy discovery.
        .no_proxy()
}

fn environment_proxy(
    mut get: impl FnMut(&str) -> Option<OsString>,
) -> Result<Option<Proxy>, ClientError> {
    let mut values: [Option<String>; 6] = std::array::from_fn(|_| None);
    let mut invalid = false;
    let mut credentials = false;
    for (slot, name) in values.iter_mut().zip(PROXY_VARIABLES) {
        if let Some(value) = get(name) {
            // Inspect the raw value, as URL normalization can erase empty
            // userinfo (http://@host). Proxies have no meaningful path/query.
            credentials |= value.to_string_lossy().contains('@');
            match value.into_string() {
                Ok(value) => *slot = Some(value),
                Err(_) => invalid = true,
            }
        }
    }
    if credentials {
        return Err(ClientError::ProxyCredentials);
    }
    if invalid {
        return Err(ClientError::InvalidProxy);
    }
    let no_proxy = get("NO_PROXY").or_else(|| get("no_proxy"));
    let no_proxy = no_proxy
        .map(|value| value.into_string().map_err(|_| ClientError::InvalidProxy))
        .transpose()?;
    // HTTPS-specific entries precede ALL_PROXY. HTTP_PROXY is validated above
    // but cannot apply because this client accepts HTTPS destinations only.
    let selected = values[..4].iter().flatten().find(|value| !value.is_empty());
    selected
        .map(|value| {
            Proxy::https(value)
                .map(|proxy| {
                    proxy.no_proxy(no_proxy.as_deref().and_then(reqwest::NoProxy::from_string))
                })
                .map_err(|_| ClientError::InvalidProxy)
        })
        .transpose()
}

/// Local fixture support never changes the process singleton or system trust.
/// Repeated host entries form one ordered list of resolved addresses.
#[cfg(feature = "http-test-hooks")]
pub fn for_test_server(
    roots: Vec<rustls::pki_types::CertificateDer<'static>>,
    addresses: &[(&str, std::net::SocketAddr)],
) -> Result<Client, ClientError> {
    for_test_server_scaled(roots, addresses, CONNECT_TIMEOUT)
}

#[cfg(feature = "http-test-hooks")]
pub(crate) fn for_test_server_scaled(
    roots: Vec<rustls::pki_types::CertificateDer<'static>>,
    addresses: &[(&str, std::net::SocketAddr)],
    connect_timeout: Duration,
) -> Result<Client, ClientError> {
    if addresses
        .iter()
        .any(|(_, address)| !address.ip().is_loopback())
    {
        return Err(ClientError::InvalidProxy);
    }
    let tls = if roots.is_empty() {
        tls_config()?
    } else {
        // 0.7.1 supports extra anchors on all three desktop platforms:
        // SecTrust anchors on macOS, a fallback chain engine on Windows,
        // and extra webpki roots on Linux. OS certificate policy still applies.
        tls_config_with_verifier(|provider| Verifier::new_with_extra_roots(roots, provider))?
    };
    let mut builder = builder(tls).connect_timeout(connect_timeout);
    let mut hosts = std::collections::BTreeMap::<_, Vec<_>>::new();
    for (host, address) in addresses {
        hosts.entry(*host).or_default().push(*address);
    }
    for (host, addresses) in hosts {
        builder = builder.resolve_to_addrs(host, &addresses);
    }
    builder
        .build()
        .map_err(|error| ClientError::Build(error.into()))
}

#[cfg(all(test, feature = "http-test-hooks"))]
pub(crate) fn for_test_resolver(
    resolver: impl reqwest::dns::Resolve + 'static,
) -> Result<Client, ClientError> {
    builder(tls_config()?)
        .dns_resolver(resolver)
        .build()
        .map_err(|error| ClientError::Build(error.into()))
}

#[cfg(all(test, feature = "http-test-hooks"))]
#[path = "client/loopback_tests.rs"]
mod loopback_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn from_pairs(pairs: &[(&str, &str)]) -> Result<Option<Proxy>, ClientError> {
        environment_proxy(|key| {
            pairs
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| OsString::from(*value))
        })
    }

    #[test]
    fn proxy_credentials_are_refused_even_in_overridden_variables() {
        for name in PROXY_VARIABLES {
            for value in [
                "http://user:pass@localhost:8080",
                "http://user:@localhost:8080",
                "http://user@localhost:8080",
                "http://@localhost:8080",
                "user:pass@localhost:8080",
                "https://:@localhost:8080",
            ] {
                let pairs = [
                    (name, value),
                    ("HTTPS_PROXY", "http://localhost:8081"),
                    ("NO_PROXY", "*"),
                ];
                assert!(matches!(
                    from_pairs(&pairs),
                    Err(ClientError::ProxyCredentials)
                ));
            }
        }
    }

    #[test]
    fn proxy_without_credentials_and_no_proxy_are_accepted() {
        assert!(from_pairs(&[]).unwrap().is_none());
        assert!(
            from_pairs(&[
                ("HTTPS_PROXY", "http://localhost:8080"),
                ("NO_PROXY", "localhost")
            ])
            .unwrap()
            .is_some()
        );
        assert!(
            from_pairs(&[("all_proxy", "localhost:8080")])
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn unscaled_connect_timeout_and_http1_alpn() {
        assert_eq!(CONNECT_TIMEOUT, Duration::from_secs(10));
        assert_eq!(tls_config().unwrap().alpn_protocols, [b"http/1.1".to_vec()]);
    }

    #[test]
    fn get_rejects_userinfo_before_preparing_a_request() {
        let client = HttpClient {
            client: builder(tls_config().unwrap()).build().unwrap(),
        };
        for url in [
            "https://user:pass@cpf.test/",
            "https://user:@cpf.test/",
            "https://user@cpf.test/",
            "https://@cpf.test/",
            "https://:@cpf.test/",
            "https:////@cpf.test/",
        ] {
            assert!(
                matches!(client.get(url), Err(ClientError::Userinfo)),
                "{url}"
            );
        }
        assert!(matches!(
            client.get("http://cpf.test/"),
            Err(ClientError::HttpsOnly)
        ));
        assert!(client.get("https://cpf.test/path?literal=@value").is_ok());
    }

    #[tokio::test]
    async fn plaintext_http_is_refused_before_connecting() {
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let client = builder(tls_config().unwrap()).build().unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let error = tokio::time::timeout(Duration::from_secs(2), client.get(url).send())
            .await
            .unwrap()
            .unwrap_err();
        assert!(error.is_builder());
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}
