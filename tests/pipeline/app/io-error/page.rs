use coldforge::prelude::*;

#[page]
async fn page() -> Result<View> {
    std::fs::read_to_string("/this/file/does/not/exist/secret-path")?;
    Ok(view! { "unreachable" })
}
