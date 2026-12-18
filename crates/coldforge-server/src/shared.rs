//! Redis, for apps that run several instances (the `redis` feature).
//!
//! - [`RedisStore`] keeps sessions where every instance finds them, so a visitor can land on
//!   any of them and a revoked session ends everywhere.
//! - With `COLDFORGE_REDIS_URL` set, `serve` connects the cache to Redis
//!   ([`connect_redis`](crate::cache::connect_redis)): a page one instance renders is served by
//!   all of them, [`shared_cached`](crate::cache::shared_cached) values are computed once for
//!   all, and [`revalidate_tag`](crate::cache::revalidate_tag) reaches every instance.
//!
//! Each instance keeps its own in-memory cache in front of Redis. A revalidation bumps the tag's
//! version in Redis, which every copy there was stored with, then is published to the other
//! instances, which drop their in-memory copies. A copy stored with an older version is never
//! served, so a message lost while an instance reconnects cannot bring back a stale page; after
//! a reconnection the instance also drops its whole in-memory cache, since it may have missed
//! some.

use std::collections::HashMap;
use std::io;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ::redis::aio::ConnectionManager;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};

use crate::session::{SessionStore, StoreFuture};

/// How long a page stays in Redis without being rendered again: every query string is its own
/// page, so they cannot stay forever.
const PAGE_TTL: Duration = Duration::from_secs(7 * 86_400);

/// Wait this long before connecting again after the revalidation channel drops.
const RECONNECT_AFTER: Duration = Duration::from_secs(1);

fn error(error: &::redis::RedisError) -> io::Error {
    io::Error::other(format!("redis: {error}"))
}

/// What every key starts with: `COLDFORGE_REDIS_PREFIX`, by default `cf:`, so apps can share
/// one Redis.
fn prefix() -> String {
    std::env::var("COLDFORGE_REDIS_PREFIX").unwrap_or_else(|_| "cf:".to_owned())
}

fn client(url: &str) -> io::Result<::redis::Client> {
    // The URL may hold a password: the error does not repeat it.
    ::redis::Client::open(url).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "the Redis URL is not valid: redis://[:password@]host[:port][/db] or rediss://...",
        )
    })
}

// ---------------------------------------------------------------------------------------------
// Sessions

/// A [`SessionStore`] in Redis, shared by every instance of the app. Records expire in Redis
/// with the session.
///
/// ```ignore
/// let sessions = Sessions::new(RedisStore::connect(&std::env::var("COLDFORGE_REDIS_URL")?).await?);
/// coldforge::serve(app::router().with_state(state).layer(Extension(sessions))).await
/// ```
///
/// Keys are `cf:session:<id>`, with the prefix from `COLDFORGE_REDIS_PREFIX`.
#[derive(Clone)]
pub struct RedisStore {
    connection: ConnectionManager,
    prefix: String,
}

impl RedisStore {
    /// Connect to the Redis at `url` (`redis://host:6379`, `rediss://` for TLS). The connection
    /// is kept, and made again when it drops.
    ///
    /// # Errors
    ///
    /// When the URL is not valid or Redis does not answer.
    pub async fn connect(url: &str) -> io::Result<Self> {
        let connection = client(url)?
            .get_connection_manager()
            .await
            .map_err(|e| error(&e))?;
        Ok(Self {
            connection,
            prefix: prefix(),
        })
    }

    fn key(&self, id: &str) -> String {
        format!("{}session:{id}", self.prefix)
    }
}

impl std::fmt::Debug for RedisStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RedisStore")
            .field("prefix", &self.prefix)
            .finish_non_exhaustive()
    }
}

impl SessionStore for RedisStore {
    fn load<'a>(&'a self, id: &'a str) -> StoreFuture<'a, Option<String>> {
        Box::pin(async move {
            let mut connection = self.connection.clone();
            ::redis::cmd("GET")
                .arg(self.key(id))
                .query_async(&mut connection)
                .await
                .map_err(|e| error(&e))
        })
    }

    fn save<'a>(&'a self, id: &'a str, record: String, ttl: Duration) -> StoreFuture<'a, ()> {
        Box::pin(async move {
            let mut connection = self.connection.clone();
            ::redis::cmd("SET")
                .arg(self.key(id))
                .arg(record)
                .arg("PX")
                .arg(millis(ttl).max(1))
                .query_async::<()>(&mut connection)
                .await
                .map_err(|e| error(&e))
        })
    }

    fn delete<'a>(&'a self, id: &'a str) -> StoreFuture<'a, ()> {
        Box::pin(async move {
            let mut connection = self.connection.clone();
            ::redis::cmd("DEL")
                .arg(self.key(id))
                .query_async::<()>(&mut connection)
                .await
                .map_err(|e| error(&e))
        })
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, millis)
}

// ---------------------------------------------------------------------------------------------
// The shared cache

/// The cache's connection, once [`connect`] has run.
pub(crate) struct Shared {
    connection: ConnectionManager,
    prefix: String,
    /// Tags revalidated here whose new version is not yet in Redis: copies with them are not
    /// read from Redis meanwhile, since they may be the ones just dropped.
    pending: Mutex<HashMap<String, usize>>,
}

static SHARED: OnceLock<Shared> = OnceLock::new();

/// The shared cache, when the app connected one.
pub(crate) fn get() -> Option<&'static Shared> {
    SHARED.get()
}

/// A value as Redis keeps it: with the versions of its tags when it was computed, and when.
#[derive(Serialize, Deserialize)]
struct Envelope {
    versions: Vec<u64>,
    at: u64,
    value: String,
}

/// Connect the cache to Redis and listen for revalidations from the other instances. Returns
/// once the listener is subscribed.
pub(crate) async fn connect(url: &str) -> io::Result<()> {
    let client = client(url)?;
    let connection = client
        .get_connection_manager()
        .await
        .map_err(|e| error(&e))?;
    let prefix = prefix();
    let channel = format!("{prefix}revalidate");
    let shared = Shared {
        connection,
        prefix,
        pending: Mutex::new(HashMap::new()),
    };
    if SHARED.set(shared).is_err() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "the cache is already connected to Redis",
        ));
    }
    let (subscribed, ready) = tokio::sync::oneshot::channel();
    tokio::spawn(listen(client, channel, subscribed));
    ready.await.unwrap_or_else(|_| {
        Err(io::Error::other(
            "redis: the revalidation listener stopped before it subscribed",
        ))
    })
}

/// Drop the in-memory copies of every tag another instance revalidates, for as long as the app
/// runs. The first subscription's outcome goes to `subscribed`; later, the connection is made
/// again whenever it drops.
async fn listen(
    client: ::redis::Client,
    channel: String,
    subscribed: tokio::sync::oneshot::Sender<io::Result<()>>,
) {
    let mut subscribed = Some(subscribed);
    loop {
        let pubsub = match client.get_async_pubsub().await {
            Ok(mut pubsub) => match pubsub.subscribe(&channel).await {
                Ok(()) => Ok(pubsub),
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        };
        match pubsub {
            Ok(pubsub) => {
                match subscribed.take() {
                    Some(first) => {
                        let _ = first.send(Ok(()));
                    }
                    // Revalidations may have gone by while it was away.
                    None => crate::cache::forget_all(),
                }
                let mut messages = pubsub.into_on_message();
                while let Some(message) = messages.next().await {
                    if let Ok(tag) = message.get_payload::<String>() {
                        crate::cache::revalidate_here(&tag);
                    }
                }
                tracing::warn!("redis: the revalidation channel dropped; connecting again");
                crate::cache::forget_all();
            }
            Err(e) => {
                if let Some(first) = subscribed.take() {
                    let _ = first.send(Err(error(&e)));
                    return;
                }
                tracing::warn!(error = %e, "redis: cannot listen for revalidations");
            }
        }
        tokio::time::sleep(RECONNECT_AFTER).await;
    }
}

impl Shared {
    fn key(&self, key: &str) -> String {
        format!("{}{key}", self.prefix)
    }

    fn tag_keys(&self, tags: &[&str]) -> Vec<String> {
        tags.iter()
            .map(|tag| format!("{}tag:{tag}", self.prefix))
            .collect()
    }

    fn pending(&self) -> std::sync::MutexGuard<'_, HashMap<String, usize>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_pending(&self, tags: &[&str]) -> bool {
        let pending = self.pending();
        tags.iter().any(|tag| pending.contains_key(*tag))
    }

    /// The current versions of `tags`, to store with what is computed next. `None` when Redis
    /// does not answer: then nothing is stored there.
    pub(crate) async fn versions(&self, tags: &[&str]) -> Option<Vec<u64>> {
        if tags.is_empty() {
            return Some(Vec::new());
        }
        let mut connection = self.connection.clone();
        let versions: Vec<Option<u64>> = ::redis::cmd("MGET")
            .arg(self.tag_keys(tags))
            .query_async(&mut connection)
            .await
            .map_err(|e| tracing::warn!(error = %e, "redis: cannot read tag versions"))
            .ok()?;
        Some(
            versions
                .into_iter()
                .map(Option::unwrap_or_default)
                .collect(),
        )
    }

    /// The value under `key` and its age, if every one of `tags` still has the version it was
    /// stored with.
    pub(crate) async fn load(&self, key: &str, tags: &[&str]) -> Option<(String, Duration)> {
        if self.is_pending(tags) {
            return None;
        }
        let mut connection = self.connection.clone();
        let mut pipe = ::redis::pipe();
        pipe.cmd("GET").arg(self.key(key));
        if !tags.is_empty() {
            pipe.cmd("MGET").arg(self.tag_keys(tags));
        }
        let (stored, versions): (Option<String>, Vec<Option<u64>>) = if tags.is_empty() {
            let (stored,): (Option<String>,) = pipe
                .query_async(&mut connection)
                .await
                .map_err(|e| tracing::warn!(error = %e, "redis: cannot read the cache"))
                .ok()?;
            (stored, Vec::new())
        } else {
            pipe.query_async(&mut connection)
                .await
                .map_err(|e| tracing::warn!(error = %e, "redis: cannot read the cache"))
                .ok()?
        };
        let envelope: Envelope = serde_json::from_str(&stored?).ok()?;
        let current: Vec<u64> = versions
            .into_iter()
            .map(Option::unwrap_or_default)
            .collect();
        if envelope.versions != current {
            return None;
        }
        let age = Duration::from_millis(now_millis().saturating_sub(envelope.at));
        Some((envelope.value, age))
    }

    /// Keep `value` under `key` for `ttl`, with the tag versions read before it was computed.
    pub(crate) async fn save(&self, key: &str, value: String, versions: Vec<u64>, ttl: Duration) {
        let envelope = Envelope {
            versions,
            at: now_millis(),
            value,
        };
        let Ok(envelope) = serde_json::to_string(&envelope) else {
            return;
        };
        let mut connection = self.connection.clone();
        let saved = ::redis::cmd("SET")
            .arg(self.key(key))
            .arg(envelope)
            .arg("PX")
            .arg(millis(ttl).max(1))
            .query_async::<()>(&mut connection)
            .await;
        if let Err(e) = saved {
            tracing::warn!(error = %e, "redis: cannot write to the cache");
        }
    }

    /// Keep a page: for [`PAGE_TTL`], whatever its own settings, since a stale page is still
    /// served while it renders again.
    pub(crate) async fn save_page(&self, key: &str, value: String, versions: Vec<u64>) {
        self.save(key, value, versions, PAGE_TTL).await;
    }

    /// Drop the value under `key`.
    pub(crate) async fn remove(&self, key: &str) {
        let mut connection = self.connection.clone();
        let removed = ::redis::cmd("DEL")
            .arg(self.key(key))
            .query_async::<()>(&mut connection)
            .await;
        if let Err(e) = removed {
            tracing::warn!(error = %e, "redis: cannot write to the cache");
        }
    }

    /// Bump `tag`'s version in Redis, which drops every copy there, then tell the other
    /// instances. Until the bump lands, this instance does not read copies with the tag.
    pub(crate) fn revalidate(&'static self, tag: &str) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            tracing::warn!(
                tag,
                "redis: revalidate_tag outside the runtime reaches this instance only"
            );
            return;
        };
        *self.pending().entry(tag.to_owned()).or_default() += 1;
        let tag = tag.to_owned();
        runtime.spawn(async move {
            let mut connection = self.connection.clone();
            let tag_key = self.tag_keys(&[&tag]).remove(0);
            let channel = format!("{}revalidate", self.prefix);
            let done = ::redis::pipe()
                .cmd("INCR")
                .arg(&tag_key)
                .ignore()
                .cmd("PUBLISH")
                .arg(&channel)
                .arg(&tag)
                .ignore()
                .query_async::<()>(&mut connection)
                .await;
            if let Err(e) = done {
                tracing::error!(tag, error = %e, "redis: cannot revalidate the tag on other instances");
            }
            let mut pending = self.pending();
            if let Some(count) = pending.get_mut(&tag) {
                *count -= 1;
                if *count == 0 {
                    pending.remove(&tag);
                }
            }
        });
    }
}
