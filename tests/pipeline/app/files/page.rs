use coldforge::prelude::*;

use crate::AppState;

#[page]
async fn page() -> View {
    view! {
        <ActionForm action={archive} files={true}><input type="file" name="file" /></ActionForm>
        <ActionForm action={avatar} files={true}><input type="file" name="file" /></ActionForm>
    }
}

/// Reads the file in chunks, so a big one never sits in memory.
async fn keep(state: &AppState, mut form: Multipart) -> Result<Redirect> {
    while let Some(mut field) = form.next_field().await? {
        let name = field.file_name().unwrap_or_default().to_owned();
        let mut size = 0;
        while let Some(chunk) = field.chunk().await? {
            size += chunk.len();
        }
        state
            .uploads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((String::new(), name, size));
    }
    Ok(Redirect::back())
}

#[action(upload = "20MB")]
async fn archive(State(state): State<AppState>, form: Multipart) -> Result<Redirect> {
    keep(&state, form).await
}

#[action(upload = "1KB")]
async fn avatar(State(state): State<AppState>, form: Multipart) -> Result<Redirect> {
    keep(&state, form).await
}
