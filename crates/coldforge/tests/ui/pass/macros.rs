use coldforge::prelude::*;

#[component]
fn Card(title: String, children: View) -> View {
    view! { <section><h2>{title}</h2>{children}</section> }
}

mod index {
    use super::*;

    #[page]
    pub async fn index() -> View {
        view! { <Card title="Hello"><p>"Content"</p></Card> }
    }
}

mod shell {
    use super::*;

    #[layout]
    pub fn shell(children: Children) -> View {
        view! { <main>{children}</main> }
    }
}

#[action]
fn save() -> &'static str {
    "Saved"
}

// Not an app: pretend the router mounted it.
impl coldforge::__private::Mounted for save {}

fn main() {
    let _ = view! { <Card title="Hello">"Content"</Card> };
    let _ = view! { <ActionForm action={save}>"Submit"</ActionForm> };
    assert_eq!(save::call(), "Saved");
}
