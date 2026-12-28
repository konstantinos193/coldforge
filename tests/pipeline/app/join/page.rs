use coldforge::prelude::*;

use crate::{AppState, Join};

#[page]
async fn page(form: FormState<join>) -> View {
    view! {
        <ActionForm action={join}>
            {["full-name", "email", "password", "guests", "code"].into_iter().map(|name| view! {
                <label>{name} <input {..form.input(name)} /></label>
                {form.error(name).map(|error| view! { <p id={format!("{name}-error")}>{error}</p> })}
            }).collect::<Vec<_>>()}
            <button>"Join"</button>
        </ActionForm>
    }
}

/// The list of who joined proves whether the action ran.
#[action]
async fn join(State(state): State<AppState>, Form(new): Form<Join>) -> Result<Redirect> {
    state.edit_guestbook(|entries| entries.push(format!("{} x{}", new.full_name, new.guests)));
    Ok(Redirect::back())
}
