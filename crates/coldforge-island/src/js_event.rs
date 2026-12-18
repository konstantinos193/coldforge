//! Typed events from npm components (`<JsIsland>`) to Rust islands.
//!
//! A component's `emit(name, detail)` dispatches a bubbling DOM event from its
//! `<cf-js-island>`. [`on_js_event`] listens for it on the document and reads `detail` into a
//! Rust type, so an island reacts to a chart click without touching the DOM by hand.

use serde::de::DeserializeOwned;

/// Run `handler` with the `detail` of every `name` event an npm component emits, read as `T`.
///
/// ```ignore
/// #[derive(serde::Deserialize)]
/// struct Week { week: u32, percent: u32 }
///
/// #[island]
/// pub fn WeekPicked() -> View {
///     let picked = signal(None::<Week>);
///     on_js_event("occupancy-week", move |week: Week| picked.set(Some(week)));
///     view! { <p>{move || picked.with(|w| w.as_ref().map(|w| format!("Week {}", w.week)))}</p> }
/// }
/// ```
///
/// The listener goes when the island (or the part of it that added it) does. A `detail` that
/// does not read as `T` is reported in the console and skipped. On the server, where the island
/// only renders, it does nothing.
pub fn on_js_event<T: DeserializeOwned + 'static>(name: &str, handler: impl FnMut(T) + 'static) {
    #[cfg(target_arch = "wasm32")]
    browser::listen(name, handler);
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (name, handler);
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use serde::de::DeserializeOwned;
    use wasm_bindgen::JsCast;
    use wasm_bindgen::closure::Closure;
    use web_sys::{CustomEvent, Event};

    pub(super) fn listen<T: DeserializeOwned + 'static>(
        name: &str,
        mut handler: impl FnMut(T) + 'static,
    ) {
        let Some(document) = web_sys::window().and_then(|window| window.document()) else {
            return;
        };
        let event_name = name.to_owned();
        let closure = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            let Some(event) = event.dyn_ref::<CustomEvent>() else {
                return;
            };
            let json = js_sys::JSON::stringify(&event.detail())
                .ok()
                .and_then(|text| text.as_string())
                .unwrap_or_else(|| "null".to_owned());
            match crate::json::from_str::<T>(&json) {
                Ok(detail) => handler(detail),
                Err(error) => web_sys::console::warn_1(
                    &format!("coldforge: the `{event_name}` event's detail: {error}").into(),
                ),
            }
        });
        let _ = document.add_event_listener_with_callback(name, closure.as_ref().unchecked_ref());
        if crate::reactive::has_owner() {
            let name = name.to_owned();
            crate::on_cleanup(move || {
                let _ = document
                    .remove_event_listener_with_callback(&name, closure.as_ref().unchecked_ref());
            });
        } else {
            closure.forget();
        }
    }
}
