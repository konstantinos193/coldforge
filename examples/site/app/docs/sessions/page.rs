use coldforge::prelude::*;

use crate::Route;
use crate::_components::ui::*;

pub fn metadata() -> Metadata {
    Metadata::new().title("Sessions · Coldforge")
}

const TOC: &[(&str, &str)] = &[
    ("values", "Store values"),
    ("flash", "Flash messages"),
    ("signing-in", "Signing in"),
    ("how", "How it is stored"),
    ("store", "Revocable sessions"),
];

const VALUES: &str = r#"#[action]
async fn choose_currency(session: Session, Form(input): Form<Currency>) -> Result<Redirect> {
    session.insert("currency", input.code)?;
    Ok(Redirect::back())
}

#[page(static)]
async fn page(session: Session) -> View {
    let currency: String = session.get("currency").unwrap_or_else(|| "EUR".to_owned());
    view! { <p>"Prices in " {currency}</p> }
}"#;

const FLASH: &str = r#"// In the action, before the redirect
session.flash("notice", "Your booking request is in.");

// In a layout, so every page under it shows it
#[layout]
async fn layout(children: Children, session: Session) -> View {
    let notice = session.take_flash("notice");
    view! {
        {notice.map(|notice| view! { <p class="notice">{notice}</p> })}
        {children}
    }
}"#;

const USER: &str = r#"use coldforge::axum::RequestPartsExt;
use coldforge::axum::extract::FromRequestParts;
use coldforge::axum::http::request::Parts;
use coldforge::prelude::*;

/// The signed-in user. Take it as an argument and the page or action
/// only runs for signed-in visitors; everyone else goes to the sign-in page.
pub struct User {
    pub id: u32,
}

impl FromRequestParts<AppState> for User {
    type Rejection = Redirect;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Redirect> {
        let to_sign_in = || Redirect::to(Route::SignIn);
        let session: Session = parts.extract_with_state(state).await.map_err(|_| to_sign_in())?;
        let id = session.get("user_id").ok_or_else(to_sign_in)?;
        Ok(User { id })
    }
}"#;

const SIGN_IN: &str = r#"#[action]
async fn sign_in(
    State(state): State<AppState>,
    session: Session,
    Form(input): Form<SignIn>,
) -> Result<Redirect> {
    let Some(user) = state.db.check_password(&input.email, &input.password).await? else {
        return Err(Invalid::message("Wrong email or password").into());
    };
    session.insert("user_id", user.id)?;
    // A new CSRF token (and, with a store, a new session id) for the signed-in visitor.
    session.renew();
    Ok(Redirect::to(Route::Account))
}

#[action]
async fn sign_out(session: Session) -> Redirect {
    session.clear();
    Redirect::to(Route::Home)
}

#[page(static)]
async fn page(user: User) -> View {
    view! { <p>"Signed in as user " {user.id}</p> }
}"#;

const STORE: &str = r#"use coldforge::{MemoryStore, Sessions};

let sessions = Sessions::new(MemoryStore::new());
// Or, with the redis feature, shared by every instance:
// let sessions = Sessions::new(coldforge::RedisStore::connect(&redis_url).await?);
let state = AppState { sessions: sessions.clone(), db };
coldforge::serve(app::router().with_state(state).layer(Extension(sessions))).await

// After sign-in, keep session.id() with the user. To end it from anywhere:
state.sessions.revoke(&id).await?;"#;

#[page(static)]
fn page() -> View {
    view! {
        <DocPage section="Building your app" title="Sessions" toc={TOC}
            prev={Some((Route::DocsActions, "Actions and forms"))}
            next={Some((Route::DocsAccounts, "Accounts and guards"))}>
            <p class="lede">
                "A session keeps a little data per visitor across requests: who signed in, a "
                "chosen currency, a message for the next page. Take " <code>"Session"</code>
                " as an argument in any page, layout, action, handler or middleware."
            </p>

            <h2 id="values">"Store values"</h2>
            <p>
                <code>"insert"</code> " stores anything that serializes, " <code>"get"</code>
                " reads it back as the type you ask for, and " <code>"remove"</code> " takes it "
                "out. A value that is missing, or not of that type, reads as " <code>"None"</code> "."
            </p>
            <Code file="app/page.rs" code={VALUES} />

            <h2 id="flash">"Flash messages"</h2>
            <p>
                "A flash message waits in the session until a page takes it, then is gone. Leave "
                "one in an action and show it on the page the action redirects to."
            </p>
            <Code code={FLASH} />

            <h2 id="signing-in">"Signing in"</h2>
            <p>
                "Coldforge has no user model: you check the password, then keep the user's id in "
                "the session. An extractor turns that id into a user, and sends anyone without "
                "one to the sign-in page."
            </p>
            <Code file="src/lib.rs" code={USER} />
            <Code file="app/account/page.rs" code={SIGN_IN} />
            <p>
                <code>"renew"</code> " on sign-in sends a new CSRF token, so a token seen "
                "before signing in is worthless after it, and with a store moves the session to "
                "a new id. " <code>"clear"</code> " signs out: it forgets everything and deletes the cookie. "
                "Hash passwords with a slow hash such as Argon2, never store them as they are."
            </p>

            <h2 id="how">"How it is stored"</h2>
            <ul>
                <li>
                    "The session lives in the " <code>"cf_session"</code> " cookie ("
                    <code>"__Host-cf_session"</code> " over HTTPS), encrypted "
                    "with XChaCha20-Poly1305 under a key derived from "
                    <code>"COLDFORGE_SECRET"</code> ". The visitor can neither read nor change it, "
                    "and every instance with the same secret reads it, so there is no store to run."
                </li>
                <li>
                    "A cookie holds about 4 KB. Keep ids in the session, not records: a session "
                    "that grows past that fails the request with a 500 rather than losing data."
                </li>
                <li>
                    "It lasts 14 days after it was last written, and is renewed when used after "
                    "half of that. The server cannot end it early: changing "
                    <code>"COLDFORGE_SECRET"</code> " signs everyone out."
                </li>
                <li>
                    "The cookie is " <code>"HttpOnly"</code> " and " <code>"SameSite=Lax"</code>
                    ", and " <code>"Secure"</code> " in production or behind HTTPS. Responses "
                    "that use the session receive " <code>"Cache-Control: private, no-store"</code> "."
                </li>
            </ul>

            <h2 id="store">"Revocable sessions"</h2>
            <p>
                "Install a " <code>"SessionStore"</code> " and the data moves to it: the cookie "
                "then carries only a sealed random id. A session can be ended from the server, "
                "say when a password changes, and may grow past 4 KB. "
                <code>"MemoryStore"</code> " is for one instance; the " <code>"redis"</code>
                " feature's " <code>"RedisStore"</code> " is shared by all of them."
            </p>
            <Code file="src/main.rs" code={STORE} />
        </DocPage>
    }
}
