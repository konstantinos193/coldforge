//! HTTPS for [`serve`](crate::serve), with post-quantum key exchange.
//!
//! The TLS handshake is the only public-key cryptography a Coldforge app relies on: sessions and
//! CSRF tokens use symmetric keys (XChaCha20-Poly1305, HMAC-SHA256), which a quantum computer
//! does not break. Recorded TLS traffic is what an attacker could decrypt later, so the server
//! accepts hybrid X25519 + ML-KEM-768 (FIPS 203). A browser that offers it gets a key that stays
//! secret unless both X25519 and ML-KEM are broken; older clients fall back to X25519.

use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, SystemTime};

use axum::Router;
use rustls::crypto::{CryptoProvider, SupportedKxGroup, aws_lc_rs};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert, ServerConfig};
use rustls::sign::CertifiedKey;
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

/// The key exchange groups the server accepts: the hybrid post-quantum ones, then classical.
///
/// Pinned here rather than taken from rustls's defaults, so an upgrade cannot quietly drop the
/// hybrids. In TLS 1.3 the choice follows the client's order, not this one: current browsers list
/// X25519MLKEM768 first and get it; a client that lists only classical groups gets X25519. Pure
/// ML-KEM is left out: browsers offer only the hybrids (RFC 10024), and a hybrid key stays
/// secret unless both of its halves are broken.
pub const KX_GROUPS: &[&dyn SupportedKxGroup] = &[
    aws_lc_rs::kx_group::X25519MLKEM768,
    aws_lc_rs::kx_group::SECP256R1MLKEM768,
    aws_lc_rs::kx_group::X25519,
    aws_lc_rs::kx_group::SECP256R1,
    aws_lc_rs::kx_group::SECP384R1,
];

/// The crypto provider: aws-lc-rs with [`KX_GROUPS`].
#[must_use]
pub fn provider() -> CryptoProvider {
    CryptoProvider {
        kx_groups: KX_GROUPS.to_vec(),
        ..aws_lc_rs::default_provider()
    }
}

/// A server config from a PEM certificate chain and a PEM private key, offering HTTP/2 and
/// HTTP/1.1 through ALPN.
///
/// # Errors
///
/// Fails if a file cannot be read, holds no certificate or key, or the key does not fit.
pub fn config(cert_path: &Path, key_path: &Path) -> io::Result<ServerConfig> {
    let certs = CertificateDer::pem_file_iter(cert_path)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map_err(|error| invalid(format!("{}: {error}", cert_path.display())))?;
    if certs.is_empty() {
        return Err(invalid(format!(
            "{}: no certificate found",
            cert_path.display()
        )));
    }
    let key = PrivateKeyDer::from_pem_file(key_path)
        .map_err(|error| invalid(format!("{}: {error}", key_path.display())))?;
    config_from_der(certs, key)
}

/// A server config from certificates and a key already parsed.
///
/// # Errors
///
/// Fails if the key does not match the certificate or its type is unsupported.
pub fn config_from_der(
    certs: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
) -> io::Result<ServerConfig> {
    let mut config = ServerConfig::builder_with_provider(Arc::new(provider()))
        .with_safe_default_protocol_versions()
        .map_err(|error| invalid(error.to_string()))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|error| invalid(format!("TLS certificate or key: {error}")))?;
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(config)
}

/// The certificate and key `serve()` uses over HTTPS, read again from their files while the
/// server runs: when they change (checked every [`RELOAD_EVERY`]), and on `SIGHUP` on Unix.
///
/// A renewed certificate (Let's Encrypt every 60 to 90 days, say) is picked up without a
/// restart. Open connections keep the certificate they were made with. A file that does not
/// parse, or a key that does not fit the certificate, is logged and the current pair is kept,
/// so a renewal caught halfway written does no harm: the next check reads it whole.
#[derive(Debug)]
pub struct Certificates {
    cert_path: PathBuf,
    key_path: PathBuf,
    current: RwLock<Arc<CertifiedKey>>,
    stamp: Mutex<Option<Stamp>>,
}

/// How often the certificate files are checked for changes.
pub const RELOAD_EVERY: Duration = Duration::from_secs(60);

/// What the files looked like when last read: changed size or modification time means a reload.
type Stamp = [(Option<SystemTime>, u64); 2];

impl Certificates {
    /// Read the pair from its files.
    ///
    /// # Errors
    ///
    /// Fails if a file cannot be read, holds no certificate or key, or the key does not fit.
    pub fn load(cert_path: &Path, key_path: &Path) -> io::Result<Self> {
        let stamp = stamp(cert_path, key_path);
        let key = certified_key(cert_path, key_path)?;
        Ok(Self {
            cert_path: cert_path.to_owned(),
            key_path: key_path.to_owned(),
            current: RwLock::new(Arc::new(key)),
            stamp: Mutex::new(stamp),
        })
    }

    /// A server config that takes its certificate from `self`, with [`provider`] and ALPN as
    /// in [`config`].
    ///
    /// # Errors
    ///
    /// Fails if rustls refuses the protocol versions (it does not with its own provider).
    pub fn server_config(self: &Arc<Self>) -> io::Result<ServerConfig> {
        let mut config = ServerConfig::builder_with_provider(Arc::new(provider()))
            .with_safe_default_protocol_versions()
            .map_err(|error| invalid(error.to_string()))?
            .with_no_client_auth()
            .with_cert_resolver(Arc::clone(self) as Arc<dyn ResolvesServerCert>);
        config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        Ok(config)
    }

    /// Read the files again if they changed since the last read (or always, with `force`).
    /// Returns whether a new pair is in use.
    ///
    /// # Errors
    ///
    /// Fails, keeping the current pair, if the new files do not make a valid pair.
    pub fn reload(&self, force: bool) -> io::Result<bool> {
        let stamp = stamp(&self.cert_path, &self.key_path);
        {
            let last = self.stamp.lock().unwrap_or_else(PoisonError::into_inner);
            if !force && *last == stamp {
                return Ok(false);
            }
        }
        let key = certified_key(&self.cert_path, &self.key_path)?;
        *self.current.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(key);
        *self.stamp.lock().unwrap_or_else(PoisonError::into_inner) = stamp;
        Ok(true)
    }

    /// The pair new connections get.
    #[must_use]
    pub fn current(&self) -> Arc<CertifiedKey> {
        Arc::clone(&self.current.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// Reload every [`RELOAD_EVERY`] and on `SIGHUP`, logging what happens, until the task is
    /// dropped.
    pub(crate) async fn watch(self: Arc<Self>) {
        let mut every = tokio::time::interval(RELOAD_EVERY);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        every.tick().await;
        #[cfg(unix)]
        let mut hangup =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup()).ok();
        loop {
            #[cfg(unix)]
            let force = match hangup.as_mut() {
                Some(hangup) => tokio::select! {
                    _ = every.tick() => false,
                    _ = hangup.recv() => true,
                },
                None => {
                    every.tick().await;
                    false
                }
            };
            #[cfg(not(unix))]
            let force = {
                every.tick().await;
                false
            };
            match self.reload(force) {
                Ok(true) => tracing::info!(
                    cert = %self.cert_path.display(),
                    "TLS certificate reloaded"
                ),
                Ok(false) => {}
                Err(error) => tracing::error!(
                    %error,
                    "TLS certificate not reloaded; the current one stays in use"
                ),
            }
        }
    }
}

impl ResolvesServerCert for Certificates {
    fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(self.current())
    }
}

fn stamp(cert_path: &Path, key_path: &Path) -> Option<Stamp> {
    let one = |path: &Path| {
        std::fs::metadata(path)
            .ok()
            .map(|meta| (meta.modified().ok(), meta.len()))
    };
    Some([one(cert_path)?, one(key_path)?])
}

fn certified_key(cert_path: &Path, key_path: &Path) -> io::Result<CertifiedKey> {
    let certs = CertificateDer::pem_file_iter(cert_path)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map_err(|error| invalid(format!("{}: {error}", cert_path.display())))?;
    if certs.is_empty() {
        return Err(invalid(format!(
            "{}: no certificate found",
            cert_path.display()
        )));
    }
    let key = PrivateKeyDer::from_pem_file(key_path)
        .map_err(|error| invalid(format!("{}: {error}", key_path.display())))?;
    CertifiedKey::from_der(certs, key, &provider())
        .map_err(|error| invalid(format!("TLS certificate or key: {error}")))
}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// Accept TLS connections on `listener` until `shutdown` completes, then wait for open
/// connections to finish their requests.
///
/// The connection loop is the one plain HTTP uses, so HTTPS gets the same header timeout, size
/// limits and connection cap, plus HTTP/2's stream limits (see [`crate::conn`]). Every request is
/// marked as HTTPS, so cookies get `Secure` and responses get `Strict-Transport-Security`.
pub(crate) async fn serve(
    listener: TcpListener,
    router: Router,
    config: ServerConfig,
    shutdown: impl Future<Output = ()>,
) -> io::Result<()> {
    serve_with(
        listener,
        router,
        config,
        crate::conn::Limits::DEFAULT,
        shutdown,
    )
    .await
}

/// [`serve`] with other limits, for tests that cannot wait for the real ones.
pub(crate) async fn serve_with(
    listener: TcpListener,
    router: Router,
    config: ServerConfig,
    limits: crate::conn::Limits,
    shutdown: impl Future<Output = ()>,
) -> io::Result<()> {
    let acceptor = TlsAcceptor::from(Arc::new(config));
    crate::conn::serve(
        listener,
        router,
        crate::conn::Accept::Tls(acceptor),
        limits,
        shutdown,
    )
    .await
}

/// Finish the TLS handshake, giving up after ten seconds so a silent client cannot hold a slot.
pub(crate) async fn handshake(
    acceptor: &TlsAcceptor,
    stream: crate::conn::Lingering,
    peer: SocketAddr,
) -> Option<tokio_rustls::server::TlsStream<crate::conn::Lingering>> {
    let accepted =
        tokio::time::timeout(std::time::Duration::from_secs(10), acceptor.accept(stream)).await;
    match accepted {
        Ok(Ok(stream)) => {
            let group = stream
                .get_ref()
                .1
                .negotiated_key_exchange_group()
                .map(|group| format!("{:?}", group.name()));
            tracing::trace!(%peer, key_exchange = ?group, "TLS handshake done");
            Some(stream)
        }
        Ok(Err(error)) => {
            tracing::debug!(%peer, %error, "TLS handshake failed");
            None
        }
        Err(_) => {
            tracing::debug!(%peer, "TLS handshake timed out");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::ServerName;
    use rustls::{ClientConfig, NamedGroup, RootCertStore};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    // A self-signed certificate for `localhost`, used by these tests only. Its key is public on
    // purpose; it is trusted by nothing but the clients below.
    const CERT: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/tls-test-cert.pem"
    );
    const KEY: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/tls-test-key.pem"
    );

    /// Start the HTTPS server on a free port; send on the returned channel to shut it down.
    async fn start() -> (
        SocketAddr,
        tokio::sync::oneshot::Sender<()>,
        tokio::task::JoinHandle<io::Result<()>>,
    ) {
        let config = config(Path::new(CERT), Path::new(KEY)).unwrap();
        let router = Router::new()
            .route("/", axum::routing::get(|| async { "quantum-safe" }))
            .route(
                "/https",
                axum::routing::get(|request: axum::extract::Request| async move {
                    let (parts, _) = request.into_parts();
                    let https =
                        crate::submit::is_https(&parts.uri, &parts.headers, &parts.extensions);
                    if https { "https" } else { "plain" }
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(serve(listener, router, config, async {
            let _ = stopped.await;
        }));
        (address, stop, server)
    }

    /// A client that offers only `groups`, so the handshake fails unless the server takes one.
    fn client(groups: &[&'static dyn SupportedKxGroup]) -> tokio_rustls::TlsConnector {
        let mut roots = RootCertStore::empty();
        for cert in CertificateDer::pem_file_iter(CERT).unwrap() {
            roots.add(cert.unwrap()).unwrap();
        }
        let provider = CryptoProvider {
            kx_groups: groups.to_vec(),
            ..aws_lc_rs::default_provider()
        };
        let config = ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        tokio_rustls::TlsConnector::from(Arc::new(config))
    }

    /// GET `/` and return the negotiated key exchange group and the raw response.
    async fn get(
        address: SocketAddr,
        groups: &[&'static dyn SupportedKxGroup],
    ) -> (NamedGroup, String) {
        get_path(address, groups, "/").await
    }

    async fn get_path(
        address: SocketAddr,
        groups: &[&'static dyn SupportedKxGroup],
        path: &str,
    ) -> (NamedGroup, String) {
        let tcp = tokio::net::TcpStream::connect(address).await.unwrap();
        let name = ServerName::try_from("localhost").unwrap();
        let mut tls = client(groups).connect(name, tcp).await.unwrap();
        let group = tls
            .get_ref()
            .1
            .negotiated_key_exchange_group()
            .unwrap()
            .name();
        let request =
            format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
        tls.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        tls.read_to_string(&mut response).await.unwrap();
        (group, response)
    }

    #[tokio::test]
    async fn a_post_quantum_only_client_connects_with_ml_kem() {
        let (address, stop, server) = start().await;
        let (group, response) = get(address, &[aws_lc_rs::kx_group::X25519MLKEM768]).await;
        assert_eq!(group, NamedGroup::X25519MLKEM768);
        assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
        assert!(response.ends_with("quantum-safe"), "{response}");
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_browser_like_client_gets_the_hybrid() {
        let (address, stop, server) = start().await;
        // The order Chrome and Firefox send: hybrid first, classical as a fallback.
        let (group, response) = get(
            address,
            &[
                aws_lc_rs::kx_group::X25519MLKEM768,
                aws_lc_rs::kx_group::X25519,
            ],
        )
        .await;
        assert_eq!(group, NamedGroup::X25519MLKEM768);
        assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn an_older_client_falls_back_to_x25519() {
        let (address, stop, server) = start().await;
        let (group, response) = get(address, &[aws_lc_rs::kx_group::X25519]).await;
        assert_eq!(group, NamedGroup::X25519);
        assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn http1_requests_over_tls_count_as_https() {
        // An HTTP/1.1 request line has no scheme; without the marker, cookies would miss `Secure`.
        let (address, stop, server) = start().await;
        let (_, response) = get_path(address, KX_GROUPS, "/https").await;
        assert!(response.ends_with("https"), "{response}");
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
    }

    /// Send `raw` over a post-quantum TLS connection to an app with Coldforge's layers.
    async fn raw_over_tls(raw: &[u8]) -> String {
        let config = config(Path::new(CERT), Path::new(KEY)).unwrap();
        let router = crate::http_layers(Router::new().route(
            "/",
            axum::routing::get(|| async { axum::response::Html("<p>secret page</p>") }),
        ));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(serve(listener, router, config, async {
            let _ = stopped.await;
        }));
        let tcp = tokio::net::TcpStream::connect(address).await.unwrap();
        let name = ServerName::try_from("localhost").unwrap();
        let mut tls = client(&[aws_lc_rs::kx_group::X25519MLKEM768])
            .connect(name, tcp)
            .await
            .unwrap();
        assert_eq!(
            tls.get_ref()
                .1
                .negotiated_key_exchange_group()
                .unwrap()
                .name(),
            NamedGroup::X25519MLKEM768
        );
        tls.write_all(raw).await.unwrap();
        let mut response = Vec::new();
        let _ = tls.read_to_end(&mut response).await;
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
        String::from_utf8_lossy(&response).into_owned()
    }

    #[tokio::test]
    async fn https_responses_carry_hsts_and_the_security_headers() {
        let response =
            raw_over_tls(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").await;
        let lower = response.to_ascii_lowercase();
        assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
        assert!(
            lower.contains("\r\nstrict-transport-security: max-age=63072000\r\n"),
            "{response}"
        );
        assert!(lower.contains("upgrade-insecure-requests"), "{response}");
        assert!(
            lower.contains("\r\nx-frame-options: deny\r\n"),
            "{response}"
        );
    }

    #[tokio::test]
    async fn https_gets_the_same_header_size_limit_as_plain_http() {
        let huge = format!(
            "GET / HTTP/1.1\r\nHost: localhost\r\nX-Junk: {}\r\nConnection: close\r\n\r\n",
            "a".repeat(100 * 1024)
        );
        let response = raw_over_tls(huge.as_bytes()).await;
        assert!(response.starts_with("HTTP/1.1 431"), "{response}");
        assert!(!response.contains("secret page"), "{response}");
    }

    #[tokio::test]
    async fn an_idle_http2_connection_is_closed_but_a_busy_one_is_not() {
        use crate::conn::Limits;
        let limits = Limits {
            header_read_timeout: Duration::from_millis(400),
            ..Limits::DEFAULT
        };
        let router = Router::new()
            .route("/", axum::routing::get(|| async { "idle soon" }))
            .route(
                "/slow",
                axum::routing::get(|| async {
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                    "done"
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let config = config(Path::new(CERT), Path::new(KEY)).unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(serve_with(listener, router, config, limits, async {
            let _ = stopped.await;
        }));

        let mut roots = RootCertStore::empty();
        for cert in CertificateDer::pem_file_iter(CERT).unwrap() {
            roots.add(cert.unwrap()).unwrap();
        }
        let mut client =
            ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots)
                .with_no_client_auth();
        client.alpn_protocols = vec![b"h2".to_vec()];
        let tcp = tokio::net::TcpStream::connect(address).await.unwrap();
        let tls = tokio_rustls::TlsConnector::from(Arc::new(client))
            .connect(ServerName::try_from("localhost").unwrap(), tcp)
            .await
            .unwrap();
        let (requests, connection) = h2::client::handshake(tls).await.unwrap();
        let driver = tokio::spawn(connection);
        let get = |path: &str| {
            axum::http::Request::get(format!("https://localhost{path}"))
                .body(())
                .unwrap()
        };

        // A request that outlasts the idle limit keeps the connection open.
        let mut ready = requests.clone().ready().await.unwrap();
        let (slow, _) = ready.send_request(get("/slow"), true).unwrap();
        let slow = slow.await.unwrap();
        assert_eq!(slow.status(), axum::http::StatusCode::OK);
        let mut body = slow.into_body();
        assert_eq!(body.data().await.unwrap().unwrap(), "done");

        // Then, with nothing open, the server says GOAWAY and the connection ends.
        let closed = tokio::time::timeout(Duration::from_secs(10), driver).await;
        assert!(closed.is_ok(), "an idle HTTP/2 connection was not closed");
        drop(requests);
        let _ = stop.send(());
        server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn http2_over_tls_is_served_with_its_limits() {
        let config = config(Path::new(CERT), Path::new(KEY)).unwrap();
        let router = crate::http_layers(
            Router::new().route("/", axum::routing::get(|| async { "over h2" })),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(serve(listener, router, config, async {
            let _ = stopped.await;
        }));

        let mut roots = RootCertStore::empty();
        for cert in CertificateDer::pem_file_iter(CERT).unwrap() {
            roots.add(cert.unwrap()).unwrap();
        }
        let provider = CryptoProvider {
            kx_groups: vec![aws_lc_rs::kx_group::X25519MLKEM768],
            ..aws_lc_rs::default_provider()
        };
        let mut client = ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        client.alpn_protocols = vec![b"h2".to_vec()];
        let tcp = tokio::net::TcpStream::connect(address).await.unwrap();
        let tls = tokio_rustls::TlsConnector::from(Arc::new(client))
            .connect(ServerName::try_from("localhost").unwrap(), tcp)
            .await
            .unwrap();
        assert_eq!(tls.get_ref().1.alpn_protocol(), Some(&b"h2"[..]));
        assert_eq!(
            tls.get_ref()
                .1
                .negotiated_key_exchange_group()
                .unwrap()
                .name(),
            NamedGroup::X25519MLKEM768
        );
        let (requests, connection) = h2::client::handshake(tls).await.unwrap();
        tokio::spawn(connection);

        let get = |junk: Option<String>| {
            let mut request = axum::http::Request::get("https://localhost/");
            if let Some(junk) = junk {
                request = request.header("x-junk", junk);
            }
            request.body(()).unwrap()
        };
        let mut ready = requests.clone().ready().await.unwrap();
        let (response, _) = ready.send_request(get(None), true).unwrap();
        let response = response.await.unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        assert_eq!(
            response.headers()["strict-transport-security"],
            "max-age=63072000"
        );

        // Headers past the limit are refused: by the server (431 or a reset stream), or by the
        // client, which honours the limit the server announced.
        let oversized = async {
            let mut ready = requests.ready().await?;
            let (response, _) = ready.send_request(get(Some("a".repeat(100 * 1024))), true)?;
            response.await
        }
        .await;
        if let Ok(response) = oversized {
            assert_eq!(
                response.status(),
                axum::http::StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE
            );
        }

        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn pure_ml_kem_is_refused() {
        // A pure ML-KEM key is lost if ML-KEM falls; the hybrids also need X25519 or P-256 broken.
        let (address, stop, server) = start().await;
        for group in [
            aws_lc_rs::kx_group::MLKEM768,
            aws_lc_rs::kx_group::MLKEM1024,
        ] {
            let tcp = tokio::net::TcpStream::connect(address).await.unwrap();
            let name = ServerName::try_from("localhost").unwrap();
            let handshake = client(&[group]).connect(name, tcp).await;
            assert!(handshake.is_err(), "{:?} was accepted", group.name());
        }
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
    }

    #[test]
    fn the_hybrids_are_accepted_and_listed_first() {
        assert_eq!(KX_GROUPS[0].name(), NamedGroup::X25519MLKEM768);
        assert_eq!(KX_GROUPS[1].name(), NamedGroup::secp256r1MLKEM768);
        let config = config(Path::new(CERT), Path::new(KEY)).unwrap();
        assert_eq!(
            config.alpn_protocols,
            [b"h2".to_vec(), b"http/1.1".to_vec()]
        );
    }

    #[test]
    fn missing_or_mismatched_files_are_named_in_the_error() {
        let missing = config(Path::new("/nonexistent/cert.pem"), Path::new(KEY)).unwrap_err();
        assert!(
            missing.to_string().contains("/nonexistent/cert.pem"),
            "{missing}"
        );
        // The certificate is not a private key.
        let swapped = config(Path::new(CERT), Path::new(CERT)).unwrap_err();
        assert!(
            swapped.to_string().contains("tls-test-cert.pem"),
            "{swapped}"
        );
    }

    const CERT_2: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/tls-test-cert-2.pem"
    );
    const KEY_2: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/tls-test-key-2.pem"
    );

    /// A folder with `cert.pem` and `key.pem` copied from `cert` and `key`.
    fn pair_in(dir: &Path, cert: &str, key: &str) -> (PathBuf, PathBuf) {
        let (cert_path, key_path) = (dir.join("cert.pem"), dir.join("key.pem"));
        // A new file, renamed into place, as renewal tools do: its stamp always changes.
        for (from, to) in [(cert, &cert_path), (key, &key_path)] {
            let fresh = dir.join("fresh.pem");
            std::fs::copy(from, &fresh).unwrap();
            std::fs::rename(&fresh, to).unwrap();
        }
        (cert_path, key_path)
    }

    fn served_cert(certificates: &Certificates) -> Vec<u8> {
        certificates.current().cert[0].to_vec()
    }

    #[test]
    fn a_changed_pair_is_reloaded_and_a_broken_one_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let (cert_path, key_path) = pair_in(dir.path(), CERT, KEY);
        let certificates = Certificates::load(&cert_path, &key_path).unwrap();
        let first = served_cert(&certificates);
        assert!(!certificates.reload(false).unwrap(), "nothing changed");

        pair_in(dir.path(), CERT_2, KEY_2);
        // Some filesystems keep modification times in whole seconds; the size differs anyway.
        assert!(certificates.reload(false).unwrap());
        let second = served_cert(&certificates);
        assert_ne!(first, second);

        // Half a renewal: the new certificate with the old key. Refused, and the pair stays.
        std::fs::copy(CERT, &cert_path).unwrap();
        let error = certificates.reload(true).unwrap_err();
        assert!(
            error.to_string().contains("TLS certificate or key"),
            "{error}"
        );
        assert_eq!(served_cert(&certificates), second);
        // Finished: picked up.
        std::fs::copy(KEY, &key_path).unwrap();
        assert!(certificates.reload(true).unwrap());
        assert_eq!(served_cert(&certificates), first);
    }

    #[tokio::test]
    async fn new_connections_get_the_reloaded_certificate() {
        let dir = tempfile::tempdir().unwrap();
        let (cert_path, key_path) = pair_in(dir.path(), CERT, KEY);
        let certificates = Arc::new(Certificates::load(&cert_path, &key_path).unwrap());
        let config = certificates.server_config().unwrap();
        let router = Router::new().route("/", axum::routing::get(|| async { "ok" }));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(serve(listener, router, config, async {
            let _ = stopped.await;
        }));

        let mut roots = RootCertStore::empty();
        for file in [CERT, CERT_2] {
            for cert in CertificateDer::pem_file_iter(file).unwrap() {
                roots.add(cert.unwrap()).unwrap();
            }
        }
        let client = tokio_rustls::TlsConnector::from(Arc::new(
            ClientConfig::builder_with_provider(Arc::new(provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots)
                .with_no_client_auth(),
        ));
        let presented = || async {
            let tcp = tokio::net::TcpStream::connect(address).await.unwrap();
            let name = ServerName::try_from("localhost").unwrap();
            let tls = client.connect(name, tcp).await.unwrap();
            tls.get_ref().1.peer_certificates().unwrap()[0].to_vec()
        };
        let expected = |file: &str| {
            CertificateDer::pem_file_iter(file)
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .to_vec()
        };
        assert_eq!(presented().await, expected(CERT));
        pair_in(dir.path(), CERT_2, KEY_2);
        assert!(certificates.reload(false).unwrap());
        assert_eq!(presented().await, expected(CERT_2));

        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
    }
}
