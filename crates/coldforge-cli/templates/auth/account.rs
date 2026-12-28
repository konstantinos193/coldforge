use coldforge::prelude::*;

use crate::accounts::{self, User};
use crate::{AppState, Route};

pub fn metadata() -> Metadata {
    Metadata::new().title("Your account")
}

#[page]
async fn page(user: User) -> View {
    view! {
        <h1>"Your account"</h1>
        <p>"Signed in as " <strong>{user.email}</strong></p>
        <ActionForm action={sign_out}><button>"Sign out"</button></ActionForm>
        <ActionForm action={sign_out_everywhere}><button>"Sign out everywhere"</button></ActionForm>
    }
}

#[action]
async fn sign_out(session: Session) -> Redirect {
    session.clear();
    Redirect::to(Route::SignIn)
}

/// For a lost phone, or a session someone copied.
#[action]
async fn sign_out_everywhere(
    State(state): State<AppState>,
    session: Session,
    user: User,
) -> Result<Redirect> {
    accounts::sign_out_everywhere(&state, &user).await?;
    session.clear();
    Ok(Redirect::to(Route::SignIn))
}
