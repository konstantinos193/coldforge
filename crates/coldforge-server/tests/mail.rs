//! The promise of jobs and email together: "never lost, very rarely twice". A real process is
//! killed at the two worst moments, started again, and the email arrives.
//!
//! The process is this test binary again, running only `the_app`.

#![cfg(all(feature = "sqlite", feature = "mail"))]
#![allow(clippy::unwrap_used, clippy::expect_used)] // Integration tests: panics are failures.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use coldforge_server::Error;
use coldforge_server::jobs::{self, Job, Jobs, Run};
use coldforge_server::mail::{Email, Mailer};
use coldforge_view::HtmlWriter;
use serde::{Deserialize, Serialize};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};

const DATABASE: &str = "COLDFORGE_TEST_DATABASE";
const BOOK: &str = "COLDFORGE_TEST_BOOK";

#[derive(Serialize, Deserialize)]
struct Confirm {
    booking: i64,
}

impl Job for Confirm {
    const NAME: &'static str = "confirm";
    type State = (SqlitePool, Mailer);

    async fn run(self, (db, mail): &Self::State, run: &Run) -> Result<(), Error> {
        let guest: String = sqlx::query_scalar("SELECT guest FROM bookings WHERE id = ?1")
            .bind(self.booking)
            .fetch_one(db)
            .await?;
        let mut body = HtmlWriter::new();
        body.raw("<p>");
        body.text("See you soon, Zoë");
        body.raw("</p>");
        mail.send(Email::new(guest, "Your booking", body.finish()).once(run))
            .await
    }
}

/// Not a test of its own: the app that [`it_arrives`] starts, kills and starts again.
#[tokio::test]
#[ignore = "started by the other tests"]
async fn the_app() {
    let Some(database) = std::env::var_os(DATABASE) else {
        return;
    };
    let options = SqliteConnectOptions::new()
        .filename(database)
        .create_if_missing(true);
    let db = SqlitePool::connect_with(options).await.unwrap();
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS bookings (id INTEGER PRIMARY KEY, guest TEXT NOT NULL)",
    )
    .execute(&db)
    .await
    .unwrap();
    let state = (db.clone(), Mailer::from_env().unwrap());
    let _workers = Jobs::new(&db, state)
        .register::<Confirm>()
        .takeover_after(Duration::from_secs(1))
        .start()
        .await
        .unwrap();
    if std::env::var_os(BOOK).is_some() {
        // What an action does: the row and the email are saved together.
        let mut tx = db.begin().await.unwrap();
        let booking = sqlx::query("INSERT INTO bookings (guest) VALUES ('ann@example.com')")
            .execute(&mut *tx)
            .await
            .unwrap()
            .last_insert_rowid();
        jobs::enqueue(&mut tx, &Confirm { booking }).await.unwrap();
        tx.commit().await.unwrap();
    }
    // Until it is killed.
    tokio::time::sleep(Duration::from_secs(60)).await;
}

struct App(Child);

impl App {
    fn start(directory: &Path, smtp: u16, book: bool) -> Self {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "the_app", "--ignored"])
            .current_dir(directory)
            .env(DATABASE, directory.join("app.db"))
            .env("COLDFORGE_SMTP_URL", format!("smtp://127.0.0.1:{smtp}"))
            .env("COLDFORGE_MAIL_FROM", "App <app@example.com>")
            .stdout(Stdio::null());
        if book {
            command.env(BOOK, "1");
        }
        Self(command.spawn().unwrap())
    }

    /// End it without a word, as a power cut or `kill -9` does.
    fn kill(mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Just enough of a mail server. Returns the message, and answers that it has it if `accept`.
fn receive(connection: &TcpStream, accept: bool) -> String {
    connection
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let mut out = connection;
    let mut lines = BufReader::new(connection).lines().map(Result::unwrap);
    out.write_all(b"220 test\r\n").unwrap();
    loop {
        let line = lines.next().unwrap();
        if line == "DATA" {
            break;
        }
        out.write_all(b"250 ok\r\n").unwrap();
    }
    out.write_all(b"354 go on\r\n").unwrap();
    let message: Vec<_> = lines.by_ref().take_while(|line| line != ".").collect();
    if accept {
        out.write_all(b"250 kept\r\n").unwrap();
        let _ = lines.next(); // QUIT
        let _ = out.write_all(b"221 bye\r\n");
    }
    message.join("\n")
}

fn header<'a>(message: &'a str, name: &str) -> &'a str {
    message
        .lines()
        .find_map(|line| line.strip_prefix(name))
        .unwrap_or_else(|| panic!("no {name} in {message}"))
        .trim()
}

fn wait_for_connection(server: &TcpListener) -> TcpStream {
    let (sender, receiver) = std::sync::mpsc::channel();
    let server = server.try_clone().unwrap();
    std::thread::spawn(move || sender.send(server.accept().unwrap().0));
    receiver
        .recv_timeout(Duration::from_secs(30))
        .expect("the app did not connect to the mail server")
}

#[test]
fn an_app_killed_between_the_commit_and_the_email_sends_it_after_a_restart() {
    let directory = tempfile::tempdir().unwrap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();

    // The row is committed and the job runs, but the mail server has not even said hello.
    let app = App::start(directory.path(), port, true);
    let connection = wait_for_connection(&server);
    app.kill();
    drop(connection);

    let app = App::start(directory.path(), port, false);
    let message = receive(&wait_for_connection(&server), true);
    assert_eq!(header(&message, "To:"), "ann@example.com");
    assert_eq!(header(&message, "Subject:"), "Your booking");
    assert!(message.contains("text/plain") && message.contains("text/html"));
    drop(app);
}

#[test]
fn an_app_killed_before_it_noted_the_email_sends_it_again_with_the_same_id() {
    let directory = tempfile::tempdir().unwrap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();

    // The server has the whole message, and the app dies before it hears so.
    let app = App::start(directory.path(), port, true);
    let connection = wait_for_connection(&server);
    let first = receive(&connection, false);
    app.kill();
    drop(connection);

    let app = App::start(directory.path(), port, false);
    let second = receive(&wait_for_connection(&server), true);
    let id = header(&first, "Message-ID:");
    assert!(id.starts_with('<') && id.ends_with("@example.com>"), "{id}");
    assert_eq!(id, header(&second, "Message-ID:"));

    // And then it is done: nothing is sent a third time.
    server.set_nonblocking(true).unwrap();
    std::thread::sleep(Duration::from_millis(2500));
    assert!(server.accept().is_err(), "it was sent a third time");
    drop(app);
}
