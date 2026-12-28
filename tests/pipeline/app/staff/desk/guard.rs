use coldforge::axum::http::HeaderMap;
use coldforge::axum::response::{IntoResponse, Response};
use coldforge::prelude::*;

use crate::{AppState, Member, Route};

/// Lets in who names themself in `x-member`: tests of the pipeline need no sign-in.
#[guard]
async fn guard(
    State(state): State<AppState>,
    headers: HeaderMap,
    member: Option<Member>,
) -> Result<(), Response> {
    state.guarded();
    if member.is_some() {
        Ok(())
    } else if headers.contains_key("x-lost") {
        Err(Redirect::to(Route::Signin).into_response())
    } else {
        Err(Error::new(StatusCode::FORBIDDEN, "Members only").into_response())
    }
}
