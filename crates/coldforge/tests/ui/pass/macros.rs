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

mod streamed {
    use super::*;

    async fn slow(name: String) -> View {
        view! { <p>{name}</p> }
    }

    #[page(cache(revalidate = "5m", tags = ["rooms", "home"]))]
    pub async fn index() -> View {
        let name = String::from("Loft");
        view! {
            <Await future={slow(name)}><p>"Loading"</p></Await>
            <Await future={async move { 42 }} />
        }
    }
}

mod kept {
    use super::*;

    #[page(static(tags = ["docs"]))]
    pub fn about() -> View {
        view! { <p>"About"</p> }
    }
}

mod terms {
    use super::*;

    #[page(static)]
    pub fn terms() -> View {
        view! { <p>"Terms"</p> }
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
    let _ = view! { <ActionForm action={save} enhance={false}><button>"Save"</button></ActionForm> };
    let _ = view! { <ActionForm action={save}>"Submit"</ActionForm> };
    assert_eq!(save::call(), "Saved");
}
