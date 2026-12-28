//! Where the emailed links lead. Opening the page changes nothing: saving the password does.

use coldforge::prelude::*;

use crate::{AppState, Route, accounts};

pub fn metadata() -> Metadata {
    Metadata::new().title("Choose a password")
}

#[page]
async fn page(
    State(state): State<AppState>,
    Path(token): Path<String>,
    form: FormState<choose_password>,
) -> Result<View> {
    let Some(email) = accounts::link_email(&state, &token).await? else {
        return Ok(view! {
            <h1>"This link no longer works"</h1>
            <p>"It was used or is too old. " <a href={Route::ForgotPassword}>"Ask for a new one"</a> ", or " <a href={Route::SignUp}>"sign up"</a> "."</p>
        });
    };
    Ok(view! {
        <h1>"Choose a password"</h1>
        <p>"For " <strong>{email.clone()}</strong></p>
        <ActionForm action={choose_password}>
            {form.message().map(|message| view! { <p role="alert">{message}</p> })}
            // Named a secret, so a form sent back with an error does not keep it in the session.
            <input type="hidden" name="link_secret" value={token} />
            // For password managers, which save the two together.
            <input type="hidden" name="email" autocomplete="username" value={email} />
            <label>"Password" <input type="password" autocomplete="new-password" {..form.input("password")} /></label>
            {form.error("password").map(|error| view! { <p role="alert">{error}</p> })}
            <button>"Save password"</button>
        </ActionForm>
    })
}

#[derive(serde::Deserialize, Validate)]
struct ChoosePassword {
    link_secret: String,
    #[validate(required, length(min = 10, max = 200))]
    password: String,
}

#[action]
async fn choose_password(
    State(state): State<AppState>,
    session: Session,
    Form(form): Form<ChoosePassword>,
) -> Result<Redirect> {
    accounts::choose_password(&state, &session, &form.link_secret, form.password).await?;
    Ok(Redirect::to(Route::Account))
}
