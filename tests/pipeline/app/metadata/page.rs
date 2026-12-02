use coldforge::prelude::*;
use crate::_components::badge::{Badge, BadgeProps};
use crate::_components::metadata::card::{Card, CardProps};

pub async fn metadata(uri: coldforge::axum::http::Uri) -> Result<Metadata> {
    if uri.query() == Some("fail") { return Err(Error::not_found()); }
    Ok(Metadata::new().title("Page <&>").canonical("/metadata").open_graph("title", "Page"))
}

#[page]
fn page() -> View {
    view! { <p>"Metadata page"</p><Badge label="Shared" /><Card /> }
}
