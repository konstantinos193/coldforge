//! Email over SMTP, written with `view!`.
//!
//! ```ignore
//! let link = state.mail.url(Route::Booking { id });
//! let email = Email::new(&guest.email, "Your booking", view! {
//!     <h1>"See you soon"</h1>
//!     <p><a href={link}>"Your booking"</a></p>
//! });
//! state.mail.send(email).await?;
//! ```
//!
//! [`Mailer::from_env`] reads who the app writes as from `coldforge.toml`, and the server to
//! send through from `COLDFORGE_SMTP_URL`, since it holds a password:
//!
//! ```toml
//! [server]
//! url = "https://example.com"        # or COLDFORGE_URL: links in emails start with it
//!
//! [mail]
//! from = "Example <hello@example.com>"   # or COLDFORGE_MAIL_FROM
//! ```
//!
//! **In development nothing is sent.** Without `COLDFORGE_SMTP_URL`, and always under
//! `coldforge dev`, emails are kept in memory and shown at `/_cf/mail`, to this computer only.
//! In production the app does not start without a server, a sender and its URL.
//!
//! Send from a job (`coldforge::jobs`), so a mail server that is down costs a delay and not the
//! email, and give it [`Email::once`] so one that goes out twice shows once.

use std::collections::VecDeque;
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use axum::http::Uri;
use coldforge_view::View;
use lettre::message::{Mailbox, MultiPart};
use lettre::transport::smtp::extension::ClientId;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use sha2::{Digest, Sha256};

use crate::Error;
use crate::config::ServerConfig;
use crate::redirect::AppRoute;

pub(crate) mod mailbox;
mod text;

/// How many emails development and tests keep.
const KEPT: usize = 100;

/// One email to one person. It is sent as HTML and as plain text.
#[derive(Clone, Debug)]
#[must_use = "an email does nothing until `Mailer::send`"]
pub struct Email {
    to: String,
    subject: String,
    html: String,
    text: Option<String>,
    reply_to: Option<String>,
    once: Option<String>,
}

impl Email {
    /// An email to `to` (`ann@example.com` or `Ann <ann@example.com>`). The plain text version
    /// is made from `body`: the words, with each link's address after it.
    pub fn new(to: impl Into<String>, subject: impl Into<String>, body: View) -> Self {
        Self {
            to: to.into(),
            subject: subject.into(),
            html: body.into_html(),
            text: None,
            reply_to: None,
            once: None,
        }
    }

    /// Write the plain text version yourself.
    pub fn text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into());
        self
    }

    /// Where an answer goes, when that is not the sender.
    pub fn reply_to(mut self, address: impl Into<String>) -> Self {
        self.reply_to = Some(address.into());
        self
    }

    /// Give it the same `Message-ID` each time it is sent for `key`: a job's
    /// `Run`, or any text. Most mailboxes show such an email once.
    pub fn once(mut self, key: impl AsRef<str>) -> Self {
        self.once = Some(key.as_ref().to_owned());
        self
    }
}

/// An email that was kept instead of sent, by [`Mailer::for_test`] or in development.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Sent {
    /// Who it is to.
    pub to: String,
    /// Its subject.
    pub subject: String,
    /// The HTML version.
    pub html: String,
    /// The plain text version.
    pub text: String,
    /// Its `Message-ID`.
    pub message_id: String,
    pub(crate) from: String,
    pub(crate) at: SystemTime,
}

type Kept = Arc<Mutex<VecDeque<Sent>>>;

enum Way {
    Smtp(AsyncSmtpTransport<Tokio1Executor>),
    Keep { kept: Kept, tell: bool },
}

struct Inner {
    way: Way,
    from: Mailbox,
    /// The app's own address, without a slash at the end.
    url: String,
}

/// Sends the app's email. Cheap to clone: keep it in the app's state.
#[derive(Clone)]
pub struct Mailer(Arc<Inner>);

impl fmt::Debug for Mailer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never the transport, which holds the password.
        f.debug_struct("Mailer")
            .field("from", &self.0.from)
            .field("url", &self.0.url)
            .field("sends", &matches!(self.0.way, Way::Smtp(_)))
            .finish()
    }
}

impl Mailer {
    /// A mailer with the settings of `coldforge.toml` and the environment. See the
    /// [module](self).
    ///
    /// # Errors
    ///
    /// When a setting is wrong, or missing in production. `COLDFORGE_SMTP_URL` must be
    /// encrypted: `smtps://`, or `smtp://`, which then uses STARTTLS or does not send. Only a
    /// server on this computer may be spoken to in the clear.
    pub fn from_env() -> Result<Self, Error> {
        let config = ServerConfig::load(Path::new("."))?;
        let smtp = match std::env::var("COLDFORGE_SMTP_URL") {
            Ok(url) => Some(url),
            Err(std::env::VarError::NotPresent) => None,
            Err(_) => return Err(Error::internal("COLDFORGE_SMTP_URL must be UTF-8")),
        };
        // Prerendering a production build sends nothing and has no secrets.
        let strict = config.is_production() && std::env::var_os("COLDFORGE_PRERENDER").is_none();
        Self::new(
            smtp.as_deref().filter(|url| !url.trim().is_empty()),
            config.mail_from.as_deref(),
            config.url.as_deref(),
            config.address().port(),
            strict,
            crate::dev::port().is_some(),
        )
    }

    /// A mailer that keeps what it is given, for tests to read with [`sent`](Self::sent). Its
    /// links start with `http://localhost`.
    #[must_use]
    pub fn for_test() -> Self {
        Self(Arc::new(Inner {
            way: Way::Keep {
                kept: Kept::default(),
                tell: false,
            },
            from: local_sender(),
            url: "http://localhost".to_owned(),
        }))
    }

    fn new(
        smtp: Option<&str>,
        from: Option<&str>,
        url: Option<&str>,
        port: u16,
        production: bool,
        dev: bool,
    ) -> Result<Self, Error> {
        if production {
            let missing = match (smtp, from, url) {
                (None, _, _) => "COLDFORGE_SMTP_URL is required in production to send email",
                (_, None, _) => {
                    "`[mail] from` (or COLDFORGE_MAIL_FROM) is required in production to send email"
                }
                (_, _, None) => {
                    "`[server] url` (or COLDFORGE_URL) is required in production: links in emails start with it"
                }
                _ => "",
            };
            if !missing.is_empty() {
                return Err(Error::internal(missing));
            }
            if !url.is_some_and(is_private_link) {
                return Err(Error::internal(
                    "`[server] url` (or COLDFORGE_URL) must start with https:// in production: links in emails can open an account",
                ));
            }
        }
        let url = match url {
            Some(url) => url.trim_end_matches('/').to_owned(),
            None => format!("http://127.0.0.1:{port}"),
        };
        let from = match from {
            Some(from) => from
                .parse()
                .map_err(|_| Error::internal("`[mail] from` is not an email address"))?,
            None => local_sender(),
        };
        let way = match smtp {
            Some(smtp) if !dev => Way::Smtp(transport(smtp, &url)?),
            _ => Way::Keep {
                kept: mailbox::kept(),
                tell: true,
            },
        };
        Ok(Self(Arc::new(Inner { way, from, url })))
    }

    /// The full address of a page of this app, for a link in an email. It starts with the
    /// configured URL and never with the request's `Host`, which whoever asks for the email
    /// chooses.
    #[must_use]
    pub fn url(&self, route: impl AppRoute) -> String {
        format!("{}{route}", self.0.url)
    }

    /// Send `email`, or keep it in development.
    ///
    /// # Errors
    ///
    /// When an address is not one, or the mail server cannot be reached or refuses it.
    pub async fn send(&self, email: Email) -> Result<(), Error> {
        let (message, sent) = self.message(email)?;
        match &self.0.way {
            Way::Smtp(smtp) => {
                smtp.send(message).await?;
            }
            Way::Keep { kept, tell } => {
                if *tell {
                    tracing::info!(
                        "an email was not sent, but kept: read it at {}{}",
                        self.0.url,
                        mailbox::PATH
                    );
                }
                let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
                kept.truncate(KEPT - 1);
                kept.push_front(sent);
            }
        }
        Ok(())
    }

    /// The emails kept so far, the oldest first: with [`for_test`](Self::for_test), and in
    /// development. Empty for a mailer that sends.
    #[must_use]
    pub fn sent(&self) -> Vec<Sent> {
        match &self.0.way {
            Way::Smtp(_) => Vec::new(),
            Way::Keep { kept, .. } => {
                let kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
                kept.iter().rev().cloned().collect()
            }
        }
    }

    fn message(&self, email: Email) -> Result<(Message, Sent), Error> {
        let Email {
            to,
            subject,
            html,
            text,
            reply_to,
            once,
        } = email;
        let to: Mailbox = address(&to)?;
        if subject.chars().any(char::is_control) {
            return Err(Error::internal("an email's subject must be one line"));
        }
        let text = text.unwrap_or_else(|| text::from_html(&html));
        let html = document(html);
        let id = self.message_id(once.as_deref(), &to, &subject)?;
        let mut message = Message::builder()
            .from(self.0.from.clone())
            .to(to.clone())
            .subject(subject.clone())
            .date_now()
            .message_id(Some(id.clone()));
        if let Some(reply_to) = reply_to {
            message = message.reply_to(address(&reply_to)?);
        }
        let message = message.multipart(MultiPart::alternative_plain_html(
            text.clone(),
            html.clone(),
        ))?;
        let sent = Sent {
            to: to.to_string(),
            subject,
            html,
            text,
            message_id: id,
            from: self.0.from.to_string(),
            at: SystemTime::now(),
        };
        Ok((message, sent))
    }

    /// The same for the same key, person and subject, so a job may send two emails.
    fn message_id(&self, key: Option<&str>, to: &Mailbox, subject: &str) -> Result<String, Error> {
        use std::fmt::Write as _;
        let mut hash = Sha256::new();
        match key {
            Some(key) => {
                for part in [key, to.email.as_ref(), subject] {
                    hash.update((part.len() as u64).to_le_bytes());
                    hash.update(part);
                }
            }
            None => {
                let random: [u8; 32] = crate::csrf::random()
                    .ok_or_else(|| Error::internal("no randomness for an email's id"))?;
                hash.update(random);
            }
        }
        let mut id = String::from("<");
        for byte in hash.finalize().iter().take(16) {
            let _ = write!(id, "{byte:02x}");
        }
        let _ = write!(id, "@{}>", self.0.from.email.domain());
        Ok(id)
    }
}

fn address(address: &str) -> Result<Mailbox, Error> {
    // Not the address itself in the error: it goes to the logs.
    address
        .trim()
        .parse()
        .map_err(|_| Error::internal("an email's recipient is not an email address"))
}

fn local_sender() -> Mailbox {
    Mailbox::new(None, lettre::Address::new_dangerous("app", "localhost"))
}

/// The connection to the mail server. Errors never repeat the URL, which holds a password.
fn transport(smtp: &str, url: &str) -> Result<AsyncSmtpTransport<Tokio1Executor>, Error> {
    let wrong = |what: &'static str| Error::internal(what);
    let smtp = smtp.trim();
    let parsed: Uri = smtp.parse().map_err(|_| {
        wrong("COLDFORGE_SMTP_URL is not a URL like smtps://user:password@smtp.example.com (write special characters in the password as %40)")
    })?;
    let host = parsed.host().unwrap_or_default();
    let query = parsed.query().unwrap_or_default();
    let smtp = match (parsed.scheme_str(), query) {
        _ if host.is_empty() => return Err(wrong("COLDFORGE_SMTP_URL has no host")),
        (Some("smtps"), _) => smtp.to_owned(),
        (Some("smtp"), "tls=required") => smtp.to_owned(),
        (Some("smtp"), "") if is_loopback(host) => smtp.to_owned(),
        // STARTTLS, or nothing: passwords and reset links never cross a network in the clear.
        (Some("smtp"), "") => format!("{}?tls=required", smtp.trim_end_matches('?')),
        (Some("smtp"), _) => {
            return Err(wrong(
                "COLDFORGE_SMTP_URL takes no other option than tls=required, which it has anyway",
            ));
        }
        _ => {
            return Err(wrong(
                "COLDFORGE_SMTP_URL must start with smtps:// or smtp://",
            ));
        }
    };
    let mut builder = AsyncSmtpTransport::<Tokio1Executor>::from_url(&smtp)
        .map_err(|_| wrong("COLDFORGE_SMTP_URL cannot be used: check its host and port"))?;
    if parsed.path().len() <= 1
        && let Some(name) = url
            .parse::<Uri>()
            .ok()
            .and_then(|url| url.host().map(str::to_owned))
        && name.parse::<std::net::IpAddr>().is_err()
        && !name.starts_with('[')
    {
        builder = builder.hello_name(ClientId::Domain(name));
    }
    Ok(builder.build())
}

/// Whether nobody on the way can read a link that starts with `url`.
fn is_private_link(url: &str) -> bool {
    url.parse::<Uri>().is_ok_and(|url| {
        url.scheme_str() == Some("https")
            || (url.scheme_str() == Some("http") && url.host().is_some_and(is_loopback))
    })
}

pub(crate) fn is_loopback(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// A whole document around a view that is not one.
fn document(html: String) -> String {
    let start = html.trim_start().as_bytes();
    let whole = |tag: &str| {
        start
            .get(..tag.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(tag.as_bytes()))
    };
    if whole("<!doctype") {
        html
    } else if whole("<html") {
        format!("<!DOCTYPE html>{html}")
    } else {
        format!(
            "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" \
             content=\"width=device-width\"></head><body>{html}</body></html>"
        )
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests: panics are failures.

    use super::*;
    use coldforge_view::{Html, HtmlWriter};

    fn body(html: &'static str) -> View {
        let mut writer = HtmlWriter::new();
        writer.raw(Html::trusted(html).as_str());
        writer.finish()
    }

    fn production(smtp: &str) -> Result<Mailer, Error> {
        Mailer::new(
            Some(smtp),
            Some("App <app@example.com>"),
            Some("https://example.com/"),
            3000,
            true,
            false,
        )
    }

    #[tokio::test]
    async fn a_test_reads_both_versions() {
        let mail = Mailer::for_test();
        let html = "<h1>Hi &amp; hello</h1><p><a href=\"https://a.example/x\">Go</a></p>";
        mail.send(Email::new("Ann <ann@example.com>", "Hi", body(html)))
            .await
            .unwrap();
        let sent = mail.sent();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].to.contains("ann@example.com"));
        assert_eq!(sent[0].text, "Hi & hello\n\nGo (https://a.example/x)");
        assert!(sent[0].html.starts_with("<!DOCTYPE html>"));
        assert!(sent[0].html.contains(html));
    }

    #[tokio::test]
    async fn a_line_break_adds_no_header_and_no_recipient() {
        let mail = Mailer::for_test();
        for (to, subject) in [
            ("ann@example.com\r\nBcc: eve@example.com", "Hi"),
            ("ann@example.com, eve@example.com", "Hi"),
            ("ann@example.com", "Hi\r\nBcc: eve@example.com"),
            ("not an address", "Hi"),
        ] {
            let error = mail
                .send(Email::new(to, subject, body("x")))
                .await
                .unwrap_err();
            assert!(!error.to_string().contains("eve"), "{error}");
        }
        let email = Email::new("ann@example.com", "Hi", body("x")).reply_to("a@b.c\nBcc: d@e.f");
        assert!(mail.send(email).await.is_err());
        assert!(mail.sent().is_empty());
    }

    #[tokio::test]
    async fn the_message_id_is_the_same_for_one_key_person_and_subject() {
        let mail = Mailer::for_test();
        let email = |to: &str, subject: &str| Email::new(to, subject, body("x"));
        for email in [
            email("a@example.com", "Hi").once("job"),
            email("a@example.com", "Hi").once("job"),
            email("b@example.com", "Hi").once("job"),
            email("a@example.com", "Ho").once("job"),
            email("a@example.com", "Hi").once("other"),
            email("a@example.com", "Hi"),
            email("a@example.com", "Hi"),
        ] {
            mail.send(email).await.unwrap();
        }
        let ids: Vec<_> = mail
            .sent()
            .into_iter()
            .map(|sent| sent.message_id)
            .collect();
        assert_eq!(ids[0], ids[1]);
        let different: std::collections::HashSet<_> = ids[1..].iter().collect();
        assert_eq!(different.len(), 6);
    }

    #[tokio::test]
    async fn production_needs_every_setting_and_encryption() {
        for (smtp, from, url, missing) in [
            (
                None,
                Some("a@b.example"),
                Some("https://b.example"),
                "COLDFORGE_SMTP_URL",
            ),
            (
                Some("smtps://m.example"),
                None,
                Some("https://b.example"),
                "from",
            ),
            (Some("smtps://m.example"), Some("a@b.example"), None, "url"),
            (
                Some("smtps://m.example"),
                Some("a@b.example"),
                Some("http://b.example"),
                "https://",
            ),
        ] {
            let error = Mailer::new(smtp, from, url, 3000, true, false).unwrap_err();
            assert!(error.to_string().contains(missing), "{error}");
        }
        for good in [
            "smtps://user:secret@mail.example.com",
            "smtp://user:secret@mail.example.com:587",
            "smtp://mail.example.com?tls=required",
            "smtp://127.0.0.1:2525",
            "smtp://localhost:2525",
        ] {
            assert!(production(good).is_ok(), "{good}");
        }
        for bad in [
            "smtp://user:secret@mail.example.com?tls=opportunistic",
            "smtp://user:secret@mail.example.com?tls=none",
            "http://user:secret@mail.example.com",
            "secret",
            "",
        ] {
            let error = production(bad).unwrap_err().to_string();
            assert!(!error.contains("secret"), "{error}");
        }
        assert!(
            !format!("{:?}", production("smtps://u:secret@m.example").unwrap()).contains("secret")
        );
    }

    #[test]
    fn links_start_with_the_configured_url() {
        struct Reset;
        impl fmt::Display for Reset {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("/reset")
            }
        }
        impl AppRoute for Reset {}
        let mail =
            Mailer::new(None, None, Some("https://example.com/"), 3000, false, false).unwrap();
        assert_eq!(mail.url(Reset), "https://example.com/reset");
        let mail = Mailer::new(None, None, None, 8080, false, false).unwrap();
        assert_eq!(mail.url(Reset), "http://127.0.0.1:8080/reset");
    }

    #[tokio::test]
    async fn nothing_is_sent_under_coldforge_dev() {
        let mail = Mailer::new(Some("smtps://m.example"), None, None, 3000, false, true).unwrap();
        assert!(matches!(mail.0.way, Way::Keep { .. }));
    }
}
