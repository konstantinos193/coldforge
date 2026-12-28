use coldforge::prelude::*;

use crate::accounts::{self, Reason};
use crate::{AppState, Route};

pub fn metadata() -> Metadata {
    Metadata::new().title("Forgot your password?")
}

#[page]
async fn page(session: Session, form: FormState<forgot_password>) -> View {
    let notice = session.take_flash("forgot-password");
    view! {
        <h1>"Forgot your password?"</h1>
        {notice.map(|notice| view! { <p role="status">{notice}</p> })}
        <ActionForm action={forgot_password}>
            {form.message().map(|message| view! { <p role="alert">{message}</p> })}
            <label>"Email" <input autocomplete="email" {..form.input("email")} /></label>
            {form.error("email").map(|error| view! { <p role="alert">{error}</p> })}
            <button>"Send the link"</button>
        </ActionForm>
        <p><a href={Route::SignIn}>"Back to signing in"</a></p>
    }
}

#[derive(serde::Deserialize, Validate)]
struct ForgotPassword {
    #[validate(required, email, length(max = 254))]
    email: String,
}

/// Answers the same whether or not the address has an account.
#[action]
async fn forgot_password(
    State(state): State<AppState>,
    session: Session,
    client: ClientIp,
    Form(form): Form<ForgotPassword>,
) -> Result<Redirect> {
    accounts::ask_for_link(&state, client, &form.email, Reason::Forgot).await?;
    session.flash(
        "forgot-password",
        "If that address has an account, a link to choose a new password is on its way.",
    );
    Ok(Redirect::to(Route::ForgotPassword))
}
