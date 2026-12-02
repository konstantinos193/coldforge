use coldforge::prelude::*;

#[doc = "A shared badge discovered without a mod declaration."]
#[component]
pub fn Badge(label: String, #[prop(default = 1)] count: u32) -> View {
    view! { <span>{label} ": " {count}</span> }
}
