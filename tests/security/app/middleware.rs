use coldforge::axum::extract::Request;
use coldforge::axum::http::{StatusCode, header};
use coldforge::axum::middleware::Next;
use coldforge::axum::response::{IntoResponse, Response};

/// Guards `/admin`: the only auth check the app has, as in an app that trusts its middleware.
pub async fn middleware(
    coldforge::axum::extract::State(_state): coldforge::axum::extract::State<crate::AppState>,
    request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path();
    let admin = path == "/admin" || path.starts_with("/admin/");
    let allowed = request
        .headers()
        .get(header::AUTHORIZATION)
        .is_some_and(|value| value == crate::ADMIN_KEY);
    if admin && !allowed {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    next.run(request).await
}
