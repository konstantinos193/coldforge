use coldforge::prelude::*;

pub fn metadata() -> Metadata {
    Metadata::new().title("Layout").description("Inherited description").open_graph("type", "website")
}

#[layout]
fn layout(children: Children) -> View {
    view! { <html><head><Head /></head><main>{children}</main></html> }
}
