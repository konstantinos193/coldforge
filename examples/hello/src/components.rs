//! Components shared by pages.

use coldforge::prelude::*;

/// A titled box around some content.
#[component]
pub fn Card(title: String, children: View) -> View {
    view! {
        <article class="card">
            <h3>{title}</h3>
            {children}
        </article>
    }
}
