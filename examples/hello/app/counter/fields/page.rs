use coldforge::prelude::*;
use hello_islands::{Fields, FieldsProps, IconCounter, IconCounterProps};

#[page]
async fn page() -> View {
    view! {
        <h1>"Fields"</h1>
        <p>"An island keeps these fields and the table cell up to date, and the icon button counts a click made before its island has loaded."</p>
        <Fields draft={"First draft".to_owned()} nickname={Some("Bo".to_owned())} />
        <section id="icon">
            <h2>"On interaction"</h2>
            <IconCounter start={0} />
        </section>
    }
}

pub fn metadata() -> Metadata {
    Metadata::new().title("Fields")
}
