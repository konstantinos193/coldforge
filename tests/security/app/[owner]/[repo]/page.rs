use coldforge::prelude::*;

/// Only `octo`'s repositories exist, so other two-segment paths stay 404.
#[page]
fn page(Path((owner, repo)): Path<(String, String)>) -> Result<View> {
    if owner != "octo" {
        return Err(Error::not_found());
    }
    Ok(view! { <p>{owner}"/"{repo}</p> })
}
