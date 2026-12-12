use coldforge::prelude::*;
use hello_islands::{Checklist, ChecklistProps, Task};

#[page]
async fn page() -> View {
    let tasks = ["Make the beds", "Clean the windows", "Restock the minibar"]
        .into_iter()
        .zip(1..)
        .map(|(text, id)| Task {
            id,
            text: text.to_owned(),
        })
        .collect::<Vec<_>>();
    view! {
        <h1>"A list"</h1>
        <p>"The server rendered these tasks. In the browser, rows come and go without the page rendering again, and a row that moves keeps its state."</p>
        <Checklist tasks={tasks} />
    }
}

pub fn metadata() -> Metadata {
    Metadata::new().title("List")
}
