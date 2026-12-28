//! Sessions: small per-visitor data kept in an encrypted cookie.
//!
//! The whole session lives in the `cf_session` cookie (`__Host-cf_session` over HTTPS), encrypted and authenticated with
//! XChaCha20-Poly1305 under a key derived from `COLDFORGE_SECRET`. The browser holds it but can
//! neither read nor change it, and every instance with the same secret reads it, so there is no
//! store to run. The price: it must stay small (a cookie is at most about 4 KB), and a session
//! cannot be revoked from the server before it expires. Keep ids in it, not records.
//!
//! With a [`SessionStore`] installed ([`Sessions`], as an `Extension` around the router), the
//! data moves to the store and the cookie carries only a sealed random id: the session can then
//! be revoked from the server ([`Sessions::revoke`]), and grows past the cookie's 4 KB.
//!
//! The generated router loads the cookie once per request, before `middleware.rs`, and writes it
//! back only when something changed. Pages, layouts, actions, handlers and middleware all see the
//! same [`Session`], so a value set in an action is there for the page it redirects to.

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::convert::Infallible;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::{FromRequestParts, Request};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hmac::{Hmac, Mac};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::Sha256;

use crate::{Error, csrf};

/// The cookie that holds the session. It is also the associated data of the encryption, so the
/// same sealed value works under either of the names below.
const COOKIE: &str = "cf_session";
/// The session cookie over HTTPS: the `__Host-` prefix stops a sibling subdomain from planting a
/// session of its own (cookie tossing).
const SECURE_COOKIE: &str = "__Host-cf_session";

/// The cookie name for a request: the prefixed one when cookies are `Secure`. Never the other one.
const fn cookie_name(secure: bool) -> &'static str {
    if secure { SECURE_COOKIE } else { COOKIE }
}
/// How long a session lasts after it was last written: 14 days.
pub const MAX_AGE_SECONDS: u64 = 14 * 24 * 60 * 60;
/// Browsers keep cookies up to 4096 bytes, name and attributes included.
const MAX_COOKIE_LEN: usize = 4000;
const NONCE_LEN: usize = 24;

/// What the cookie decrypts to.
#[derive(Serialize, Deserialize, Default)]
struct Stored {
    /// When it expires, in seconds since 1970.
    exp: u64,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    data: Map<String, Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    flash: BTreeMap<String, String>,
    /// With a store: the id the data is kept under. The cookie then holds only this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sid: Option<String>,
}

struct Inner {
    stored: Stored,
    /// The browser sent a valid session cookie.
    from_cookie: bool,
    /// Something was written, so the cookie must be sent again (or removed).
    changed: bool,
    /// A page read or wrote the session, so the response depends on who asked.
    used: bool,
    secure: bool,
    /// A store keeps the data; the cookie holds `stored.sid`.
    stored_server_side: bool,
    /// A store record to delete when saving: the id before [`Session::renew`] or
    /// [`Session::clear`].
    retired: Option<String>,
    /// A CSRF token minted by [`Session::renew`], sent as a cookie when saving.
    csrf: Option<String>,
    /// The page is fetched ahead of a click that may never come, or again for its `<Live>`
    /// blocks: it must not extend the session.
    speculative: bool,
}

/// The visitor's session: typed values that last across requests, and flash messages that last
/// until they are shown.
///
/// Take it as an argument in a page, layout, action, `route.rs` handler or `middleware.rs`:
///
/// ```ignore
/// #[action]
/// async fn sign_in(session: Session, Form(input): Form<SignIn>) -> Result<Redirect> {
///     let user = check_password(&input).await?;
///     session.insert("user_id", user.id)?;
///     session.flash("notice", "Welcome back.");
///     Ok(Redirect::to(Route::Home))
/// }
///
/// #[layout]
/// async fn layout(children: Children, session: Session) -> View {
///     let notice = session.take_flash("notice");
///     view! { /* ... */ }
/// }
/// ```
///
/// The data is encrypted, so the visitor cannot read or forge it, but it lives in a cookie: keep it
/// small (ids, not records). A session lasts 14 days after it was last written, and is renewed
/// when used after half of that. Responses that use it receive `Cache-Control: private, no-store`.
#[derive(Clone)]
pub struct Session {
    inner: Arc<Mutex<Inner>>,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The values may be secrets: show only their names.
        let inner = self.lock_quiet();
        f.debug_struct("Session")
            .field("keys", &inner.stored.data.keys().collect::<Vec<_>>())
            .field("flash", &inner.stored.flash.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl Session {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        let mut inner = self.lock_quiet();
        inner.used = true;
        inner
    }

    fn lock_quiet(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The value stored under `key`, or `None` if there is none or it is not a `T`.
    #[must_use]
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        let inner = self.lock();
        let value = inner.stored.data.get(key)?;
        T::deserialize(value).ok()
    }

    /// Whether a value is stored under `key`.
    #[must_use]
    pub fn contains(&self, key: &str) -> bool {
        self.lock().stored.data.contains_key(key)
    }

    /// Store `value` under `key`, replacing what was there.
    ///
    /// # Errors
    ///
    /// Fails (a 500) if `value` cannot be turned into JSON, like a map with non-string keys.
    pub fn insert<T: Serialize>(&self, key: impl Into<String>, value: T) -> Result<(), Error> {
        let value = serde_json::to_value(value)?;
        let mut inner = self.lock();
        inner.stored.data.insert(key.into(), value);
        inner.changed = true;
        Ok(())
    }

    /// Take the value under `key` out of the session.
    pub fn remove<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        let mut inner = self.lock();
        let value = inner.stored.data.remove(key)?;
        inner.changed = true;
        T::deserialize(value).ok()
    }

    /// Forget everything, flash messages included, and delete the cookie. Use it to sign out.
    /// With a store, the record is deleted too.
    pub fn clear(&self) {
        let mut inner = self.lock();
        inner.stored.data.clear();
        inner.stored.flash.clear();
        inner.changed = true;
        if let Some(sid) = inner.stored.sid.take() {
            inner.retired.get_or_insert(sid);
        }
    }

    /// Give the session a new identity, keeping its data. Call it on sign-in and whenever
    /// privileges change, then redirect:
    ///
    /// - a new CSRF token is sent, so a token seen before sign-in is worthless after it;
    /// - with a [`SessionStore`], the data moves to a new id and the old one is deleted, so a
    ///   session id planted or seen before sign-in (session fixation) leads nowhere.
    ///
    /// Forms rendered earlier in the same request carry the old token: renew in an action that
    /// redirects.
    pub fn renew(&self) {
        let mut inner = self.lock();
        inner.csrf = csrf::mint();
        inner.changed = true;
        if let Some(sid) = inner.stored.sid.take() {
            inner.retired.get_or_insert(sid);
        }
        if inner.stored_server_side {
            inner.stored.sid = new_id();
        }
    }

    /// The id the session is stored under, with a [`SessionStore`]: keep it (with the user's
    /// id, say) to [`revoke`](Sessions::revoke) it later. `None` without a store, or before
    /// anything was stored.
    #[must_use]
    pub fn id(&self) -> Option<String> {
        self.lock_quiet().stored.sid.clone()
    }

    /// The session's size as JSON, for deciding what more fits in its cookie.
    pub(crate) fn approximate_len(&self) -> usize {
        serde_json::to_string(&self.lock_quiet().stored).map_or(usize::MAX, |json| json.len())
    }

    /// The failed post kept for `page` (see `submit::back_with`), taken out of the session.
    /// Looking does not count as using the session; taking does.
    pub(crate) fn take_submission(&self, page: &str) -> Option<crate::invalid::Submission> {
        let mut inner = self.lock_quiet();
        let value = inner.stored.data.get(crate::invalid::SUBMISSION_KEY)?;
        let flashed = crate::invalid::Flashed::deserialize(value).ok();
        if flashed.as_ref().is_some_and(|flashed| flashed.page != page) {
            return None;
        }
        inner.stored.data.remove(crate::invalid::SUBMISSION_KEY);
        inner.used = true;
        inner.changed = true;
        flashed.map(crate::invalid::Flashed::into_submission)
    }

    /// The CSRF token [`renew`](Self::renew) minted, which forms rendered after it carry.
    pub(crate) fn renewed_csrf(&self) -> Option<String> {
        self.lock_quiet().csrf.clone()
    }

    /// Leave a message for the next page that asks for it with [`take_flash`](Self::take_flash),
    /// like "Saved." before a redirect.
    pub fn flash(&self, key: impl Into<String>, message: impl Into<String>) {
        let mut inner = self.lock();
        inner.stored.flash.insert(key.into(), message.into());
        inner.changed = true;
    }

    /// The flash message under `key`, removed so it shows once.
    #[must_use]
    pub fn take_flash(&self, key: &str) -> Option<String> {
        let mut inner = self.lock();
        let message = inner.stored.flash.remove(key)?;
        inner.changed = true;
        Some(message)
    }

    /// Every flash message, removed: an island that called an action shows them itself, so they
    /// must not wait for the next page too.
    pub(crate) fn take_all_flash(&self) -> BTreeMap<String, String> {
        let mut inner = self.lock();
        if inner.stored.flash.is_empty() {
            return BTreeMap::new();
        }
        inner.changed = true;
        std::mem::take(&mut inner.stored.flash)
    }

    /// Something waits for the next page that is really shown: a flash message or a failed post.
    fn has_waiting(&self) -> bool {
        let inner = self.lock_quiet();
        !inner.stored.flash.is_empty()
            || inner
                .stored
                .data
                .contains_key(crate::invalid::SUBMISSION_KEY)
    }

    /// A page read or wrote the session.
    pub(crate) fn was_used(&self) -> bool {
        self.lock_quiet().used
    }

    /// Something was written to the session.
    pub(crate) fn was_changed(&self) -> bool {
        self.lock_quiet().changed
    }

    /// The browser sent no valid session cookie: this is the empty session every such visitor
    /// has.
    pub(crate) fn is_anonymous(&self) -> bool {
        !self.lock_quiet().from_cookie
    }

    /// The empty session of a visitor without cookies, for a render nobody asked for.
    pub(crate) fn anonymous(parts: &axum::http::request::Parts) -> Self {
        let secure = crate::submit::secure_cookies(&parts.extensions, &parts.uri, &parts.headers);
        Self::load(&HeaderMap::new(), secure, 0)
    }

    /// Read the session from the request's cookies. An expired, forged or unreadable cookie gives
    /// an empty session.
    pub(crate) fn load(headers: &HeaderMap, secure: bool, now: u64) -> Self {
        let stored =
            csrf::cookie_values(headers, cookie_name(secure)).find_map(|value| open(value, now));
        let from_cookie = stored.is_some();
        Self::new(stored.unwrap_or_default(), from_cookie, secure, false)
    }

    fn new(stored: Stored, from_cookie: bool, secure: bool, stored_server_side: bool) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                stored,
                from_cookie,
                changed: false,
                used: false,
                secure,
                stored_server_side,
                retired: None,
                csrf: None,
                speculative: false,
            })),
        }
    }

    /// Read the session from the cookie's id and `store`. A revoked or expired id gives an empty
    /// session. A cookie from before the store was installed keeps its data, which moves to the
    /// store when next written.
    async fn load_stored(
        headers: &HeaderMap,
        secure: bool,
        now: u64,
        store: &Sessions,
    ) -> io::Result<Self> {
        let cookie =
            csrf::cookie_values(headers, cookie_name(secure)).find_map(|value| open(value, now));
        let stored = match cookie {
            Some(Stored { sid: Some(sid), .. }) => match store.0.load(&sid).await? {
                Some(record) => serde_json::from_str::<Stored>(&record)
                    .ok()
                    .filter(|stored| stored.exp > now)
                    .map(|stored| Stored {
                        sid: Some(sid),
                        ..stored
                    }),
                None => None,
            },
            other => other,
        };
        let from_cookie = stored.is_some();
        Ok(Self::new(
            stored.unwrap_or_default(),
            from_cookie,
            secure,
            true,
        ))
    }

    /// Write the session into `response`: the cookie if it changed (or is due for renewal), and
    /// `Cache-Control: private, no-store` if the page used it.
    pub(crate) fn save(&self, response: &mut Response, now: u64) -> Result<(), Error> {
        let mut inner = self.lock_quiet();
        let secure = inner.secure;
        match decide(&mut inner, response, now) {
            Write::Nothing => Ok(()),
            Write::Remove => set_session_cookie(response, secure, None),
            Write::Seal => {
                let value = seal(&inner.stored)?;
                set_session_cookie(response, secure, Some(&value))
            }
        }
    }

    /// [`save`](Self::save) with a store: the data goes to `store`, the cookie gets the id.
    async fn save_stored(
        &self,
        response: &mut Response,
        now: u64,
        store: &Sessions,
    ) -> Result<(), Error> {
        let (write, retired, emptied, record, cookie, secure) = {
            let mut inner = self.lock_quiet();
            let write = decide(&mut inner, response, now);
            let retired = inner.retired.take();
            // Emptied (its last value removed, its last flash read): the cookie goes, and so
            // must the record, or the old cookie would bring the removed values back.
            let emptied = match write {
                Write::Remove => inner
                    .stored
                    .sid
                    .take()
                    .filter(|sid| retired.as_ref() != Some(sid)),
                _ => None,
            };
            let mut record = None;
            let mut cookie = None;
            if matches!(write, Write::Seal) {
                if inner.stored.sid.is_none() {
                    inner.stored.sid = new_id();
                }
                let sid = inner
                    .stored
                    .sid
                    .clone()
                    .ok_or_else(|| Error::internal("no randomness for a session id"))?;
                record = Some((
                    sid.clone(),
                    serde_json::to_string(&Stored {
                        exp: inner.stored.exp,
                        data: inner.stored.data.clone(),
                        flash: inner.stored.flash.clone(),
                        sid: None,
                    })?,
                ));
                cookie = Some(Stored {
                    exp: inner.stored.exp,
                    sid: Some(sid),
                    ..Stored::default()
                });
            }
            (write, retired, emptied, record, cookie, inner.secure)
        };
        let failed = |error: io::Error| Error::internal(format!("session store: {error}"));
        for gone in [retired, emptied].into_iter().flatten() {
            store.0.delete(&gone).await.map_err(failed)?;
        }
        match write {
            Write::Nothing => Ok(()),
            Write::Remove => set_session_cookie(response, secure, None),
            Write::Seal => {
                let (Some((sid, record)), Some(cookie)) = (record, cookie) else {
                    return Err(Error::internal("session record missing"));
                };
                let ttl = Duration::from_secs(cookie.exp.saturating_sub(now));
                store.0.save(&sid, record, ttl).await.map_err(failed)?;
                set_session_cookie(response, secure, Some(&seal(&cookie)?))
            }
        }
    }
}

/// What saving a session writes.
enum Write {
    Nothing,
    Remove,
    Seal,
}

/// Mark the response private if the session was used, send a renewed CSRF token, and decide
/// what happens to the cookie.
fn decide(inner: &mut Inner, response: &mut Response, now: u64) -> Write {
    if !inner.used {
        return Write::Nothing;
    }
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, crate::http::PRIVATE_NO_STORE);
    if let Some(cookie) = inner
        .csrf
        .take()
        .and_then(|token| csrf::set_cookie(&token, inner.secure))
    {
        response.headers_mut().append(header::SET_COOKIE, cookie);
    }
    let renew = !inner.speculative
        && inner.from_cookie
        && inner.stored.exp.saturating_sub(now) < MAX_AGE_SECONDS / 2;
    if !inner.changed && !renew {
        return Write::Nothing;
    }
    if inner.stored.data.is_empty() && inner.stored.flash.is_empty() {
        if inner.from_cookie {
            Write::Remove
        } else {
            Write::Nothing
        }
    } else {
        if !(inner.speculative && inner.from_cookie) {
            inner.stored.exp = now.saturating_add(MAX_AGE_SECONDS);
        }
        Write::Seal
    }
}

/// Append the session cookie: `value`, or a deletion.
fn set_session_cookie(
    response: &mut Response,
    secure: bool,
    value: Option<&str>,
) -> Result<(), Error> {
    let name = cookie_name(secure);
    let cookie = match value {
        None => format!("{name}=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax"),
        Some(value) => {
            format!("{name}={value}; Path=/; Max-Age={MAX_AGE_SECONDS}; HttpOnly; SameSite=Lax")
        }
    };
    let cookie = if secure { cookie + "; Secure" } else { cookie };
    if cookie.len() > MAX_COOKIE_LEN {
        return Err(Error::internal(format!(
            "the session is {} bytes as a cookie, over the {MAX_COOKIE_LEN} browsers keep: \
             store ids in it, not records, or install a SessionStore",
            cookie.len()
        )));
    }
    let cookie = HeaderValue::try_from(cookie)
        .map_err(|_| Error::internal("the session cookie is not a valid header"))?;
    response.headers_mut().append(header::SET_COOKIE, cookie);
    Ok(())
}

/// A fresh session id: 32 random bytes, URL-safe base64.
fn new_id() -> Option<String> {
    csrf::random::<32>().map(|bytes| URL_SAFE_NO_PAD.encode(bytes))
}

/// What a [`SessionStore`] returns.
pub type StoreFuture<'a, T> = Pin<Box<dyn Future<Output = io::Result<T>> + Send + 'a>>;

/// Where sessions are kept server-side, by id. Records are opaque strings (JSON) that expire
/// after `ttl`.
///
/// [`MemoryStore`] keeps them in this process; the `redis` feature adds `RedisStore`, shared by
/// every instance. A failing store answers the request with a 500 rather than treat the visitor
/// as signed out.
pub trait SessionStore: Send + Sync + 'static {
    /// The record under `id`, or `None` if there is none (or it expired).
    fn load<'a>(&'a self, id: &'a str) -> StoreFuture<'a, Option<String>>;
    /// Keep `record` under `id` for `ttl`, replacing what was there.
    fn save<'a>(&'a self, id: &'a str, record: String, ttl: Duration) -> StoreFuture<'a, ()>;
    /// Forget `id`. Deleting an id that is not there succeeds.
    fn delete<'a>(&'a self, id: &'a str) -> StoreFuture<'a, ()>;
}

/// Server-side sessions: install it around the router, and keep a clone to revoke sessions.
///
/// ```ignore
/// let sessions = Sessions::new(MemoryStore::new());
/// let state = AppState { sessions: sessions.clone(), /* ... */ };
/// coldforge::serve(app::router().with_state(state).layer(Extension(sessions))).await
/// ```
///
/// Then [`Session::id`] names each session, and [`Sessions::revoke`] ends one at once, say every
/// session of a user whose password changed.
#[derive(Clone)]
pub struct Sessions(Arc<dyn SessionStore>);

impl Sessions {
    /// Keep sessions in `store`.
    pub fn new(store: impl SessionStore) -> Self {
        Self(Arc::new(store))
    }

    /// End the session stored under `id`: its next request is anonymous.
    ///
    /// # Errors
    ///
    /// Returns the store's error.
    pub async fn revoke(&self, id: &str) -> io::Result<()> {
        self.0.delete(id).await
    }
}

impl std::fmt::Debug for Sessions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sessions").finish_non_exhaustive()
    }
}

/// A [`SessionStore`] in this process's memory: for one instance, and for tests. Sessions end
/// when the process does.
#[derive(Debug, Default)]
pub struct MemoryStore {
    records: Mutex<HashMap<String, (String, Instant)>>,
}

impl MemoryStore {
    /// An empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn records(&self) -> MutexGuard<'_, HashMap<String, (String, Instant)>> {
        self.records.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl SessionStore for MemoryStore {
    fn load<'a>(&'a self, id: &'a str) -> StoreFuture<'a, Option<String>> {
        let record = self
            .records()
            .get(id)
            .filter(|(_, expires)| *expires > Instant::now())
            .map(|(record, _)| record.clone());
        Box::pin(std::future::ready(Ok(record)))
    }

    fn save<'a>(&'a self, id: &'a str, record: String, ttl: Duration) -> StoreFuture<'a, ()> {
        let now = Instant::now();
        let mut records = self.records();
        // Expired records are swept as the table grows, so it stays near the live sessions.
        if records.len() >= 1024 && records.len().is_power_of_two() {
            records.retain(|_, (_, expires)| *expires > now);
        }
        records.insert(id.to_owned(), (record, now + ttl));
        Box::pin(std::future::ready(Ok(())))
    }

    fn delete<'a>(&'a self, id: &'a str) -> StoreFuture<'a, ()> {
        self.records().remove(id);
        Box::pin(std::future::ready(Ok(())))
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Session {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Response> {
        if let Some(session) = parts.extensions.get::<Self>() {
            return Ok(session.clone());
        }
        if key().is_none() {
            return Err(Error::internal("sessions need a key, and there is none").into_response());
        }
        Err(Error::internal(
            "no session on this request: serve the router from `coldforge::app!()`, which \
             installs them",
        )
        .into_response())
    }
}

impl<S: Send + Sync> axum::extract::OptionalFromRequestParts<S> for Session {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Option<Self>, Infallible> {
        Ok(parts.extensions.get::<Self>().cloned())
    }
}

/// The layer that loads the session before the app runs and saves it after.
pub(crate) async fn layer(mut request: Request, next: Next) -> Response {
    let now = now();
    let secure =
        crate::submit::secure_cookies(request.extensions(), request.uri(), request.headers());
    let store = request.extensions().get::<Sessions>().cloned();
    let session = match &store {
        None => Session::load(request.headers(), secure, now),
        Some(store) => match Session::load_stored(request.headers(), secure, now, store).await {
            Ok(session) => session,
            Err(error) => {
                tracing::error!(%error, "cannot read the session store");
                let mut response =
                    Error::internal(format!("session store: {error}")).into_response();
                response
                    .headers_mut()
                    .insert(header::CACHE_CONTROL, crate::http::PRIVATE_NO_STORE);
                return response;
            }
        },
    };
    if crate::links::is_speculative(request.headers()) || crate::live::is_refresh(request.headers())
    {
        // Rendered now, the message would be used up on a page nobody may open.
        if session.has_waiting() {
            return crate::links::refuse();
        }
        session.lock_quiet().speculative = true;
    }
    request.extensions_mut().insert(session.clone());
    // The page a failed post was sent back to: it shows the post's errors and input, as `422`.
    let restored = if request.method() == axum::http::Method::GET
        && let Some(page) = request
            .uri()
            .path_and_query()
            .map(|page| page.as_str().to_owned())
        && let Some(submission) = session.take_submission(&page)
    {
        request.extensions_mut().insert(Arc::new(submission));
        true
    } else {
        false
    };
    let mut response = next.run(request).await;
    if restored && response.status() == axum::http::StatusCode::OK {
        *response.status_mut() = axum::http::StatusCode::UNPROCESSABLE_ENTITY;
    }
    let saved = match &store {
        None => session.save(&mut response, now),
        Some(store) => session.save_stored(&mut response, now, store).await,
    };
    match saved {
        Ok(()) => response,
        Err(error) => {
            let mut response = error.into_response();
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, crate::http::PRIVATE_NO_STORE);
            response
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// The session key: the CSRF key put through HMAC, so the two uses never share a key.
fn key() -> Option<&'static [u8; 32]> {
    static KEY: std::sync::OnceLock<Option<[u8; 32]>> = std::sync::OnceLock::new();
    KEY.get_or_init(|| derive_key(csrf::key()?)).as_ref()
}

fn derive_key(csrf_key: &[u8; 32]) -> Option<[u8; 32]> {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(csrf_key).ok()?;
    mac.update(b"coldforge-session-key");
    Some(mac.finalize().into_bytes().into())
}

fn cipher() -> Option<XChaCha20Poly1305> {
    XChaCha20Poly1305::new_from_slice(key()?).ok()
}

/// Encrypt `stored` into a cookie value: a random nonce and the ciphertext, in URL-safe base64.
fn seal(stored: &Stored) -> Result<String, Error> {
    let json = serde_json::to_vec(stored)?;
    let cipher =
        cipher().ok_or_else(|| Error::internal("sessions need a key, and there is none"))?;
    let nonce: [u8; NONCE_LEN] =
        csrf::random().ok_or_else(|| Error::internal("no randomness for a session nonce"))?;
    let sealed = cipher
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: &json,
                aad: COOKIE.as_bytes(),
            },
        )
        .map_err(|_| Error::internal("cannot encrypt the session"))?;
    let mut bytes = Vec::with_capacity(NONCE_LEN + sealed.len());
    bytes.extend_from_slice(&nonce);
    bytes.extend_from_slice(&sealed);
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// Decrypt a cookie value, or `None` if this server did not make it or it has expired.
fn open(value: &str, now: u64) -> Option<Stored> {
    if value.len() > MAX_COOKIE_LEN {
        return None;
    }
    let bytes = URL_SAFE_NO_PAD.decode(value).ok()?;
    if bytes.len() <= NONCE_LEN {
        return None;
    }
    let (nonce, sealed) = bytes.split_at(NONCE_LEN);
    let nonce = <&XNonce>::try_from(nonce).ok()?;
    let json = cipher()?
        .decrypt(
            nonce,
            Payload {
                msg: sealed,
                aad: COOKIE.as_bytes(),
            },
        )
        .ok()?;
    let stored: Stored = serde_json::from_slice(&json).ok()?;
    (stored.exp > now).then_some(stored)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::body::Body;
    use axum::http::StatusCode;
    use axum::routing::get;
    use tower::ServiceExt;

    const NOW: u64 = 1_800_000_000;

    fn unhex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
            .collect()
    }

    /// Cookies sealed before an upgrade of the crypto crates must still open, so the session key
    /// and a sealed body are pinned to what hmac 0.12 and chacha20poly1305 0.10 produced.
    #[test]
    fn cookies_sealed_before_the_crypto_upgrade_still_open() {
        // The CSRF key of the secret "0123456789abcdef0123456789abcdef" (pinned in `csrf`).
        let csrf_key: [u8; 32] =
            unhex("3eb1bd439947eb762998e566ccc2e099c791118b2f40579cc4f7da2b5061b7f9")
                .try_into()
                .unwrap();
        let key = derive_key(&csrf_key).unwrap();
        assert_eq!(
            key.to_vec(),
            unhex("d3dfca067d08049da967e34bc25af356a25efdccb9ecd8f34850620d0b2d2078")
        );
        // As `open` reads a cookie: nonce first, then the ciphertext.
        let mut bytes = vec![5; NONCE_LEN];
        bytes.extend(unhex("168d82f5bbe93fe95ad74121349e44cb4d1f30bec0b1d6508a"));
        let (nonce, sealed) = bytes.split_at(NONCE_LEN);
        let json = XChaCha20Poly1305::new_from_slice(&key)
            .unwrap()
            .decrypt(
                <&XNonce>::try_from(nonce).unwrap(),
                Payload {
                    msg: sealed,
                    aad: COOKIE.as_bytes(),
                },
            )
            .unwrap();
        assert_eq!(json, br#"{"exp":1}"#);
    }

    fn set_cookie(response: &Response) -> Option<String> {
        response
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    }

    /// `cf_session=<value>` from a `Set-Cookie` line.
    fn pair(set_cookie: &str) -> String {
        set_cookie.split(';').next().unwrap_or_default().to_owned()
    }

    fn headers(cookie: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, HeaderValue::try_from(cookie).unwrap());
        headers
    }

    fn written(session: &Session, now: u64) -> Response {
        let mut response = Response::new(Body::empty());
        session.save(&mut response, now).unwrap();
        response
    }

    #[test]
    fn values_round_trip_through_the_cookie() {
        let session = Session::load(&HeaderMap::new(), false, NOW);
        session.insert("user_id", 42_u32).unwrap();
        session.insert("name", "Ada").unwrap();
        let response = written(&session, NOW);
        let cookie = set_cookie(&response).unwrap();
        assert!(cookie.starts_with("cf_session="));
        assert!(cookie.ends_with(&format!(
            "; Path=/; Max-Age={MAX_AGE_SECONDS}; HttpOnly; SameSite=Lax"
        )));
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
        // The value is encrypted, not just encoded.
        assert!(!cookie.contains("Ada"));
        assert!(!cookie.contains("user_id"));

        let again = Session::load(&headers(&pair(&cookie)), false, NOW + 60);
        assert_eq!(again.get::<u32>("user_id"), Some(42));
        assert_eq!(again.get::<String>("name").as_deref(), Some("Ada"));
        assert_eq!(again.get::<u32>("name"), None, "wrong type reads as none");
        assert!(!again.contains("missing"));
        // Read only and fresh: nothing to write back, but the page is private.
        let response = written(&again, NOW + 60);
        assert!(set_cookie(&response).is_none());
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
    }

    #[test]
    fn an_unused_session_leaves_the_response_alone() {
        let session = Session::load(&HeaderMap::new(), false, NOW);
        let response = written(&session, NOW);
        assert!(set_cookie(&response).is_none());
        assert!(response.headers().get(header::CACHE_CONTROL).is_none());
    }

    #[test]
    fn forged_tampered_and_expired_cookies_read_as_empty() {
        let session = Session::load(&HeaderMap::new(), false, NOW);
        session.insert("user_id", 1).unwrap();
        let cookie = pair(&set_cookie(&written(&session, NOW)).unwrap());
        let value = cookie.trim_start_matches("cf_session=");

        let mut tampered = value.to_owned().into_bytes();
        let last = tampered.len() - 2;
        tampered[last] = if tampered[last] == b'A' { b'B' } else { b'A' };
        let tampered = String::from_utf8(tampered).unwrap();
        for bad in [
            format!("cf_session={tampered}"),
            "cf_session=".to_owned(),
            "cf_session=!!!".to_owned(),
            format!("cf_session={}", URL_SAFE_NO_PAD.encode([0_u8; 80])),
            format!("other_name={value}"),
        ] {
            let loaded = Session::load(&headers(&bad), false, NOW);
            assert_eq!(loaded.get::<i32>("user_id"), None, "{bad}");
        }
        let expired = Session::load(&headers(&cookie), false, NOW + MAX_AGE_SECONDS + 1);
        assert_eq!(expired.get::<i32>("user_id"), None);
        // A good cookie next to a bad one still counts.
        let mixed = Session::load(&headers(&format!("cf_session=junk; {cookie}")), false, NOW);
        assert_eq!(mixed.get::<i32>("user_id"), Some(1));
    }

    #[test]
    fn flash_messages_show_once() {
        let session = Session::load(&HeaderMap::new(), true, NOW);
        session.flash("notice", "Saved.");
        let cookie = set_cookie(&written(&session, NOW)).unwrap();
        assert!(cookie.ends_with("; Secure"));

        let next = Session::load(&headers(&pair(&cookie)), true, NOW);
        assert_eq!(next.take_flash("notice").as_deref(), Some("Saved."));
        assert_eq!(next.take_flash("notice"), None);
        // Taking the last message empties the session, so the cookie is deleted.
        let cookie = set_cookie(&written(&next, NOW)).unwrap();
        assert!(cookie.starts_with("__Host-cf_session=; Path=/; Max-Age=0"));
    }

    #[test]
    fn over_https_the_session_cookie_is_prefixed_and_a_plain_one_is_ignored() {
        let session = Session::load(&HeaderMap::new(), true, NOW);
        session.insert("user_id", 7_u32).unwrap();
        let cookie = set_cookie(&written(&session, NOW)).unwrap();
        assert!(cookie.starts_with("__Host-cf_session="), "{cookie}");
        assert!(cookie.contains("; Path=/") && !cookie.contains("Domain"));
        let value = pair(&cookie).replacen("__Host-cf_session=", "", 1);

        let own = Session::load(&headers(&pair(&cookie)), true, NOW);
        assert_eq!(own.get::<u32>("user_id"), Some(7));
        // A valid session planted under the plain name (cookie tossing) is not read over HTTPS.
        let tossed = Session::load(&headers(&format!("cf_session={value}")), true, NOW);
        assert_eq!(tossed.get::<u32>("user_id"), None);
        // And the prefixed name is not read over plain HTTP.
        let plain = Session::load(&headers(&pair(&cookie)), false, NOW);
        assert_eq!(plain.get::<u32>("user_id"), None);
    }

    #[test]
    fn take_all_flash_empties_the_messages_and_keeps_the_data() {
        let session = Session::load(&HeaderMap::new(), false, NOW);
        assert!(session.take_all_flash().is_empty());
        assert!(
            written(&session, NOW)
                .headers()
                .get(header::SET_COOKIE)
                .is_none()
        );

        session.insert("user_id", 7).unwrap();
        session.flash("notice", "Saved.");
        session.flash("alert", "Check your email.");
        let flash = session.take_all_flash();
        assert_eq!(flash.get("notice").map(String::as_str), Some("Saved."));
        assert_eq!(flash.len(), 2);
        assert_eq!(session.take_flash("notice"), None);
        assert_eq!(session.get::<i32>("user_id"), Some(7));
    }

    #[test]
    fn clear_deletes_the_cookie_and_remove_takes_one_value() {
        let session = Session::load(&HeaderMap::new(), false, NOW);
        session.insert("a", 1).unwrap();
        session.insert("b", 2).unwrap();
        let cookie = pair(&set_cookie(&written(&session, NOW)).unwrap());

        let next = Session::load(&headers(&cookie), false, NOW);
        assert_eq!(next.remove::<i32>("a"), Some(1));
        assert_eq!(next.remove::<i32>("a"), None);
        let cookie = pair(&set_cookie(&written(&next, NOW)).unwrap());
        let next = Session::load(&headers(&cookie), false, NOW);
        assert_eq!(next.get::<i32>("b"), Some(2));
        assert!(!next.contains("a"));

        next.clear();
        let cookie = set_cookie(&written(&next, NOW)).unwrap();
        assert!(cookie.starts_with("cf_session=; Path=/; Max-Age=0"));

        // Clearing a session the browser never had sends nothing.
        let fresh = Session::load(&HeaderMap::new(), false, NOW);
        fresh.clear();
        assert!(set_cookie(&written(&fresh, NOW)).is_none());
    }

    #[test]
    fn a_used_session_is_renewed_after_half_its_life() {
        let session = Session::load(&HeaderMap::new(), false, NOW);
        session.insert("user_id", 7).unwrap();
        let cookie = pair(&set_cookie(&written(&session, NOW)).unwrap());

        let early = Session::load(&headers(&cookie), false, NOW + 60);
        assert_eq!(early.get::<i32>("user_id"), Some(7));
        assert!(set_cookie(&written(&early, NOW + 60)).is_none());

        let late = NOW + MAX_AGE_SECONDS / 2 + 60;
        let renewed = Session::load(&headers(&cookie), false, late);
        assert_eq!(renewed.get::<i32>("user_id"), Some(7));
        let cookie = pair(&set_cookie(&written(&renewed, late)).unwrap());
        let later = Session::load(&headers(&cookie), false, NOW + MAX_AGE_SECONDS + 60);
        assert_eq!(later.get::<i32>("user_id"), Some(7));
    }

    #[test]
    fn an_oversized_session_is_an_error_not_a_lost_cookie() {
        let session = Session::load(&HeaderMap::new(), false, NOW);
        session.insert("big", "x".repeat(5000)).unwrap();
        let mut response = Response::new(Body::empty());
        let error = session.save(&mut response, NOW).unwrap_err();
        assert_eq!(error.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert!(set_cookie(&response).is_none());
    }

    #[test]
    fn debug_shows_names_not_values() {
        let session = Session::load(&HeaderMap::new(), false, NOW);
        session.insert("token", "secret-value").unwrap();
        let debug = format!("{session:?}");
        assert!(debug.contains("token"));
        assert!(!debug.contains("secret-value"));
    }

    #[tokio::test]
    async fn the_layer_shares_one_session_across_a_request_and_saves_it() {
        async fn sign_in(session: Session) -> &'static str {
            session.insert("user_id", 5).unwrap();
            session.flash("notice", "Hi");
            "ok"
        }
        async fn whoami(session: Session) -> String {
            let notice = session.take_flash("notice").unwrap_or_default();
            format!("{:?} {notice}", session.get::<i32>("user_id"))
        }
        async fn maybe(session: Option<Session>) -> &'static str {
            if session.is_some() { "some" } else { "none" }
        }
        let app = Router::new()
            .route("/in", get(sign_in))
            .route("/me", get(whoami))
            .route("/maybe", get(maybe))
            .layer(axum::middleware::from_fn(layer));
        let response = app
            .clone()
            .oneshot(axum::http::Request::get("/in").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let cookie = pair(&set_cookie(&response).unwrap());

        let response = app
            .clone()
            .oneshot(
                axum::http::Request::get("/me")
                    .header(header::COOKIE, &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        assert_eq!(body, "Some(5) Hi");

        let response = app
            .oneshot(
                axum::http::Request::get("/maybe")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        assert_eq!(body, "some");
    }

    fn all_set_cookies(response: &Response) -> Vec<String> {
        response
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .map(|value| value.to_str().unwrap().to_owned())
            .collect()
    }

    async fn body(response: Response) -> String {
        let bytes = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[test]
    fn a_kept_post_is_taken_only_by_its_page() {
        let submission = crate::invalid::Submission {
            action: "sign".into(),
            old: vec![("name".into(), "Ada".into())],
            invalid: crate::Invalid::field("name", "Too short"),
        };
        let session = Session::load(&HeaderMap::new(), false, NOW);
        session
            .insert(
                crate::invalid::SUBMISSION_KEY,
                crate::invalid::Flashed::new("/guestbook", &submission),
            )
            .unwrap();
        let cookie = pair(&set_cookie(&written(&session, NOW)).unwrap());

        let other = Session::load(&headers(&cookie), false, NOW);
        assert!(other.take_submission("/elsewhere").is_none());
        assert!(
            !other.was_used(),
            "looking must not make every page private"
        );

        let page = Session::load(&headers(&cookie), false, NOW);
        let taken = page.take_submission("/guestbook").unwrap();
        assert_eq!(taken.old, submission.old);
        assert_eq!(taken.invalid, submission.invalid);
        assert!(page.take_submission("/guestbook").is_none(), "shown once");
    }

    #[test]
    fn renew_sends_a_new_csrf_token_and_forms_use_it() {
        let session = Session::load(&HeaderMap::new(), false, NOW);
        session.insert("user_id", 1).unwrap();
        session.renew();
        let token = session.renewed_csrf().unwrap();
        assert!(csrf::is_signed(&token));

        let mut parts = axum::http::Request::get("/")
            .header(header::COOKIE, "cf_csrf=old")
            .body(())
            .unwrap()
            .into_parts()
            .0;
        parts.extensions.insert(session.clone());
        let form = crate::FormContext::from_parts(&parts);
        assert!(
            form.hidden_fields().contains(&token),
            "forms carry the new token"
        );
        assert!(form.set_cookie().is_none(), "the session sends it, once");

        let cookies = all_set_cookies(&written(&session, NOW));
        let csrf_cookie = cookies
            .iter()
            .find(|cookie| cookie.starts_with("cf_csrf="))
            .expect("no new CSRF cookie");
        assert!(csrf_cookie.contains(&token));
        assert!(
            cookies
                .iter()
                .any(|cookie| cookie.starts_with("cf_session="))
        );
    }

    #[tokio::test]
    async fn a_store_keeps_the_data_and_revoking_signs_out() {
        async fn sign_in(session: Session) -> String {
            session.insert("user_id", 5).unwrap();
            session.insert("big", "x".repeat(8000)).unwrap();
            session.renew();
            session.id().unwrap()
        }
        async fn whoami(session: Session) -> String {
            format!("{:?}", session.get::<i32>("user_id"))
        }
        async fn sign_out(session: Session) -> &'static str {
            session.clear();
            "bye"
        }
        async fn forget(session: Session) -> &'static str {
            session.remove::<i32>("user_id");
            session.remove::<String>("big");
            "forgotten"
        }
        let sessions = Sessions::new(MemoryStore::new());
        let app = Router::new()
            .route("/in", get(sign_in))
            .route("/me", get(whoami))
            .route("/out", get(sign_out))
            .route("/forget", get(forget))
            .layer(axum::middleware::from_fn(layer))
            .layer(axum::Extension(sessions.clone()));
        let get = |path: &str, cookie: Option<&str>| {
            let mut request = axum::http::Request::get(path);
            if let Some(cookie) = cookie {
                request = request.header(header::COOKIE, cookie);
            }
            app.clone().oneshot(request.body(Body::empty()).unwrap())
        };

        let response = get("/in", None).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let cookies = all_set_cookies(&response);
        let session_cookie = cookies
            .iter()
            .find(|cookie| cookie.starts_with("cf_session="))
            .unwrap();
        // 8 KB of data, and the cookie holds only the id.
        assert!(session_cookie.len() < 300, "{session_cookie}");
        let cookie = pair(session_cookie);
        let id = body(response).await;
        assert_eq!(
            body(get("/me", Some(&cookie)).await.unwrap()).await,
            "Some(5)"
        );

        // Signing in again (renew) moves the data to a new id; the old one is gone.
        let response = get("/in", Some(&cookie)).await.unwrap();
        let renewed = pair(
            all_set_cookies(&response)
                .iter()
                .find(|cookie| cookie.starts_with("cf_session="))
                .unwrap(),
        );
        let new_id = body(response).await;
        assert_ne!(new_id, id);
        assert_eq!(body(get("/me", Some(&cookie)).await.unwrap()).await, "None");
        assert_eq!(
            body(get("/me", Some(&renewed)).await.unwrap()).await,
            "Some(5)"
        );

        // Revoked from the server: the cookie still arrives, and is worth nothing.
        sessions.revoke(&new_id).await.unwrap();
        assert_eq!(
            body(get("/me", Some(&renewed)).await.unwrap()).await,
            "None"
        );

        // Signing out deletes the record.
        let response = get("/in", None).await.unwrap();
        let cookie = pair(
            all_set_cookies(&response)
                .iter()
                .find(|cookie| cookie.starts_with("cf_session="))
                .unwrap(),
        );
        let id = body(response).await;
        get("/out", Some(&cookie)).await.unwrap();
        assert!(sessions.0.load(&id).await.unwrap().is_none());

        // Removing the last values deletes the record too: the old cookie brings none back.
        let response = get("/in", None).await.unwrap();
        let cookie = pair(
            all_set_cookies(&response)
                .iter()
                .find(|cookie| cookie.starts_with("cf_session="))
                .unwrap(),
        );
        let id = body(response).await;
        let response = get("/forget", Some(&cookie)).await.unwrap();
        assert!(
            all_set_cookies(&response)
                .iter()
                .any(|cookie| cookie.starts_with("cf_session=;")),
            "the cookie is removed"
        );
        assert!(sessions.0.load(&id).await.unwrap().is_none());
        assert_eq!(body(get("/me", Some(&cookie)).await.unwrap()).await, "None");
    }

    #[tokio::test]
    async fn a_cookie_session_moves_into_a_store_installed_later() {
        let session = Session::load(&HeaderMap::new(), false, NOW);
        session.insert("user_id", 7).unwrap();
        let cookie = pair(&set_cookie(&written(&session, NOW)).unwrap());
        let store = Sessions::new(MemoryStore::new());
        let loaded = Session::load_stored(&headers(&cookie), false, NOW, &store)
            .await
            .unwrap();
        assert_eq!(loaded.get::<i32>("user_id"), Some(7));
        loaded.insert("seen", true).unwrap();
        let mut response = Response::new(Body::empty());
        loaded
            .save_stored(&mut response, NOW, &store)
            .await
            .unwrap();
        let id = loaded.id().unwrap();
        assert!(
            store
                .0
                .load(&id)
                .await
                .unwrap()
                .unwrap()
                .contains("user_id")
        );
    }

    /// The "signed-in user" extractor from the docs compiles and redirects strangers.
    #[tokio::test]
    async fn a_user_extractor_built_on_the_session_redirects_strangers() {
        use axum::RequestPartsExt;

        #[derive(Clone)]
        struct AppState;

        struct User {
            id: u32,
        }

        impl FromRequestParts<AppState> for User {
            type Rejection = crate::Redirect;

            async fn from_request_parts(
                parts: &mut Parts,
                state: &AppState,
            ) -> Result<Self, crate::Redirect> {
                let to_sign_in = || crate::Redirect::to_url("/sign-in");
                let session: Session = parts
                    .extract_with_state(state)
                    .await
                    .map_err(|_| to_sign_in())?;
                let id = session.get("user_id").ok_or_else(to_sign_in)?;
                Ok(User { id })
            }
        }

        async fn account(user: User) -> String {
            format!("user {}", user.id)
        }
        let app = Router::new()
            .route("/account", get(account))
            .layer(axum::middleware::from_fn(layer))
            .with_state(AppState);

        let stranger = app
            .clone()
            .oneshot(
                axum::http::Request::get("/account")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(stranger.status(), StatusCode::SEE_OTHER);
        assert_eq!(stranger.headers()[header::LOCATION], "/sign-in");

        let session = Session::load(&HeaderMap::new(), false, now());
        session.insert("user_id", 9).unwrap();
        let cookie = pair(&set_cookie(&written(&session, now())).unwrap());
        let member = app
            .oneshot(
                axum::http::Request::get("/account")
                    .header(header::COOKIE, cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body = axum::body::to_bytes(member.into_body(), 1024)
            .await
            .unwrap();
        assert_eq!(body, "user 9");
    }

    #[tokio::test]
    async fn without_the_layer_the_extractor_fails_loudly() {
        async fn page(_: Session) -> &'static str {
            "unreachable"
        }
        let app = Router::new().route("/", get(page));
        let response = app
            .oneshot(axum::http::Request::get("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }
}
