use coldforge::prelude::*;

use crate::Route;

/// Where adding a note lands: a page with a stylesheet and description of its own, which an
/// enhanced form must bring along as a plain navigation would.
#[page]
async fn page(session: Session) -> View {
    let notice = session.take_flash("notice");
    view! {
        <h1>"Note added"</h1>
        {notice.map(|notice| view! { <p class="notice">{notice}</p> })}
        <p><a href={Route::Notes}>"Back to the notes"</a></p>
    }
}

pub fn metadata() -> Metadata {
    Metadata::new()
        .title("Note added")
        .description("Your note is saved")
        .stylesheet("/done.css")
}
