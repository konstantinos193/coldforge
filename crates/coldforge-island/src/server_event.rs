//! Typed events from the server to islands: the browser's end of `coldforge::live::Topic`.

use serde::de::DeserializeOwned;

/// Run `handler` with every event the server sends on `url`, a `route.rs` handler that answers
/// with a `Topic`'s events, read as `T`.
///
/// ```ignore
/// #[derive(serde::Deserialize)]
/// struct Booked { room: i64, guest: String }
///
/// #[island]
/// pub fn Arrivals() -> View {
///     let latest = signal(None::<Booked>);
///     on_server_event("/api/booked", move |booked: Booked| latest.set(Some(booked)));
///     view! { <p>{move || latest.with(|b| b.as_ref().map(|b| b.guest.clone()))}</p> }
/// }
/// ```
///
/// The browser connects again by itself when the connection drops, and events sent meanwhile are
/// not repeated. The connection closes when the island (or the part of it that opened it) goes.
/// An event that does not read as `T` is reported in the console and skipped. On the server,
/// where the island only renders, it does nothing.
pub fn on_server_event<T: DeserializeOwned + 'static>(url: &str, handler: impl FnMut(T) + 'static) {
    #[cfg(target_arch = "wasm32")]
    browser::listen(url, handler);
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (url, handler);
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use serde::de::DeserializeOwned;
    use wasm_bindgen::JsCast;
    use wasm_bindgen::closure::Closure;
    use web_sys::{EventSource, MessageEvent};

    pub(super) fn listen<T: DeserializeOwned + 'static>(
        url: &str,
        mut handler: impl FnMut(T) + 'static,
    ) {
        let Ok(source) = EventSource::new(url) else {
            web_sys::console::warn_1(&format!("coldforge: cannot listen to {url}").into());
            return;
        };
        let from = url.to_owned();
        let closure = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
            let json = event.data().as_string().unwrap_or_default();
            match crate::json::from_str::<T>(&json) {
                Ok(event) => handler(event),
                Err(error) => web_sys::console::warn_1(
                    &format!("coldforge: an event from {from}: {error}").into(),
                ),
            }
        });
        source.set_onmessage(Some(closure.as_ref().unchecked_ref()));
        if crate::reactive::has_owner() {
            crate::on_cleanup(move || {
                source.close();
                drop(closure);
            });
        } else {
            closure.forget();
        }
    }
}
