use coldforge::axum::extract::Request;
use coldforge::axum::http::{HeaderValue, StatusCode, Uri};
use coldforge::axum::middleware::Next;
use coldforge::axum::response::{IntoResponse, Response};

pub async fn middleware(coldforge::axum::extract::State(_state): coldforge::axum::extract::State<crate::AppState>, mut request: Request, next: Next) -> Response {
    if request.uri().path() == "/blocked" {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if request.uri().path() == "/rewrite" {
        *request.uri_mut() = Uri::from_static("/metadata");
    }
    if request.headers().contains_key("x-greek") {
        request.extensions_mut().insert(coldforge::FormMessages::new(|field, problem| {
            matches!(problem, coldforge::Problem::Required).then(|| format!("Συμπληρώστε: {field}"))
        }));
    }
    request.headers_mut().insert("x-middleware", HeaderValue::from_static("ran"));
    let mut response = next.run(request).await;
    response.headers_mut().insert("x-middleware", HeaderValue::from_static("ran"));
    response
}
