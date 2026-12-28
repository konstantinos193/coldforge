use coldforge::prelude::*;

use crate::Route;
use crate::_components::ui::*;
use crate::highlight::Lang;

pub fn metadata() -> Metadata {
    Metadata::new()
        .title("Accounts and guards · Coldforge")
        .description("Sign up, confirm an email address, sign in, reset a password: one command writes the pages into your app, and guard.rs keeps a folder private.")
}

const TOC: &[(&str, &str)] = &[
    ("auth", "An app with accounts"),
    ("user", "Who is signed in"),
    ("guard", "Keep a folder private"),
    ("decisions", "What it decides for you"),
    ("production", "In production"),
    ("tools", "The parts, on their own"),
];

const NEW: &str = "coldforge new my-app --db postgres --auth   # or --db sqlite
cd my-app
coldforge dev";

const USER: &str = r#"#[page]
async fn page(user: User) -> View {
    view! { <p>"Signed in as " {&user.email}</p> }
}

// For a page anyone may see:
#[layout]
async fn layout(user: Option<User>, children: Children) -> View {
    view! {
        <nav>{if user.is_some() { "Your account" } else { "Sign in" }}</nav>
        {children}
    }
}"#;

const GUARD: &str = r#"use coldforge::prelude::*;

use crate::accounts::User;

#[guard]
fn guard(_user: User) {}"#;

const ROLE: &str = r#"#[guard]
async fn guard(user: User) -> Result<()> {
    if user.is_admin { Ok(()) } else { Err(Error::not_found()) }
}"#;

const PRODUCTION: &str = r#"COLDFORGE_SMTP_URL=smtps://user:password@smtp.example.com
COLDFORGE_MAIL_FROM="My app <hello@example.com>"
COLDFORGE_URL=https://example.com
COLDFORGE_TRUSTED_PROXIES=127.0.0.1   # behind a proxy: its address"#;

const TOOLS: &str = r#"# Cargo.toml
coldforge = { version = "0.1.1", features = ["accounts"] }"#;

const TOOLS_CODE: &str = r#"use coldforge::accounts::{Attempts, Token, check_password, hash_password};

// Kept in the database: an Argon2id hash with its own salt.
let stored = hash_password(form.password).await?;

// None when there is no such account: the answer is no, and takes as long.
if !check_password(form.password, stored.as_deref()).await? {
    return Err(Invalid::message("That email and password do not match").into());
}

// A link for an email: the secret goes in the link, its hash in the database.
let token = Token::new()?;
save(token.stored(), user.id).await?;
let link = mail.url(Route::ChoosePasswordToken { token: token.secret().to_owned() });"#;

#[page(static)]
fn page() -> View {
    view! {
        <DocPage section="Building your app" title="Accounts and guards" toc={TOC}
            prev={Some((Route::DocsSessions, "Sessions"))}
            next={Some((Route::DocsJobs, "Jobs and email"))}>
            <p class="lede">
                "One command gives a new app the pages every app with accounts needs: sign up, "
                "confirm the address, sign in, reset the password, sign out. They work without "
                "JavaScript, and they are files in your project, yours to change."
            </p>

            <h2 id="auth">"An app with accounts"</h2>
            <Code lang={Lang::Shell} file="Terminal" code={NEW} />
            <p>
                "Open /sign-up and enter an address. Nothing is sent during development: read the "
                "email at " <code>"/_cf/mail"</code> " and follow its link to choose a password."
            </p>
            <p>
                "The pages are in app/, the rules behind them in "
                <code>"src/accounts.rs"</code> ", and the tables in migrations/. The project's "
                "README says what each file does."
            </p>

            <h2 id="user">"Who is signed in"</h2>
            <p>
                <code>"User"</code> " is an extractor in your app. Take it as an argument in a page, "
                "layout, action or handler, and visitors who are not signed in go to the sign-in "
                "page. Take " <code>"Option<User>"</code> " to let them in."
            </p>
            <Code code={USER} />

            <h2 id="guard">"Keep a folder private"</h2>
            <p>
                "A " <code>"guard.rs"</code> " runs before everything in its folder and the folders "
                "below: layouts, pages, handlers, cached pages, and the actions defined there, "
                "before their form or upload is read. A page you add later is covered without "
                "a thought."
            </p>
            <Code file="app/account/guard.rs" code={GUARD} />
            <p>
                "It takes the same arguments as a page. Return " <code>"()"</code> " to let the "
                "request through, or an error or a redirect to stop it. Guards of outer folders "
                "run first. This one shows the not-found page to everyone but administrators:"
            </p>
            <Code file="app/admin/guard.rs" code={ROLE} />
            <Note>
                <p>
                    <strong>"Good to know: "</strong>
                    "an action is guarded by the folder it is defined in, not by the page that shows "
                    "its form. Keep the actions of a private folder in that folder."
                </p>
            </Note>

            <h2 id="decisions">"What it decides for you"</h2>
            <ul>
                <li>"People sign up with their address only, and choose a password with the link they are sent. So every address is confirmed before the first sign-in."</li>
                <li>"No form says whether an address has an account. That is only ever in the email."</li>
                <li>"Links work once, for an hour. The database holds their hash, not the link."</li>
                <li>"Signing in is limited per visitor and per address, and takes the same time whether or not the account exists."</li>
                <li>"A new password, and \"Sign out everywhere\", end every session of the account."</li>
            </ul>
            <p>
                "The limits count in each instance on its own, and an address has one for tries from "
                "everywhere. So someone with many computers can keep its owner from signing in for "
                "a while, though not get in. Passkeys and signing in with another provider are "
                "not included."
            </p>

            <h2 id="production">"In production"</h2>
            <p>"The app does not start until it knows how to send email and what its address is:"</p>
            <Code lang={Lang::Shell} code={PRODUCTION} />
            <p>
                "Set the proxies when there is one. Without it every visitor seems to be the proxy "
                "and they share one limit on attempts."
            </p>

            <h2 id="tools">"The parts, on their own"</h2>
            <p>
                "An existing app can use what the pages are made of. It is in "
                <code>"coldforge::accounts"</code> ", behind a feature:"
            </p>
            <Code lang={Lang::Toml} code={TOOLS} />
            <Code code={TOOLS_CODE} />
        </DocPage>
    }
}
