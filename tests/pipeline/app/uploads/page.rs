use coldforge::prelude::*;

use crate::AppState;

#[page]
async fn page(State(state): State<AppState>, form: FormState<upload>) -> View {
    view! {
        <ActionForm action={upload} files={true}>
            <input name="caption" value={form.old("caption")} />
            {form.error("caption").map(|error| view! { <p class="error">{error}</p> })}
            <input type="file" name="photo" />
            <button>"Upload"</button>
        </ActionForm>
        <ul>
            {state.uploads().into_iter().map(|(caption, file, size)| view! {
                <li>{caption} " " {file} " " {size}</li>
            }).collect::<Vec<_>>()}
        </ul>
    }
}

/// Keeps a caption and a file. Any field it does not expect fails, which proves the action never
/// sees Coldforge's own `_cf_` fields.
#[action]
async fn upload(State(state): State<AppState>, mut form: Multipart) -> Result<Redirect> {
    let mut caption = String::new();
    let mut photo = None;
    while let Some(field) = form.next_field().await? {
        let name = field.name().unwrap_or_default().to_owned();
        match name.as_str() {
            "caption" => caption = field.text().await?,
            "photo" => {
                let file = field.file_name().unwrap_or_default().to_owned();
                photo = Some((file, field.bytes().await?.len()));
            }
            other => return Err(Invalid::message(format!("unexpected field {other}")).into()),
        }
    }
    if caption.trim().is_empty() {
        return Err(Invalid::field("caption", "Write a caption").into());
    }
    let (file, size) = photo.unwrap_or_default();
    state
        .uploads
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push((caption, file, size));
    Ok(Redirect::back())
}
