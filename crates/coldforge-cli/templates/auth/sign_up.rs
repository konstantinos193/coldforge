use coldforge::prelude::*;

use crate::accounts::{self, Reason};
use crate::{AppState, Route};

pub fn metadata() -> Metadata {
    Metadata::new().title("Sign up")
}

#[page]
async fn page(session: Session, form: FormState<sign_up>) -> View {
    let notice = session.take_flash("sign-up");
    view! {
        <h1>"Sign up"</h1>
        {notice.map(|notice| view! { <p role="status">{notice}</p> })}
        <ActionForm action={sign_up}>
            {form.message().map(|message| view! { <p role="alert">{message}</p> })}
            <label>"Email" <input autocomplete="email" {..form.input("email")} /></label>
            {form.error("email").map(|error| view! { <p role="alert">{error}</p> })}
            <button>"Sign up"</button>
        </ActionForm>
        <p>"Have an account? " <a href={Route::SignIn}>"Sign in"</a></p>
    }
}

#[derive(serde::Deserialize, Validate)]
struct SignUp {
    #[validate(required, email, length(max = 254))]
    email: String,
}

/// Answers the same whether or not the address has an account: the email says which.
#[action]
async fn sign_up(
    State(state): State<AppState>,
    session: Session,
    client: ClientIp,
    Form(form): Form<SignUp>,
) -> Result<Redirect> {
    accounts::ask_for_link(&state, client, &form.email, Reason::SignUp).await?;
    session.flash("sign-up", "Check your email: we sent you a link to continue.");
    Ok(Redirect::to(Route::SignUp))
}
