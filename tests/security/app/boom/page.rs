use coldforge::prelude::*;

#[page]
fn page() -> Result<View> {
    Err(Error::from(std::io::Error::other(
        r"db password is hunter2 at C:\secret\app.toml",
    )))
}
