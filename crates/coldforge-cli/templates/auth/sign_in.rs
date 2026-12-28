use coldforge::prelude::*;

use crate::{AppState, Route, accounts};

pub fn metadata() -> Metadata {
    Metadata::new().title("Sign in")
}

#[page]
async fn page(form: FormState<sign_in>) -> View {
    view! {
        <h1>"Sign in"</h1>
        <ActionForm action={sign_in}>
            {form.message().map(|message| view! { <p role="alert">{message}</p> })}
            <label>"Email" <input autocomplete="username" {..form.input("email")} /></label>
            {form.error("email").map(|error| view! { <p role="alert">{error}</p> })}
            <label>"Password" <input type="password" autocomplete="current-password" {..form.input("password")} /></label>
            {form.error("password").map(|error| view! { <p role="alert">{error}</p> })}
            <button>"Sign in"</button>
        </ActionForm>
        <p><a href={Route::ForgotPassword}>"Forgot your password?"</a></p>
        <p>"New here? " <a href={Route::SignUp}>"Sign up"</a></p>
    }
}

#[derive(serde::Deserialize, Validate)]
struct SignIn {
    #[validate(required, email, length(max = 254))]
    email: String,
    #[validate(required, length(max = 200))]
    password: String,
}

#[action]
async fn sign_in(
    State(state): State<AppState>,
    session: Session,
    client: ClientIp,
    Form(form): Form<SignIn>,
) -> Result<Redirect> {
    accounts::sign_in(&state, &session, client, &form.email, form.password).await?;
    Ok(Redirect::to(Route::Account))
}
