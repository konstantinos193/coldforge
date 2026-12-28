use coldforge::prelude::*;

use crate::Route;
use crate::_components::ui::*;
use crate::highlight::Lang;

pub fn metadata() -> Metadata {
    Metadata::new()
        .title("Jobs and email · Coldforge")
        .description("Background and scheduled jobs in your own database, and email written with view!. No other server to run.")
}

const TOC: &[(&str, &str)] = &[
    ("job", "A job"),
    ("start", "Start the workers"),
    ("schedule", "On a schedule"),
    ("twice", "Never lost, very rarely twice"),
    ("email", "Email"),
    ("tests", "In tests"),
];

const FEATURES: &str = r#"coldforge = { version = "0.1.1", features = ["postgres", "mail"] }   # or "sqlite""#;

const JOB: &str = r#"use coldforge::jobs::{self, Job, Run};

#[derive(Serialize, Deserialize)]
pub struct SendReceipt { pub order: i64 }

impl Job for SendReceipt {
    const NAME: &'static str = "send-receipt";
    type State = AppState;

    async fn run(self, state: &AppState, run: &Run) -> Result<()> {
        let order = state.order(self.order).await?;
        let email = Email::new(&order.email, "Your receipt", receipt(&order));
        state.mail.send(email.once(run)).await
    }
}"#;

const ENQUEUE: &str = r#"let mut tx = state.db.begin().await?;
save_order(&mut tx, &order).await?;
jobs::enqueue(&mut tx, &SendReceipt { order: order.id }).await?;
tx.commit().await?;"#;

const START: &str = r#"Jobs::new(&state.db, state.clone())
    .register::<SendReceipt>()
    .schedule(Schedule::daily(3, 0), &CleanUp {})
    .start()
    .await?;

coldforge::serve(my_app::router().with_state(state)).await"#;

const EMAIL: &str = r#"let link = state.mail.url(Route::Booking { id });
let email = Email::new(&guest.email, "Your booking", view! {
    <h1>"See you soon"</h1>
    <p><a href={link}>"Your booking"</a></p>
});
state.mail.send(email).await?;"#;

const TEST: &str = r#"let mail = Mailer::for_test();
let state = AppState { mail: mail.clone(), db };
let jobs = Jobs::new(&state.db, state.clone()).register::<SendReceipt>();

// ... post the order
jobs.run_due().await?;
assert_eq!(mail.sent().len(), 1);"#;

#[page(static)]
fn page() -> View {
    view! {
        <DocPage section="Building your app" title="Jobs and email" toc={TOC}
            prev={Some((Route::DocsAccounts, "Accounts and guards"))}
            next={Some((Route::DocsIslands, "Islands"))}>
            <p class="lede">
                "Send an email, resize a picture, clean up at night: work that should not keep a "
                "visitor waiting goes in a job. Jobs live in the app's own database, so there is "
                "no other server to run."
            </p>
            <Code lang={Lang::Toml} file="Cargo.toml" code={FEATURES} />

            <h2 id="job">"A job"</h2>
            <p>
                "A job is a type. Its fields are what it needs, and " <code>"run"</code>
                " does the work."
            </p>
            <Code file="src/jobs.rs" code={JOB} />
            <p>
                "Add it in the transaction that saves the order. Both are kept, or neither is: "
                "an order never lacks its receipt, and a receipt never has no order."
            </p>
            <Code code={ENQUEUE} />

            <h2 id="start">"Start the workers"</h2>
            <p>
                "In main.rs, before " <code>"serve()"</code> ", which stops them on shutdown. The "
                "table is made on the first start. Each instance runs four jobs at once unless you say "
                "otherwise with " <code>"workers(n)"</code> "."
            </p>
            <Code file="src/main.rs" code={START} />

            <h2 id="schedule">"On a schedule"</h2>
            <p>
                <code>"Schedule::every(duration)"</code> ", " <code>"hourly(minute)"</code> " and "
                <code>"daily(hour, minute)"</code> ", in UTC. With several instances a scheduled job "
                "still runs once."
            </p>

            <h2 id="twice">"Never lost, very rarely twice"</h2>
            <p>
                "A job leaves the table only when it has finished. One that fails is tried again, "
                "eight times unless you say otherwise, with a delay that grows from 10 seconds to 12 "
                "hours. After the last failure it stays in the table with its error. When a process "
                "dies in the middle, another worker takes its job over."
            </p>
            <p>
                "If the process dies after the work and before the table says so, the job runs again. "
                "So write a job so that running it twice does no harm: " <code>"run.id()"</code>
                " is the same both times."
            </p>
            <Note>
                <p>
                    <strong>"Good to know: "</strong>
                    "a job is stored as JSON that anyone with access to the database can read. Put "
                    "the id of an account in it, never a password."
                </p>
            </Note>

            <h2 id="email">"Email"</h2>
            <p>
                "The body is a " <code>"view!"</code> ". It is sent as HTML and as plain text made "
                "from it, and " <code>"mail.url"</code> " gives a full link to a typed route."
            </p>
            <Code code={EMAIL} />
            <p>
                <code>"Mailer::from_env()"</code> " reads the settings. In development nothing is "
                "sent: emails show at " <code>"/_cf/mail"</code> ", to your own computer only. In "
                "production the app needs " <code>"COLDFORGE_SMTP_URL"</code> ", "
                <code>"COLDFORGE_MAIL_FROM"</code> " and " <code>"COLDFORGE_URL"</code>
                ", and does not start without them."
            </p>
            <p>
                "Send from a job, so that a mail server that is down costs a delay and not the email. "
                <code>"once(run)"</code> " gives an email the same id each time it is tried."
            </p>

            <h2 id="tests">"In tests"</h2>
            <Code code={TEST} />
        </DocPage>
    }
}
