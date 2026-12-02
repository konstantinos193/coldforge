use coldforge::prelude::*;

use crate::Route;

#[layout]
async fn layout(children: Children) -> View {
    view! {
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8" />
                <meta name="viewport" content="width=device-width, initial-scale=1" />
                <title>"Coldforge hello"</title>
            </head>
            <body>
                <nav>
                    <a href={Route::Home}>"Home"</a>
                    " "
                    <a href={Route::Rooms}>"Rooms"</a>
                    " "
                    <a href={Route::About}>"About"</a>
                </nav>
                <main>{children}</main>
            </body>
        </html>
    }
}
