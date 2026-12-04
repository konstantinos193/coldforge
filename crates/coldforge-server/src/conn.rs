//! The connection loop behind [`serve`](crate::serve), for plain HTTP and for HTTPS alike.
//!
//! Both go through [`serve`] here, so a connection gets the same limits however it arrived:
//!
//! - its first request must start, and every request's headers must arrive, within
//!   [`Limits::header_read_timeout`], so a client that stays silent or sends one byte at a time
//!   (slowloris) cannot hold a connection open;
//! - they may be at most [`Limits::max_header_bytes`] long, past which the answer is `431`;
//! - at most [`Limits::max_connections`] connections are open at once; past that, new ones wait
//!   in the kernel's queue instead of taking file descriptors and memory;
//! - over HTTP/2 (HTTPS only), a connection may run at most 100 streams at once, its headers have
//!   the same size limit, and clients that open and cancel streams in a loop (Rapid Reset,
//!   CVE-2023-44487) are cut off.
//!
//! Every request also carries the address it came from as [`PeerAddr`], which
//! [`ClientIp`](crate::ClientIp) and the action rate limit read.

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::Router;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto;
use hyper_util::server::graceful::GracefulShutdown;
use hyper_util::service::TowerToHyperService;
use tokio::net::TcpListener;
#[cfg(test)]
use tokio::net::TcpStream;
use tokio::sync::Semaphore;
use tower::ServiceExt;

/// The address of the other end of the TCP connection a request came on: the browser, or the
/// proxy in front of the app. Set by `serve()`; a client cannot send it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PeerAddr(pub(crate) SocketAddr);

/// How much a connection may take.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    /// Time to send a request's headers, from the first byte, and the longest a kept-alive
    /// connection may sit idle between requests.
    pub(crate) header_read_timeout: Duration,
    /// The largest request head (request line plus headers) read, in bytes.
    pub(crate) max_header_bytes: usize,
    /// Connections open at once.
    pub(crate) max_connections: usize,
}

impl Limits {
    /// The limits `serve()` uses.
    pub(crate) const DEFAULT: Self = Self {
        header_read_timeout: Duration::from_secs(10),
        max_header_bytes: 64 * 1024,
        max_connections: 10_000,
    };
}

/// How a connection starts: plain, or with a TLS handshake first.
#[derive(Clone)]
pub(crate) enum Accept {
    Plain,
    #[cfg(feature = "tls")]
    Tls(tokio_rustls::TlsAcceptor),
}

/// Accept connections on `listener` until `shutdown` completes, then wait for open connections to
/// finish their requests.
pub(crate) async fn serve(
    listener: TcpListener,
    router: Router,
    accept: Accept,
    limits: Limits,
    shutdown: impl Future<Output = ()>,
) -> io::Result<()> {
    let builder = Arc::new(builder(limits));
    let graceful = GracefulShutdown::new();
    let slots = Arc::new(Semaphore::new(limits.max_connections));
    let mut shutdown = std::pin::pin!(shutdown);
    loop {
        // Wait for a free slot before accepting, so a flood waits in the kernel's queue.
        let slot = tokio::select! {
            slot = slots.clone().acquire_owned() => match slot {
                Ok(slot) => slot,
                Err(_) => break,
            },
            () = shutdown.as_mut() => break,
        };
        let (stream, peer) = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok(accepted) => accepted,
                Err(error) => {
                    // Running out of file descriptors and the like: wait, do not spin.
                    tracing::warn!(%error, "cannot accept a connection");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            },
            () = shutdown.as_mut() => break,
        };
        let accept = accept.clone();
        let builder = Arc::clone(&builder);
        let router = router.clone();
        let watcher = graceful.watcher();
        tokio::spawn(async move {
            let _slot = slot;
            let tls = !matches!(accept, Accept::Plain);
            let started = Arc::new(AtomicBool::new(false));
            let service =
                TowerToHyperService::new(router.map_request(mark(peer, tls, Arc::clone(&started))));
            let result = match accept {
                Accept::Plain => {
                    let connection = builder
                        .serve_connection(TokioIo::new(stream), service)
                        .into_owned();
                    first_request_within(limits, &started, watcher.watch(connection)).await
                }
                #[cfg(feature = "tls")]
                Accept::Tls(acceptor) => {
                    let Some(stream) = crate::tls::handshake(&acceptor, stream, peer).await else {
                        return;
                    };
                    let connection = builder
                        .serve_connection(TokioIo::new(stream), service)
                        .into_owned();
                    first_request_within(limits, &started, watcher.watch(connection)).await
                }
            };
            match result {
                Some(Err(error)) => {
                    tracing::debug!(%peer, %error, "connection ended with an error");
                }
                None => tracing::debug!(%peer, "connection sent no request in time"),
                Some(Ok(())) => {}
            }
        });
    }
    drop(listener);
    graceful.shutdown().await;
    Ok(())
}

/// Run `connection`, but drop it if no request has started within the header timeout.
///
/// Hyper's own header timeout starts only once it reads a request head, and the HTTP/1 or
/// HTTP/2 detection before that waits for the first bytes with no limit: without this, a client
/// that connects and stays silent keeps its slot for good. `None` when it was dropped.
async fn first_request_within<F: Future>(
    limits: Limits,
    started: &AtomicBool,
    connection: F,
) -> Option<F::Output> {
    let mut connection = std::pin::pin!(connection);
    tokio::select! {
        output = connection.as_mut() => Some(output),
        () = tokio::time::sleep(limits.header_read_timeout) => {
            if started.load(Ordering::Relaxed) {
                Some(connection.await)
            } else {
                None
            }
        }
    }
}

/// Put the connection's peer address, and whether it is TLS, on each of its requests, and note
/// in `started` that one arrived.
fn mark<B>(
    peer: SocketAddr,
    tls: bool,
    started: Arc<AtomicBool>,
) -> impl FnMut(axum::http::Request<B>) -> axum::http::Request<B> + Clone {
    move |mut request| {
        started.store(true, Ordering::Relaxed);
        let extensions = request.extensions_mut();
        extensions.insert(PeerAddr(peer));
        if tls {
            // An HTTP/1.1 request line carries no scheme: see `ServedOverTls`.
            extensions.insert(crate::submit::ServedOverTls);
        }
        request
    }
}

/// The HTTP/1.1 (and, over TLS, HTTP/2) settings every connection gets.
fn builder(limits: Limits) -> auto::Builder<TokioExecutor> {
    let mut builder = auto::Builder::new(TokioExecutor::new());
    builder
        .http1()
        .timer(TokioTimer::new())
        .header_read_timeout(limits.header_read_timeout)
        .max_buf_size(limits.max_header_bytes.max(8 * 1024));
    #[cfg(feature = "tls")]
    builder
        .http2()
        .timer(TokioTimer::new())
        .max_concurrent_streams(100)
        .max_header_list_size(u32::try_from(limits.max_header_bytes).unwrap_or(u32::MAX))
        .max_pending_accept_reset_streams(20)
        .max_local_error_reset_streams(256)
        .keep_alive_interval(Duration::from_secs(30))
        .keep_alive_timeout(Duration::from_secs(10));
    builder
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests: panics are failures.

    use super::*;
    use axum::http::StatusCode;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn connect(address: SocketAddr) -> TcpStream {
        TcpStream::connect(address).await.unwrap()
    }

    const FAST: Limits = Limits {
        header_read_timeout: Duration::from_millis(300),
        max_header_bytes: 16 * 1024,
        max_connections: 2,
    };

    fn router() -> Router {
        crate::http_layers(
            Router::new()
                .route("/", axum::routing::get(|| async { "home" }))
                .route(
                    "/peer",
                    axum::routing::get(|request: axum::extract::Request| async move {
                        let peer = request.extensions().get::<PeerAddr>().map(|p| p.0.ip());
                        format!("{peer:?}")
                    }),
                ),
        )
    }

    async fn start(
        limits: Limits,
    ) -> (
        SocketAddr,
        tokio::sync::oneshot::Sender<()>,
        tokio::task::JoinHandle<io::Result<()>>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(serve(listener, router(), Accept::Plain, limits, async {
            let _ = stopped.await;
        }));
        (address, stop, server)
    }

    /// Send `raw` and read until the server closes the connection.
    async fn exchange(address: SocketAddr, raw: &[u8]) -> String {
        let mut stream = connect(address).await;
        stream.write_all(raw).await.unwrap();
        let mut response = Vec::new();
        let _ = stream.read_to_end(&mut response).await;
        String::from_utf8_lossy(&response).into_owned()
    }

    fn status(response: &str) -> u16 {
        response
            .split(' ')
            .nth(1)
            .and_then(|code| code.parse().ok())
            .unwrap_or(0)
    }

    #[tokio::test]
    async fn a_normal_request_is_served_with_its_peer_address() {
        let (address, stop, server) = start(FAST).await;
        let response = exchange(
            address,
            b"GET /peer HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status(&response), 200, "{response}");
        assert!(response.ends_with("Some(127.0.0.1)"), "{response}");
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn headers_sent_too_slowly_close_the_connection() {
        let (address, stop, server) = start(FAST).await;
        let mut stream = connect(address).await;
        stream
            .write_all(b"GET / HTTP/1.1\r\nHost: x\r\n")
            .await
            .unwrap();
        let started = std::time::Instant::now();
        // Never finish the headers. The server must give up on its own.
        let mut response = Vec::new();
        let read =
            tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut response)).await;
        assert!(read.is_ok(), "the server kept a half-sent request open");
        assert!(started.elapsed() < Duration::from_secs(5));
        let response = String::from_utf8_lossy(&response);
        assert!(!response.contains("home"), "{response}");
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_client_that_connects_and_says_nothing_is_dropped() {
        let (address, stop, server) = start(FAST).await;
        let mut silent = connect(address).await;
        let mut response = Vec::new();
        let closed =
            tokio::time::timeout(Duration::from_secs(5), silent.read_to_end(&mut response)).await;
        assert!(closed.is_ok(), "a silent connection was kept open");
        assert!(response.is_empty());
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_kept_alive_connection_serves_several_requests() {
        let (address, stop, server) = start(FAST).await;
        let mut stream = connect(address).await;
        for _ in 0..3 {
            stream
                .write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n")
                .await
                .unwrap();
            let mut buffer = [0_u8; 4096];
            let read = stream.read(&mut buffer).await.unwrap();
            let response = String::from_utf8_lossy(&buffer[..read]);
            assert!(response.starts_with("HTTP/1.1 200"), "{response}");
            // Waiting less than the timeout between requests is fine.
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn oversized_headers_answer_431() {
        let (address, stop, server) = start(FAST).await;
        let huge = format!(
            "GET / HTTP/1.1\r\nHost: x\r\nX-Junk: {}\r\nConnection: close\r\n\r\n",
            "a".repeat(64 * 1024)
        );
        let response = exchange(address, huge.as_bytes()).await;
        assert_eq!(
            status(&response),
            StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE.as_u16(),
            "{response}"
        );
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn junk_methods_and_connect_are_never_served() {
        // Seen in production logs: CONNECT tunnels, PROPFIND and random four-letter methods.
        let (address, stop, server) = start(FAST).await;
        for request in [
            &b"CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n"[..],
            b"CONNECT / HTTP/1.1\r\nHost: x\r\n\r\n",
            b"PROPFIND / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
            b"PXMH / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
            b"TRACE / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
            b"GET / HTTP/9.9\r\nHost: x\r\n\r\n",
            // A TLS ClientHello sent to the plain port.
            b"\x16\x03\x01\x00\xa5\x01\x00\x00\xa1\x03\x03",
        ] {
            let response = exchange(address, request).await;
            let code = status(&response);
            assert!(
                code == 0 || (400..500).contains(&code),
                "{request:?} got {response}"
            );
            assert!(!response.contains("home"), "{request:?} got {response}");
        }
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn connections_past_the_limit_wait_their_turn() {
        let (address, stop, server) = start(FAST).await;
        // Two idle connections take both slots (until the header timeout frees them).
        let _first = connect(address).await;
        let _second = connect(address).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        let mut third = connect(address).await;
        third
            .write_all(b"GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut response = Vec::new();
        let early =
            tokio::time::timeout(Duration::from_millis(100), third.read_to_end(&mut response))
                .await;
        assert!(early.is_err(), "a third connection was served at once");
        // Once the idle ones time out, it is served.
        let mut response = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), third.read_to_end(&mut response))
            .await
            .unwrap()
            .unwrap();
        assert!(String::from_utf8_lossy(&response).ends_with("home"));
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
    }
}
