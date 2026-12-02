use coldforge::prelude::*;

#[doc = "A nested component discovered without a mod declaration."]
#[component]
pub fn Card(#[prop(default = String::from("Nested"))] title: String) -> View {
    view! { <h2>{title}</h2> }
}
