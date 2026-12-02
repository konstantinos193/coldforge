use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use coldforge_view::Metadata;

#[doc = "The result of a metadata function: Metadata or a fallible Metadata result."]
pub trait IntoMetadata {
    #[doc = "Return metadata or an early error response."]
    fn into_metadata(self) -> Result<Metadata, Response>;
}

impl IntoMetadata for Metadata {
    fn into_metadata(self) -> Result<Metadata, Response> {
        Ok(self)
    }
}

impl<E: IntoResponse> IntoMetadata for Result<Metadata, E> {
    fn into_metadata(self) -> Result<Metadata, Response> {
        self.map_err(IntoResponse::into_response)
    }
}

#[doc(hidden)]
pub async fn extract_metadata<T: FromRequestParts<S>, S: Send + Sync>(
    parts: &mut Parts,
    state: &S,
) -> Result<T, Response> {
    T::from_request_parts(parts, state)
        .await
        .map_err(IntoResponse::into_response)
}
