use coldforge::prelude::*;

// Only `app/` is scanned for actions, so nothing mounts this one.
#[action]
async fn sign() -> &'static str {
    "signed"
}

mod elsewhere {
    use coldforge::prelude::*;

    #[action]
    pub fn cancel() {}
}

fn main() {
    let _ = view! { <ActionForm action={sign}>"Sign"</ActionForm> };
}
