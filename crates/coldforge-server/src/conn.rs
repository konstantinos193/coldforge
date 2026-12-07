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
//!   CVE-2023-44487) are cut off;
//! - it closes gracefully (see [`Lingering`]), so an answer sent before the whole request was
//!   read, like that `431`, reaches the client instead of being lost to a reset.
//!
//! Every request also carries the address it came from as [`PeerAddr`], which
//! [`ClientIp`](crate::ClientIp) and the action rate limit read.

use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::Router;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto;
use hyper_util::server::graceful::GracefulShutdown;
use hyper_util::service::TowerToHyperService;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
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
    /// How long a closing connection keeps reading what the client still sends: see [`Lingering`].
    pub(crate) linger: Duration,
}

impl Limits {
    /// The limits `serve()` uses.
    pub(crate) const DEFAULT: Self = Self {
        header_read_timeout: Duration::from_secs(10),
        max_header_bytes: 64 * 1024,
        max_connections: 10_000,
        linger: Duration::from_secs(2),
    };
}

/// The most a closing connection reads from the client before it closes anyway.
const LINGER_BYTES: usize = 1024 * 1024;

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
            // The slot goes with the socket, so it is freed only once the socket has closed.
            let stream = Lingering::new(stream, slot, limits.linger);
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

/// A connection's socket that closes gracefully once dropped: it sends its FIN, then reads and
/// discards what the client still sends until the client closes too, for at most
/// [`Limits::linger`] and [`LINGER_BYTES`], and only then closes. Its connection slot is held
/// until then, so [`Limits::max_connections`] still bounds open sockets.
///
/// A socket closed with unread bytes makes the kernel send a reset, and a client that receives
/// one may discard an answer it has already received (Windows does). That is what happens when
/// the server answers before reading the whole request: `431` for oversized headers, or any
/// error answered before a body arrives. nginx calls this a lingering close.
pub(crate) struct Lingering {
    stream: Option<TcpStream>,
    slot: Option<OwnedSemaphorePermit>,
    linger: Duration,
}

impl Lingering {
    fn new(stream: TcpStream, slot: OwnedSemaphorePermit, linger: Duration) -> Self {
        Self {
            stream: Some(stream),
            slot: Some(slot),
            linger,
        }
    }

    fn stream(&mut self) -> io::Result<&mut TcpStream> {
        self.stream
            .as_mut()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotConnected))
    }
}

impl Drop for Lingering {
    fn drop(&mut self) {
        let (Some(stream), Some(slot)) = (self.stream.take(), self.slot.take()) else {
            return;
        };
        // Outside a runtime (it is shutting down), the socket just closes.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(linger(stream, slot, self.linger));
        }
    }
}

/// Close `stream` gracefully, then free `slot`.
async fn linger(mut stream: TcpStream, slot: OwnedSemaphorePermit, linger: Duration) {
    if let Err(error) = stream.shutdown().await {
        tracing::trace!(%error, "cannot send FIN; closing at once");
        drop(slot);
        return;
    }
    let drain = async {
        let mut buffer = [0_u8; 8 * 1024];
        let mut left = LINGER_BYTES;
        while left > 0 {
            match stream.read(&mut buffer).await {
                Ok(0) | Err(_) => return,
                Ok(read) => left = left.saturating_sub(read),
            }
        }
    };
    if tokio::time::timeout(linger, drain).await.is_err() {
        tracing::trace!("client still open after the linger time; closing");
    }
    drop(stream);
    drop(slot);
}

impl AsyncRead for Lingering {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(self.stream()?).poll_read(cx, buf)
    }
}

impl AsyncWrite for Lingering {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(self.stream()?).poll_write(cx, buf)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(self.stream()?).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream
            .as_ref()
            .is_some_and(AsyncWrite::is_write_vectored)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(self.stream()?).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(self.stream()?).poll_shutdown(cx)
    }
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
        linger: Duration::from_millis(300),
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
    async fn an_answer_sent_before_the_request_was_read_still_arrives() {
        // The server answers 431 after reading 16 KiB of a 256 KiB head. If it closed with the
        // rest unread, the kernel would send a reset, and a client that reads only afterwards
        // (here: after a pause) would lose the answer it had already received.
        let (address, stop, server) = start(FAST).await;
        let mut stream = connect(address).await;
        let huge = format!(
            "GET / HTTP/1.1\r\nHost: x\r\nX-Junk: {}\r\n\r\n",
            "a".repeat(256 * 1024)
        );
        // Writing may fail once the server has closed its side; the answer must arrive anyway.
        let written = stream.write_all(huge.as_bytes()).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        let mut response = Vec::new();
        let read = stream.read_to_end(&mut response).await;
        let response = String::from_utf8_lossy(&response);
        assert_eq!(
            status(&response),
            StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE.as_u16(),
            "write: {written:?}, read: {read:?}, response: {response}"
        );
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_client_that_never_closes_frees_its_slot_after_the_linger_time() {
        // FAST allows two connections. Both are answered and closed by the server, but their
        // clients keep their sockets open: the slots must come back once the linger time is up.
        let (address, stop, server) = start(FAST).await;
        let mut idle = Vec::new();
        for _ in 0..FAST.max_connections {
            let mut stream = connect(address).await;
            stream
                .write_all(b"GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
            let mut response = Vec::new();
            stream.read_to_end(&mut response).await.unwrap();
            assert!(response.starts_with(b"HTTP/1.1 200"));
            idle.push(stream);
        }
        let started = std::time::Instant::now();
        let response = exchange(
            address,
            b"GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
        )
        .await;
        assert_eq!(status(&response), 200, "{response}");
        assert!(
            started.elapsed() < FAST.linger + Duration::from_secs(2),
            "waited {:?}",
            started.elapsed()
        );
        drop(idle);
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
