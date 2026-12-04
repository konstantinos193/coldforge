use coldforge::prelude::*;

/// An inline script allowed by the default policy through the response's nonce.
#[page]
fn page(nonce: CspNonce) -> View {
    view! { <script nonce={nonce.as_str().to_owned()}>"window.allowed = true"</script> }
}
