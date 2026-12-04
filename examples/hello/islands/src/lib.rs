//! The hello example's islands: components that run in the browser too.
//!
//! The server renders them into pages like any component. `coldforge::build()` in the app's
//! `build.rs` also compiles this crate to WebAssembly, and the page hydrates each island from
//! the HTML the server sent.

use coldforge::prelude::*;

/// A counter: the server renders the starting value, the browser makes the buttons work.
#[island]
pub fn Counter(start: i32, #[prop(default = 1)] step: i32) -> View {
    let count = signal(start);
    let doubled = memo(move || count.get() * 2);
    view! {
        <div class="counter">
            <button type="button" on:click={move |_| count.update(|n| *n -= step)}>"−"</button>
            <output>{count}</output>
            <button type="button" on:click={move |_| count.update(|n| *n += step)}>"+"</button>
            <p>"Doubled: " {doubled} ". " {move || if count.get() < 0 { "Below zero." } else { "" }}</p>
            <button type="button" disabled={move || count.get() == start} on:click={move |_| count.set(start)}>
                "Reset"
            </button>
        </div>
    }
}
