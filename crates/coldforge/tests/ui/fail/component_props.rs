use coldforge::prelude::*;

#[component]
fn Card(title: String) -> View {
    view! { <h2>{title}</h2> }
}

fn main() {
    let _ = view! { <Card /> };
    let _ = view! { <Card title="Hello" typo={true} /> };
    let _ = view! { <Card title={42} /> };
}
