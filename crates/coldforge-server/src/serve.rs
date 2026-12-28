use std::ffi::OsString;
use std::future::Future;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::{Extension, Router};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

use crate::config::{Mode, ServerConfig};
use crate::http::ProductionLimits;

/// Serve `router` until Ctrl+C or SIGTERM, then stop accepting connections and wait for in-flight
/// requests up to the configured shutdown timeout.
///
/// Every connection, plain or HTTPS, must send its request headers within 10 seconds and in at
/// most 64 KiB (else `431`), and at most 10,000 are open at once. Behind a proxy, set
/// `COLDFORGE_TRUSTED_PROXIES` to its addresses (see [`ClientIp`](crate::ClientIp)) so the action
/// rate limit sees visitors rather than the proxy.
///
/// Reads `coldforge.toml` from the current directory and applies environment overrides. The default
/// address is `127.0.0.1:3000`. Production mode requires `COLDFORGE_SECRET` and always adds `Secure`
/// to framework cookies.
///
/// With `COLDFORGE_REDIS_URL` (the `redis` feature), every instance shares the page cache and
/// [`shared_cached`](crate::cache::shared_cached) values through that Redis, and
/// `revalidate_tag` reaches them all.
///
/// With `COLDFORGE_PRERENDER` set to a folder, it serves nothing: it renders the static pages
/// and writes them there with the app's embedded files, in place of an earlier export, then
/// returns. `coldforge build --prerender <dir>` runs it.
///
/// With `COLDFORGE_TLS_CERT` and `COLDFORGE_TLS_KEY` (paths to a PEM certificate chain and
/// private key) it serves HTTPS instead, accepting hybrid post-quantum key exchange
/// (X25519MLKEM768), which current browsers choose. That needs the `tls` feature, which adds the
/// `tls` module.
///
/// # Errors
///
/// Returns an error if configuration is invalid, a key cannot be initialized, the address cannot
/// be bound, only one of the TLS variables is set, they are set without the `tls` feature, the
/// certificate or key cannot be loaded, or `COLDFORGE_TRUSTED_PROXIES` holds something that is not
/// an IP address or CIDR range.
pub async fn serve(router: Router) -> io::Result<()> {
    let config = ServerConfig::load(Path::new("."))?;
    crate::csrf::initialize_key(config.is_production())?;
    let router = router
        .layer(Extension(crate::multipart::UploadLimit(
            config.max_upload_bytes,
        )))
        .layer(Extension(crate::rate_limit::Limiters::new(
            config.rate_limits,
        )))
        .layer(Extension(config.streaming))
        .layer(Extension(config.links.clone()));
    let router = if config.is_production() {
        router
            .layer(Extension(Mode::Production))
            .layer(Extension(Arc::new(ProductionLimits::new(
                config.max_concurrent_requests,
                config.request_timeout,
            ))))
    } else {
        router
    };
    // A typo in the proxy list would otherwise trust nobody (or the wrong hosts) silently.
    crate::client_ip::trusted_proxies()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;

    // Several instances share the cache, and revalidate it together, through Redis.
    redis_cache().await?;

    // `coldforge build --prerender <dir>`: write the static pages and files, then stop.
    if let Some(dir) = std::env::var_os("COLDFORGE_PRERENDER") {
        return crate::cache::export(&router, Path::new(&dir)).await;
    }

    let tls = tls_paths()?;
    #[cfg(feature = "tls")]
    let tls = match tls {
        Some((cert, key)) => {
            let certificates =
                Arc::new(crate::tls::Certificates::load(cert.as_ref(), key.as_ref())?);
            let config = certificates.server_config()?;
            // Renewed certificates are picked up without a restart.
            tokio::spawn(certificates.watch());
            Some(config)
        }
        None => None,
    };

    let listener = TcpListener::bind(config.address()).await?;
    // Static pages are rendered once the port is ours, before the first request is taken.
    let _ = crate::cache::prerender(&router).await;
    let address = listener.local_addr()?;
    let scheme = if tls.is_some() { "https" } else { "http" };
    tracing::info!(%address, scheme, "coldforge listening");
    println!("coldforge listening on {scheme}://{address}");

    let (begin_drain, draining) = oneshot::channel();
    let (begin_stop, stopping) = oneshot::channel();
    let shutdown = async {
        shutdown_signal().await;
        let _ = begin_drain.send(());
        let _ = begin_stop.send(());
        // They would otherwise stay open until the time to finish runs out.
        crate::live::close_all();
    };
    #[cfg(feature = "tls")]
    if let Some(tls) = tls {
        let server = crate::tls::serve(listener, router, tls, shutdown);
        let server = with_jobs(server, stopping);
        return drain(server, draining, config.shutdown_timeout).await;
    }
    let server = crate::conn::serve(
        listener,
        router,
        crate::conn::Accept::Plain,
        crate::conn::Limits::DEFAULT,
        shutdown,
    );
    let server = with_jobs(server, stopping);
    drain(server, draining, config.shutdown_timeout).await
}

/// Run `server` to the end, and the app's background jobs: once `stopping` fires no new one
/// starts, and the running ones share the time requests have to finish.
async fn with_jobs(
    server: impl Future<Output = io::Result<()>>,
    stopping: oneshot::Receiver<()>,
) -> io::Result<()> {
    #[cfg(any(feature = "sqlite", feature = "postgres"))]
    {
        let jobs = async {
            // Also when the server ended by itself, which drops the sender.
            let _ = stopping.await;
            crate::jobs::stop_all().await;
        };
        let (result, ()) = tokio::join!(server, jobs);
        result
    }
    #[cfg(not(any(feature = "sqlite", feature = "postgres")))]
    {
        drop(stopping);
        server.await
    }
}

/// Run `server` to the end, but once `draining` fires give in-flight requests only `timeout`.
async fn drain(
    server: impl Future<Output = io::Result<()>>,
    draining: oneshot::Receiver<()>,
    timeout: Duration,
) -> io::Result<()> {
    tokio::select! {
        biased;
        result = server => result,
        () = async {
            if draining.await.is_err() {
                std::future::pending::<()>().await;
            }
            tokio::time::sleep(timeout).await;
        } => {
            tracing::warn!(timeout_seconds = timeout.as_secs(), "shutdown timed out");
            Ok(())
        }
    }
}

/// Connect the cache to the Redis `COLDFORGE_REDIS_URL` names, if it names one.
async fn redis_cache() -> io::Result<()> {
    let Some(url) = std::env::var_os("COLDFORGE_REDIS_URL").filter(|url| !url.is_empty()) else {
        return Ok(());
    };
    #[cfg(feature = "redis")]
    {
        let url = url.into_string().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "COLDFORGE_REDIS_URL is not UTF-8",
            )
        })?;
        crate::cache::connect_redis(&url).await?;
        tracing::info!("cache shared through Redis");
        Ok(())
    }
    #[cfg(not(feature = "redis"))]
    {
        let _ = url;
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "COLDFORGE_REDIS_URL is set but this build has no Redis: enable the `redis` feature \
             of the `coldforge` crate, or unset it",
        ))
    }
}

/// `COLDFORGE_TLS_CERT` and `COLDFORGE_TLS_KEY`: both or neither.
fn tls_paths() -> io::Result<Option<(OsString, OsString)>> {
    tls_paths_from(
        std::env::var_os("COLDFORGE_TLS_CERT"),
        std::env::var_os("COLDFORGE_TLS_KEY"),
    )
}

fn tls_paths_from(
    cert: Option<OsString>,
    key: Option<OsString>,
) -> io::Result<Option<(OsString, OsString)>> {
    let invalid = |message: &str| io::Error::new(io::ErrorKind::InvalidInput, message.to_owned());
    match (cert, key) {
        (None, None) => Ok(None),
        (Some(_), None) | (None, Some(_)) => Err(invalid(
            "set both COLDFORGE_TLS_CERT and COLDFORGE_TLS_KEY, or neither",
        )),
        #[cfg(feature = "tls")]
        (Some(cert), Some(key)) => Ok(Some((cert, key))),
        #[cfg(not(feature = "tls"))]
        (Some(_), Some(_)) => Err(invalid(
            "COLDFORGE_TLS_CERT is set but this build has no HTTPS: enable the `tls` feature \
             of the `coldforge` crate, or unset it and terminate TLS at a proxy",
        )),
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::error!(%error, "cannot listen for Ctrl+C");
            std::future::pending::<()>().await;
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(error) => {
                tracing::error!(%error, "cannot listen for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }
    tracing::info!("shutting down");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls_variables_come_in_pairs() {
        assert!(tls_paths_from(None, None).unwrap().is_none());
        let half = tls_paths_from(Some("cert.pem".into()), None).unwrap_err();
        assert!(half.to_string().contains("both"), "{half}");
        assert!(tls_paths_from(None, Some("key.pem".into())).is_err());
        let both = tls_paths_from(Some("cert.pem".into()), Some("key.pem".into()));
        #[cfg(feature = "tls")]
        assert!(both.unwrap().is_some());
        #[cfg(not(feature = "tls"))]
        assert!(both.unwrap_err().to_string().contains("`tls` feature"));
    }
}
