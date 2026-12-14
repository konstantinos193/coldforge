use coldforge::prelude::*;

fn not_a_future() -> View {
    view! { <Await future={5}><p>"Loading"</p></Await> }
}

fn missing_future() -> View {
    view! { <Await><p>"Loading"</p></Await> }
}

fn borrows(name: &str) -> View {
    view! { <Await future={async { view! { <p>{name}</p> } }}>"..."</Await> }
}

fn main() {}
