use coldforge::prelude::*;

#[page]
async fn page() -> Result<View> {
    Err(Error::new(StatusCode::IM_A_TEAPOT, "short and stout"))
}
