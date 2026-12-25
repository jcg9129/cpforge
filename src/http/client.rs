//! Credential-free HTTP/1.1 clients: HTTPS and POJ-only plain HTTP.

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
    HttpOnly,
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
            Self::HttpOnly => "http_only",
            Self::Tls(_) => "tls",
            Self::Build(_) => "client",
        })
    }
}

impl std::error::Error for ClientError {}

/// Request preparation and execution both enforce the client's transport scope.
#[derive(Debug)]
pub(crate) enum ExecuteError {
    Refused(ClientError),
    Transport(reqwest::Error),
}
impl ExecuteError {
    pub(crate) fn is_connect(&self) -> bool {
        matches!(self, Self::Transport(error) if error.is_connect())
    }
    pub(crate) fn failure(self, timing: &super::permit::Timing) -> super::Failure {
        match self {
            Self::Refused(error) => super::dispatcher::client_failure(error),
            Self::Transport(error) => super::dispatcher::observed_transport_failure(error, timing),
        }
    }
}

/// The dispatcher prepares GETs here and constructs LibreOJ's fixed POST itself.
#[derive(Debug)]
pub struct HttpClient {
    client: Client,
    plain_http: bool,
}

impl HttpClient {
    #[cfg(feature = "http-test-hooks")]
    pub(crate) fn from_test_client(client: Client) -> Self {
        Self {
            client,
            plain_http: false,
        }
    }
    pub(crate) async fn execute(
        &self,
        request: reqwest::Request,
    ) -> Result<reqwest::Response, ExecuteError> {
        self.validate(request.url().as_str())
            .map_err(ExecuteError::Refused)?;
        self.client
            .execute(request)
            .await
            .map_err(ExecuteError::Transport)
    }

    /// Adapter host/identity policy belongs to the dispatcher. Reject userinfo
    /// here before reqwest can synthesize an Authorization header from a URL.
    pub fn get(&self, url: &str) -> Result<reqwest::RequestBuilder, ClientError> {
        Ok(self.client.get(self.validate(url)?))
    }

    fn validate(&self, url: &str) -> Result<reqwest::Url, ClientError> {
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
        if self.plain_http {
            if parsed.scheme() != "http"
                || parsed.host_str() != Some("poj.org")
                || parsed.port_or_known_default() != Some(80)
            {
                return Err(ClientError::HttpOnly);
            }
        } else if parsed.scheme() != "https" {
            return Err(ClientError::HttpsOnly);
        }
        Ok(parsed)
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
        .map(|client| HttpClient {
            client,
            plain_http: false,
        })
        .map_err(|error| ClientError::Build(error.into()))
}

/// POJ alone declares HTTP; its requests never perform a TLS handshake.
pub fn shared_http() -> Result<&'static HttpClient, ClientError> {
    static HTTP: OnceLock<Result<HttpClient, ClientError>> = OnceLock::new();
    HTTP.get_or_init(|| {
        let proxy = environment_http_proxy(|name| std::env::var_os(name))?;
        let mut builder = plain_builder()?;
        if let Some(proxy) = proxy {
            builder = builder.proxy(proxy);
        }
        builder
            .build()
            .map(|client| HttpClient {
                client,
                plain_http: true,
            })
            .map_err(|error| ClientError::Build(error.into()))
    })
    .as_ref()
    .map_err(Clone::clone)
}

#[cfg(feature = "http-test-hooks")]
pub(crate) fn for_plain_test_server(
    address: Option<std::net::SocketAddr>,
) -> Result<HttpClient, ClientError> {
    let mut builder = plain_builder()?;
    if let Some(address) = address {
        if !address.ip().is_loopback() {
            return Err(ClientError::InvalidProxy);
        }
        builder = builder.resolve("poj.org", address);
    }
    builder
        .build()
        .map(|client| HttpClient {
            client,
            plain_http: true,
        })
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
    common_builder(Client::builder().tls_backend_preconfigured(tls)).https_only(true)
}

fn plain_builder() -> Result<ClientBuilder, ClientError> {
    // Configure the provider explicitly, as on HTTPS. This also preserves
    // platform verification when an HTTPS proxy is selected; an HTTP origin
    // never performs a TLS handshake.
    Ok(common_builder(
        Client::builder().tls_backend_preconfigured(tls_config()?),
    ))
}

fn common_builder(builder: ClientBuilder) -> ClientBuilder {
    let mut headers = header::HeaderMap::new();
    headers.insert(
        header::ACCEPT,
        header::HeaderValue::from_static("text/html"),
    );
    headers.insert(
        header::ACCEPT_ENCODING,
        header::HeaderValue::from_static("gzip"),
    );
    builder
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .pool_max_idle_per_host(0)
        .http1_only()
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
    environment_proxy_for(&mut get, false)
}

fn environment_http_proxy(
    mut get: impl FnMut(&str) -> Option<OsString>,
) -> Result<Option<Proxy>, ClientError> {
    environment_proxy_for(&mut get, true)
}

fn environment_proxy_for(
    get: &mut impl FnMut(&str) -> Option<OsString>,
    plain_http: bool,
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
    // Each transport has its own precedence; both validate all raw values.
    let order = if plain_http {
        [5, 4, 2, 3]
    } else {
        [0, 1, 2, 3]
    };
    let selected = order
        .iter()
        .filter_map(|&i| values[i].as_ref())
        .find(|value| !value.is_empty());
    selected
        .map(|value| {
            (if plain_http {
                Proxy::http(value)
            } else {
                Proxy::https(value)
            })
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
    fn proxy_orders_and_empty_fallbacks_are_scheme_specific() {
        // A malformed lower-priority value must never override the selected
        // proxy. Moving that malformed value to the selected slot must fail.
        for (plain, order) in [
            (true, ["http_proxy", "HTTP_PROXY", "ALL_PROXY", "all_proxy"]),
            (
                false,
                ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"],
            ),
        ] {
            for selected in 0..order.len() {
                for invalid_selected in [false, true] {
                    let result = environment_proxy_for(
                        &mut |name| {
                            if let Some(position) = order.iter().position(|key| *key == name) {
                                Some(OsString::from(if position < selected {
                                    ""
                                } else if (position == selected) != invalid_selected {
                                    "http://localhost:8080"
                                } else {
                                    "http://["
                                }))
                            } else {
                                None
                            }
                        },
                        plain,
                    );
                    if invalid_selected {
                        assert!(matches!(result, Err(ClientError::InvalidProxy)));
                    } else {
                        assert!(result.unwrap().is_some());
                    }
                }
            }
        }
        assert!(environment_http_proxy(|_| None).unwrap().is_none());
        assert!(
            environment_http_proxy(
                |name| (name == "HTTPS_PROXY").then(|| "http://localhost:8080".into())
            )
            .unwrap()
            .is_none()
        );
        assert!(environment_proxy(|name| (name == "HTTP_PROXY").then(|| "http://localhost:8080".into())).unwrap().is_none());
    }

    #[test]
    fn plain_http_proxy_refuses_credentials_even_when_overridden_or_bypassed() {
        for variable in PROXY_VARIABLES {
            for value in [
                "http://user:pass@localhost:8080",
                "http://@localhost:8080",
                "http://localhost:8080/@anything",
            ] {
                assert!(matches!(
                    environment_http_proxy(|name| {
                        if name == variable {
                            Some(value.into())
                        } else if name == "http_proxy" {
                            Some("http://localhost:8081".into())
                        } else if name == "NO_PROXY" {
                            Some("*".into())
                        } else {
                            None
                        }
                    }),
                    Err(ClientError::ProxyCredentials)
                ));
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn plain_proxy_invalid_unicode_is_refused_even_when_overridden() {
        use std::os::unix::ffi::OsStringExt;
        assert!(matches!(
            environment_http_proxy(|name| match name {
                "http_proxy" => Some("http://localhost:8080".into()),
                "HTTPS_PROXY" => Some(OsString::from_vec(vec![255])),
                _ => None,
            }),
            Err(ClientError::InvalidProxy)
        ));
    }

    #[cfg(feature = "http-test-hooks")]
    #[tokio::test]
    async fn plain_http_no_proxy_bypasses_the_explicit_proxy() {
        use crate::http::server::{Reply, Server};
        let origin = Server::start_plain(vec![Reply::new(200).path("/problem?id=1000")]).await;
        let proxy_server = Server::start_plain(vec![]).await;
        let proxy = environment_http_proxy(|name| match name {
            "http_proxy" => Some(format!("http://{}", proxy_server.address).into()),
            "NO_PROXY" => Some("poj.org".into()),
            "no_proxy" => Some("different.host".into()),
            _ => None,
        })
        .unwrap()
        .unwrap();
        let client = HttpClient {
            client: plain_builder()
                .unwrap()
                .proxy(proxy)
                .resolve("poj.org", origin.address)
                .build()
                .unwrap(),
            plain_http: true,
        };
        let response = client
            .execute(
                client
                    .get("http://poj.org/problem?id=1000")
                    .unwrap()
                    .build()
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        response.bytes().await.unwrap();
        origin.finish(1).await;
        proxy_server.finish(0).await;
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
            plain_http: false,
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
