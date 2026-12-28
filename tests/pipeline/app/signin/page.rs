use coldforge::prelude::*;

use crate::{AppState, Route, SignIn};

#[page]
fn page(form: FormState<sign_in>, session: Session) -> View {
    let notice = session.take_flash("notice");
    view! {
        {notice.map(|notice| view! { <p class="notice">{notice}</p> })}
        <ActionForm action={sign_in}>
            {form.message().map(|message| view! { <p class="message">{message}</p> })}
            <input name="email" value={form.old("email")} />
            <input name="password" type="password" value={form.old("password")} />
            <button>"Sign in"</button>
        </ActionForm>
    }
}

/// Lets `open sesame` in, and records what it was given.
#[action]
async fn sign_in(
    State(state): State<AppState>,
    session: Session,
    Form(form): Form<SignIn>,
) -> Result<Redirect> {
    state.edit_guestbook(|seen| seen.push(form.password.clone()));
    if form.password != "open sesame" {
        return Err(Invalid::message("Wrong email or password").into());
    }
    session.insert("email", &form.email)?;
    session.flash("notice", "Welcome back.");
    Ok(Redirect::to(Route::Signin))
}
