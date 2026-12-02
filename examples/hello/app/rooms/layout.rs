use coldforge::prelude::*;

#[layout]
async fn layout(children: Children) -> View {
    view! {
        <section class="rooms">
            <h2>"Rooms"</h2>
            {children}
        </section>
    }
}
