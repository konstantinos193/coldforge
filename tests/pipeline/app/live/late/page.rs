use coldforge::prelude::*;

/// The block arrives after the page, in a part that is waited for.
#[page]
fn page() -> View {
    view! {
        <Await future={late()}>
            <p>"Wait"</p>
        </Await>
    }
}

async fn late() -> View {
    tokio::task::yield_now().await;
    view! { <Live tags=["live-late"]><p>"late"</p></Live> }
}
