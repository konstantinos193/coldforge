use coldforge::prelude::*;

use crate::Route;
use crate::_components::ui::*;

pub fn metadata() -> Metadata {
    Metadata::new().title("Actions and forms · Coldforge")
}

const TOC: &[(&str, &str)] = &[
    ("define", "Define an action"),
    ("action-form", "Post with ActionForm"),
    ("validation", "Validation"),
    ("redirects", "Redirects"),
    ("uploads", "File uploads"),
    ("csrf", "CSRF protection"),
];

const ACTION: &str = r#"#[action]
async fn request_booking(
    State(state): State<AppState>,
    Form(form): Form<BookingForm>,
) -> Result<Redirect> {
    state.request_booking(form.validate(&state)?);
    Ok(Redirect::back())
}"#;

const FORM: &str = r#"#[page]
async fn page(Path(id): Path<u32>, form: FormState<request_booking>) -> Result<View> {
    Ok(view! {
        <ActionForm action={request_booking}>
            {form.message().map(|message| view! { <p class="error">{message}</p> })}
            <input type="hidden" name="room" value={id} />
            <label>"Name " <input name="name" value={form.old("name")} /></label>
            {form.error("name").map(|error| view! { <p class="error">{error}</p> })}
            <button>"Ask"</button>
        </ActionForm>
    })
}"#;

const VALIDATE: &str = r#"let mut invalid = Invalid::new();
if form.name.trim().is_empty() {
    invalid.add("name", "Tell us your name");
}
invalid.check()?;"#;

const UPLOAD: &str = r#"#[page]
async fn page(form: FormState<upload>) -> View {
    view! {
        <ActionForm action={upload} files={true}>
            <input name="caption" value={form.old("caption")} />
            <input type="file" name="photo" />
            <button>"Upload"</button>
        </ActionForm>
    }
}

#[action]
async fn upload(mut form: Multipart) -> Result<Redirect> {
    while let Some(field) = form.next_field().await? {
        // Copy the name out: reading the contents consumes the field.
        let name = field.name().unwrap_or_default().to_owned();
        if name == "photo" {
            let file = field.file_name().unwrap_or_default().to_owned();
            let bytes = field.bytes().await?;
            // ... store it
        }
    }
    Ok(Redirect::back())
}"#;

#[page(static)]
fn page() -> View {
    view! {
        <DocPage section="Building your app" title="Actions and forms" toc={TOC}
            prev={Some((Route::DocsStreaming, "Streaming and loading"))}
            next={Some((Route::DocsSessions, "Sessions"))}>
            <p class="lede">
                "An action is a server function that a form posts to. It works with JavaScript "
                "turned off, and CSRF protection is always on."
            </p>

            <h2 id="define">"Define an action"</h2>
            <p>
                "Mark an async function with " <code>"#[action]"</code> ". It gets a POST "
                "endpoint at " <code>"/_cf/action/<hash>"</code> ", where the hash comes from its "
                "name, so moving it to another file keeps its URL. Arguments are Axum extractors, "
                "with the body extractor last."
            </p>
            <Code file="app/rooms/[id]/page.rs" code={ACTION} />
            <p>
                "Actions live in page.rs, layout.rs, route.rs or actions.rs anywhere under app/. "
                "Two actions with the same name fail the build."
            </p>

            <h2 id="action-form">"Post with ActionForm"</h2>
            <p>
                <code>"<ActionForm action={request_booking}>"</code> " renders a normal "
                <code>"<form method=\"post\">"</code> " with two hidden fields: the CSRF token and "
                "the page's own URL. The action prop only accepts an action, never a string."
            </p>
            <Code file="app/rooms/[id]/page.rs" code={FORM} />
            <p>
                "On a page with an island, the islands script posts the form and shows the answer "
                "without loading a page. Write " <code>"enhance={false}"</code> " on a form that "
                "should always load the next page, such as one that signs out."
            </p>

            <h2 id="validation">"Validation"</h2>
            <p>
                "Return " <code>"Invalid"</code> " from the action to show the form again. The page "
                "comes back with status 422, and " <code>"FormState"</code>
                " gives it the field errors and what was typed. FormState is typed by the action, "
                "so two forms on one page never mix their errors. Without JavaScript the post is "
                "kept in the session and the browser is sent back to the page, so the address bar "
                "shows the page, not the action."
            </p>
            <Code code={VALIDATE} />
            <p>
                "When the body does not even fit the form's type (a missing field, or "
                <code>"two"</code> " where it wants a number), " <code>"Form"</code>
                " answers " <code>"Invalid"</code> " for you: the page shows \"Fill in this "
                "field.\" or \"Enter a valid value.\" next to that field. For your own wording, "
                "take the fields as " <code>"String"</code> " and check them as above."
            </p>

            <h2 id="redirects">"Redirects"</h2>
            <p>
                <code>"Redirect::back()"</code> " returns to the page the form was on. "
                <code>"Redirect::to(Route::Rooms)"</code> " goes to a typed route. Both answer 303, "
                "so reloading does not post again. " <code>"Redirect::to_url"</code>
                " takes a string when you need one."
            </p>

            <h2 id="uploads">"File uploads"</h2>
            <p>
                "Give the form " <code>"files={true}"</code> " and it is sent as "
                <code>"multipart/form-data"</code> ". The action reads it with "
                <code>"Multipart"</code> ", one field at a time, in the order of the form."
            </p>
            <Code file="app/photos/page.rs" code={UPLOAD} />
            <p>
                "The CSRF token travels in the upload like in any form, and Coldforge's own "
                "fields are skipped, so the action sees only the form's inputs. An upload may be "
                "at most 10 MiB by default (max_upload_bytes in coldforge.toml changes it) and is "
                "held in memory; a larger one is refused with 413. When the "
                "action answers " <code>"Invalid"</code> ", the text fields come back filled in; "
                "file inputs are empty again, as in any browser."
            </p>

            <h2 id="csrf">"CSRF protection"</h2>
            <p>
                "Every action checks a signed double-submit token: a cookie and a form field that "
                "must match and be signed by the server. Posts the browser marks as cross-site or same-site "
                "are refused, and over HTTPS the cookie is named " <code>"__Host-cf_csrf"</code>
                ", which a sibling subdomain cannot set. Scripts can send the token in an " <code>"x-cf-csrf"</code> " header."
            </p>
            <Note>
                <p>
                    <strong>"Good to know: "</strong>
                    "set " <code>"COLDFORGE_SECRET"</code> " to 32 or more random characters in "
                    "production. Without it, a random key is made per process and forms stop "
                    "working after a restart."
                </p>
            </Note>
        </DocPage>
    }
}
