//! HTTPS for [`serve`](crate::serve), with post-quantum key exchange.
//!
//! The TLS handshake is the only public-key cryptography a Coldforge app relies on: sessions and
//! CSRF tokens use symmetric keys (XChaCha20-Poly1305, HMAC-SHA256), which a quantum computer
//! does not break. Recorded TLS traffic is what an attacker could decrypt later, so the server
//! accepts hybrid X25519 + ML-KEM-768 (FIPS 203). A browser that offers it gets a key that stays
//! secret unless both X25519 and ML-KEM are broken; older clients fall back to X25519.

use std::io;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use axum::Router;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto;
use hyper_util::server::graceful::GracefulShutdown;
use hyper_util::service::TowerToHyperService;
use rustls::crypto::{CryptoProvider, SupportedKxGroup, aws_lc_rs};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::ServerConfig;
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

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// Accept TLS connections on `listener` until `shutdown` completes, then wait for open
/// connections to finish their requests.
pub(crate) async fn serve(
    listener: TcpListener,
    router: Router,
    config: ServerConfig,
    shutdown: impl Future<Output = ()>,
) -> io::Result<()> {
    let acceptor = TlsAcceptor::from(Arc::new(config));
    // Mark every request as HTTPS so cookies get `Secure`: see `ServedOverTls`.
    let router = router.layer(axum::middleware::map_request(
        |mut request: axum::extract::Request| async move {
            request
                .extensions_mut()
                .insert(crate::submit::ServedOverTls);
            request
        },
    ));
    let builder = auto::Builder::new(TokioExecutor::new());
    let graceful = GracefulShutdown::new();
    let mut shutdown = std::pin::pin!(shutdown);
    loop {
        let (stream, peer) = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok(accepted) => accepted,
                Err(error) => {
                    // Running out of file descriptors and the like: wait, do not spin.
                    tracing::warn!(%error, "cannot accept a connection");
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    continue;
                }
            },
            () = shutdown.as_mut() => break,
        };
        let acceptor = acceptor.clone();
        let builder = builder.clone();
        let service = TowerToHyperService::new(router.clone());
        let watcher = graceful.watcher();
        tokio::spawn(async move {
            let stream = match handshake(&acceptor, stream, peer).await {
                Some(stream) => stream,
                None => return,
            };
            let connection = builder
                .serve_connection(TokioIo::new(stream), service)
                .into_owned();
            if let Err(error) = watcher.watch(connection).await {
                tracing::debug!(%peer, %error, "connection ended with an error");
            }
        });
    }
    drop(listener);
    graceful.shutdown().await;
    Ok(())
}

/// Finish the TLS handshake, giving up after ten seconds so a silent client cannot hold a slot.
async fn handshake(
    acceptor: &TlsAcceptor,
    stream: tokio::net::TcpStream,
    peer: SocketAddr,
) -> Option<tokio_rustls::server::TlsStream<tokio::net::TcpStream>> {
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
}
