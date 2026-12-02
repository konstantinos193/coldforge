use coldforge::prelude::*;

/// Shows the message an action left in the session, once.
#[layout]
async fn layout(children: Children, session: Session) -> View {
    let notice = session.take_flash("notice");
    view! {
        <section class="rooms">
            <h2>"Rooms"</h2>
            {notice.map(|notice| view! { <p class="notice">{notice}</p> })}
            {children}
        </section>
    }
}
