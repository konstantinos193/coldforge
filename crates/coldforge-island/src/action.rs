//! Calling server actions from islands.
//!
//! An island cannot name a server `#[action]` (the islands crate never sees the server's code), so
//! it declares a stub with the action's name and the type of its form:
//!
//! ```ignore
//! pub const REQUEST_BOOKING: ServerAction<BookingForm> = ServerAction::new("request_booking");
//! ```
//!
//! and the server's action points back at it with `#[action(client = REQUEST_BOOKING)]`, which
//! fails to compile if the name or the form type differ.
//!
//! [`ServerAction::call`] posts the form to the action's usual URL, exactly as `<ActionForm>`
//! would, with the CSRF token in a header (fetched once from `/_cf/csrf`). The action runs the
//! same way; only the answer changes: [`Done`] where a form would have been redirected, and
//! [`CallError::Invalid`] with the [`FieldErrors`] where the page would have been shown again.

use std::fmt;
use std::future::Future;
use std::marker::PhantomData;

use serde::{Deserialize, Serialize};

/// The URL prefix every action is mounted under, as in `#[action]`.
const PREFIX: &str = "/_cf/action/";

/// A server action, as an island calls it: its name, and `I`, the form it reads.
///
/// Declare one per action in the islands crate, and name it on the server with
/// `#[action(client = ...)]` so the compiler checks both sides agree.
pub struct ServerAction<I> {
    name: &'static str,
    input: PhantomData<fn(I)>,
}

impl<I> ServerAction<I> {
    /// The action called `name` on the server (the function's name).
    #[must_use]
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            input: PhantomData,
        }
    }

    /// The action's name.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// `I`, for `#[action(client = ...)]` to check against the action's `Form<I>`.
    #[doc(hidden)]
    #[must_use]
    pub const fn __cf_input(&self) -> PhantomData<I> {
        PhantomData
    }

    /// Where the action is mounted: `/_cf/action/` and a hash of its name.
    #[must_use]
    pub fn path(&self) -> String {
        format!("{PREFIX}{:016x}", hash(self.name))
    }
}

impl<I: Serialize> ServerAction<I> {
    /// Post `input` to the action, as its form would, and wait for the answer.
    ///
    /// Run it from an event handler with [`spawn`]. On the server, where islands only render,
    /// it answers [`CallError::Unavailable`].
    ///
    /// # Errors
    ///
    /// [`CallError::Invalid`] when the action rejected the input, and the other variants when the
    /// call could not be made or the server refused it.
    pub async fn call(&self, input: &I) -> Result<Done, CallError> {
        let fields = fields(input)?;
        #[cfg(target_arch = "wasm32")]
        {
            browser::call(&self.path(), &fields).await
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = fields;
            Err(CallError::Unavailable)
        }
    }
}

impl<I> Clone for ServerAction<I> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<I> Copy for ServerAction<I> {}

impl<I> fmt::Debug for ServerAction<I> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ServerAction").field(&self.name).finish()
    }
}

/// FNV-1a, 64 bits, as `#[action]` hashes names into URLs. Both are pinned by tests.
fn hash(name: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in b"coldforge-action:".iter().chain(name.as_bytes()) {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// The action succeeded: where a form would have gone next, and the flash messages it left.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Done {
    #[serde(default)]
    location: Option<String>,
    #[serde(default)]
    flash: Pairs,
}

impl Done {
    /// Where the action sent a form that was posted the usual way, if it redirected.
    #[must_use]
    pub fn location(&self) -> Option<&str> {
        self.location.as_deref()
    }

    /// The flash message the action left under `key` (`session.flash(key, ...)`). The island
    /// shows it, so the next page does not.
    #[must_use]
    pub fn flash(&self, key: &str) -> Option<&str> {
        self.flash.get(key)
    }
}

/// A JSON object of strings, as a list: replies hold a few entries, and a `BTreeMap` would
/// bring its code into the wasm.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Pairs(Vec<(String, String)>);

impl Pairs {
    fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    }
}

impl<'de> Deserialize<'de> for Pairs {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Entries;

        impl<'de> serde::de::Visitor<'de> for Entries {
            type Value = Pairs;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object of strings")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Pairs, A::Error> {
                let mut pairs = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    pairs.push(entry);
                }
                Ok(Pairs(pairs))
            }
        }

        deserializer.deserialize_map(Entries)
    }
}

/// What was wrong with the input: the action's `Invalid`, as the island receives it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct FieldErrors {
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    fields: Pairs,
}

impl FieldErrors {
    /// The first error on the field `name`.
    #[must_use]
    pub fn error(&self, name: &str) -> Option<&str> {
        self.fields.get(name)
    }

    /// The first error about the form as a whole.
    #[must_use]
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }
}

/// Why a [`ServerAction::call`] did not succeed.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CallError {
    /// The action rejected the input: show the errors next to the fields.
    Invalid(FieldErrors),
    /// The server refused the call (`403`): the CSRF token did not check out, even fresh.
    Refused,
    /// The server answered with another error status, like `413` for a form that is too large,
    /// `429` when rate limited, or `500`.
    Status(u16),
    /// No answer: the browser is offline, or the request failed.
    Network,
    /// The input is not a flat set of fields a form can carry.
    Encode(String),
    /// Called outside a browser, where islands only render.
    Unavailable,
}

impl CallError {
    /// The field errors, when the action rejected the input.
    #[must_use]
    pub fn field_errors(&self) -> Option<&FieldErrors> {
        match self {
            Self::Invalid(errors) => Some(errors),
            _ => None,
        }
    }
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(errors) => match errors.message() {
                Some(message) => f.write_str(message),
                None => f.write_str("Check the fields marked and send it again."),
            },
            Self::Refused => f.write_str("This form has expired. Reload the page and try again."),
            Self::Status(429) => f.write_str("Too many requests. Wait a moment and try again."),
            Self::Status(status) => write!(f, "The server could not do that (error {status})."),
            Self::Network => f.write_str("Could not reach the server. Check your connection."),
            Self::Encode(problem) => write!(f, "Could not send the form: {problem}"),
            Self::Unavailable => f.write_str("Actions are called from the browser."),
        }
    }
}

impl std::error::Error for CallError {}

/// `input` as form fields, the way `serde_urlencoded` on the server reads them back: a struct
/// of text, numbers and booleans. `None` leaves the field out.
fn fields<I: Serialize>(input: &I) -> Result<Vec<(String, String)>, CallError> {
    crate::form::fields(input).map_err(|error| CallError::Encode(error.0))
}

/// Run `future` in the browser, like an action call started from an event handler:
///
/// ```ignore
/// on:click={move |event: Event| {
///     event.prevent_default();
///     spawn(async move { /* BOOK.call(&form).await ... */ });
/// }}
/// ```
///
/// On the server, where handlers never run, it drops the future.
pub fn spawn(future: impl Future<Output = ()> + 'static) {
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_futures::spawn_local(future);
    #[cfg(not(target_arch = "wasm32"))]
    drop(future);
}

/// The value of the field `name` in the form `event` happened in, as the browser holds it now:
/// what the visitor typed, even before the island started. `None` outside a form, for a field
/// the form does not have, and on the server.
#[must_use]
pub fn form_value(event: &crate::Event, name: &str) -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    {
        browser::form_value(event, name)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (event, name);
        None
    }
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use std::cell::RefCell;

    use js_sys::Reflect;
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::JsFuture;
    use web_sys::{Element, Headers, RequestInit, Response, UrlSearchParams};

    use super::{CallError, Done, FieldErrors};

    /// Where islands get the CSRF token, as the server mounts it.
    const TOKEN_URL: &str = "/_cf/csrf";

    thread_local! {
        /// The token, once fetched. It lasts as long as the cookie, so one fetch per page.
        static TOKEN: RefCell<Option<String>> = const { RefCell::new(None) };
    }

    pub(super) async fn call(path: &str, fields: &[(String, String)]) -> Result<Done, CallError> {
        // A token can go stale (the cookie was cleared, or the server's key changed): on `403`
        // fetch a fresh one and try once more.
        let mut response = post(path, fields, &token().await?).await?;
        if response.status() == 403 {
            TOKEN.with(|token| token.borrow_mut().take());
            response = post(path, fields, &token().await?).await?;
        }
        let status = response.status();
        let body = text(&response).await?;
        match status {
            200..=299 => Ok(crate::json::from_str(&body).unwrap_or_default()),
            422 => Err(crate::json::from_str::<FieldErrors>(&body)
                .map_or(CallError::Status(422), CallError::Invalid)),
            403 => Err(CallError::Refused),
            status => Err(CallError::Status(status)),
        }
    }

    async fn token() -> Result<String, CallError> {
        if let Some(token) = TOKEN.with(|token| token.borrow().clone()) {
            return Ok(token);
        }
        let init = RequestInit::new();
        init.set_method("GET");
        let response = fetch(TOKEN_URL, &init).await?;
        if !response.ok() {
            return Err(CallError::Refused);
        }
        let token = text(&response).await?;
        TOKEN.with(|cell| *cell.borrow_mut() = Some(token.clone()));
        Ok(token)
    }

    async fn post(
        path: &str,
        fields: &[(String, String)],
        token: &str,
    ) -> Result<Response, CallError> {
        let form = UrlSearchParams::new().map_err(|_| CallError::Network)?;
        for (name, value) in fields {
            form.append(name, value);
        }
        // So `Redirect::back()` knows where the island is.
        if let Some(location) = web_sys::window().map(|window| window.location()) {
            let page =
                location.pathname().unwrap_or_default() + &location.search().unwrap_or_default();
            form.append("_cf_page", &page);
        }
        let headers = Headers::new().map_err(|_| CallError::Network)?;
        for (name, value) in [
            ("content-type", "application/x-www-form-urlencoded"),
            ("x-cf-csrf", token),
            ("x-cf-call", "1"),
        ] {
            headers.set(name, value).map_err(|_| CallError::Network)?;
        }
        let init = RequestInit::new();
        init.set_method("POST");
        init.set_headers(&headers);
        init.set_body(&JsValue::from(form.to_string()));
        fetch(path, &init).await
    }

    async fn fetch(url: &str, init: &RequestInit) -> Result<Response, CallError> {
        let window = web_sys::window().ok_or(CallError::Network)?;
        JsFuture::from(window.fetch_with_str_and_init(url, init))
            .await
            .ok()
            .and_then(|response| response.dyn_into::<Response>().ok())
            .ok_or(CallError::Network)
    }

    async fn text(response: &Response) -> Result<String, CallError> {
        let promise = response.text().map_err(|_| CallError::Network)?;
        JsFuture::from(promise)
            .await
            .ok()
            .and_then(|text| text.as_string())
            .ok_or(CallError::Network)
    }

    pub(super) fn form_value(event: &crate::Event, name: &str) -> Option<String> {
        let target = event.target()?;
        // A form control knows its form (even one tied to it with `form="..."`); anything else
        // looks for the form around it.
        let form = Reflect::get(&target, &JsValue::from_str("form"))
            .ok()
            .filter(|form| form.is_object())
            .or_else(|| {
                let element = target.dyn_into::<Element>().ok()?;
                element.closest("form").ok().flatten().map(JsValue::from)
            })?;
        let elements = Reflect::get(&form, &JsValue::from_str("elements")).ok()?;
        let field = Reflect::get(&elements, &JsValue::from_str(name))
            .ok()
            .filter(|field| field.is_object())?;
        Reflect::get(&field, &JsValue::from_str("value"))
            .ok()?
            .as_string()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests: panics are failures.

    use super::*;

    #[derive(Serialize)]
    struct Booking {
        room: u32,
        name: String,
        nights: String,
        late: bool,
        note: Option<String>,
    }

    #[test]
    fn the_path_matches_the_action_macro() {
        // `coldforge-macros` pins the same value for "sign": both must move together, or islands
        // call URLs no action is mounted at.
        assert_eq!(hash("sign"), 0xd925_16ef_6ff9_2286);
        let sign = ServerAction::<()>::new("sign");
        assert_eq!(sign.path(), "/_cf/action/d92516ef6ff92286");
        assert_eq!(sign.name(), "sign");
    }

    #[test]
    fn input_becomes_flat_form_fields() {
        let booking = Booking {
            room: 2,
            name: "Ada & <co>".into(),
            nights: "3".into(),
            late: true,
            note: None,
        };
        let mut sent = fields(&booking).unwrap();
        sent.sort();
        let expected: Vec<(String, String)> = [
            ("late", "true"),
            ("name", "Ada & <co>"),
            ("nights", "3"),
            ("room", "2"),
        ]
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .to_vec();
        assert_eq!(sent, expected);
    }

    #[test]
    fn nested_or_unnamed_input_is_refused() {
        #[derive(Serialize)]
        struct Nested {
            dates: Vec<u32>,
        }
        assert!(matches!(
            fields(&Nested { dates: vec![1] }),
            Err(CallError::Encode(problem)) if problem.contains("`dates`")
        ));
        assert!(matches!(fields(&3), Err(CallError::Encode(_))));
    }

    #[test]
    fn replies_read_what_the_server_sends() {
        let done: Done =
            crate::json::from_str(r#"{"location":"/rooms/1","flash":{"notice":"Thanks"}}"#)
                .unwrap();
        assert_eq!(done.location(), Some("/rooms/1"));
        assert_eq!(done.flash("notice"), Some("Thanks"));
        assert_eq!(done.flash("alert"), None);

        let errors: FieldErrors =
            crate::json::from_str(r#"{"message":null,"fields":{"name":"Tell us your name"}}"#)
                .unwrap();
        assert_eq!(errors.error("name"), Some("Tell us your name"));
        assert_eq!(errors.message(), None);
        let error = CallError::Invalid(errors.clone());
        assert_eq!(error.field_errors(), Some(&errors));
        assert_eq!(CallError::Refused.field_errors(), None);
    }

    #[test]
    fn calls_on_the_server_are_unavailable() {
        let booking = Booking {
            room: 1,
            name: String::new(),
            nights: String::new(),
            late: false,
            note: None,
        };
        let book = ServerAction::<Booking>::new("book");
        let call = book.call(&booking);
        let waker = std::task::Waker::noop();
        let mut context = std::task::Context::from_waker(waker);
        let mut call = std::pin::pin!(call);
        assert_eq!(
            call.as_mut().poll(&mut context),
            std::task::Poll::Ready(Err(CallError::Unavailable))
        );
    }
}
