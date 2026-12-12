use coldforge::prelude::*;

use crate::actions::note;

#[page]
fn page(form: FormState<note>) -> View {
    view! {
        <ActionForm action={note}>
            <input name="text" value={form.old("text")} />
            {form.error("text").map(|error| view! { <p class="error">{error}</p> })}
            <button>"Send"</button>
        </ActionForm>
    }
}
