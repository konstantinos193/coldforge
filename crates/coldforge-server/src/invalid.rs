//! Validation errors from actions, and what the page sees of them.

use std::borrow::Cow;
use std::convert::Infallible;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use coldforge_view::Attributes;

use crate::Action;

/// The form was not valid: field errors, and messages about the form as a whole.
///
/// Return it from an action (directly, or with `?` through [`Error`](crate::Error)) and the page
/// the form came from renders again with status `422` (after a redirect to it, so the address bar
/// shows the page; the post waits in the session), showing the errors next to the fields and
/// the old input in them. The page reads both with [`FormState`].
///
/// ```ignore
/// #[action]
/// async fn sign(Form(entry): Form<Entry>) -> Result<Redirect> {
///     let mut invalid = Invalid::new();
///     if entry.name.trim().is_empty() {
///         invalid.add("name", "Write your name");
///     }
///     invalid.check()?;
///     // ... save it
///     Ok(Redirect::back())
/// }
/// ```
///
/// Outside a form post (a script calling the action), it answers `422` with one error per line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[must_use = "an `Invalid` does nothing until it is returned, or checked with `check()?`"]
pub struct Invalid {
    fields: Vec<(Cow<'static, str>, Cow<'static, str>)>,
    messages: Vec<Cow<'static, str>>,
}

impl Invalid {
    /// No errors yet. Add them with [`add`](Invalid::add), then [`check`](Invalid::check).
    pub fn new() -> Self {
        Self::default()
    }

    /// One error on the field `name`.
    pub fn field(
        name: impl Into<Cow<'static, str>>,
        message: impl Into<Cow<'static, str>>,
    ) -> Self {
        let mut invalid = Self::new();
        invalid.add(name, message);
        invalid
    }

    /// One error about the form as a whole, not a single field ("Those dates are taken").
    pub fn message(message: impl Into<Cow<'static, str>>) -> Self {
        let mut invalid = Self::new();
        invalid.add_message(message);
        invalid
    }

    /// Add an error on the field `name`. A field can have several; the page shows the first.
    pub fn add(
        &mut self,
        name: impl Into<Cow<'static, str>>,
        message: impl Into<Cow<'static, str>>,
    ) -> &mut Self {
        self.fields.push((name.into(), message.into()));
        self
    }

    /// Add an error about the form as a whole.
    pub fn add_message(&mut self, message: impl Into<Cow<'static, str>>) -> &mut Self {
        self.messages.push(message.into());
        self
    }

    /// Whether no error was added.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty() && self.messages.is_empty()
    }

    /// `Ok(())` when no error was added, so `invalid.check()?` stops the action otherwise.
    ///
    /// # Errors
    ///
    /// Returns `self` when it holds any error.
    pub fn check(self) -> Result<(), Self> {
        if self.is_empty() { Ok(()) } else { Err(self) }
    }

    /// The first error on the field `name`.
    #[must_use]
    pub fn error(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(field, _)| field == name)
            .map(|(_, message)| &**message)
    }

    /// Every error on a field, as `(field, message)`, in the order they were added.
    pub fn field_errors(&self) -> impl Iterator<Item = (&str, &str)> {
        self.fields
            .iter()
            .map(|(field, message)| (&**field, &**message))
    }

    /// Every error about the form as a whole, in the order they were added.
    pub fn messages(&self) -> impl Iterator<Item = &str> {
        self.messages.iter().map(|message| &**message)
    }
}

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        let mut line = |f: &mut fmt::Formatter<'_>, text: fmt::Arguments<'_>| {
            let separator = if first { "" } else { "\n" };
            first = false;
            write!(f, "{separator}{text}")
        };
        for message in self.messages() {
            line(f, format_args!("{message}"))?;
        }
        for (field, message) in self.field_errors() {
            line(f, format_args!("{field}: {message}"))?;
        }
        Ok(())
    }
}

impl IntoResponse for Invalid {
    fn into_response(self) -> Response {
        let body = self.to_string();
        let mut response = (StatusCode::UNPROCESSABLE_ENTITY, body).into_response();
        // The action runner looks for this to render the form's page again.
        response.extensions_mut().insert(self);
        response
    }
}

/// What the page that renders again after a failed post gets: which action failed, what was sent
/// and what was wrong.
#[derive(Debug)]
pub(crate) struct Submission {
    pub(crate) action: Cow<'static, str>,
    pub(crate) old: Vec<(String, String)>,
    pub(crate) invalid: Invalid,
}

impl Submission {
    /// A failed post of `action`. Fields that hold a secret (see [`is_secret`]) are left out of
    /// the old input, so a password is never kept in a session, on a page or in a log.
    pub(crate) fn new(
        action: &'static str,
        mut old: Vec<(String, String)>,
        invalid: Invalid,
    ) -> Self {
        old.retain(|(name, _)| !is_secret(name));
        Self {
            action: Cow::Borrowed(action),
            old,
            invalid,
        }
    }
}

/// Whether a field called `name` holds something that must be typed again rather than sent
/// back: a password, a one-time code or a card's security code.
///
/// Decided by the name, since the server never sees an input's `type`. Letter case and
/// separators do not matter: `new_password`, `newPassword` and `Password-2` all count.
pub(crate) fn is_secret(name: &str) -> bool {
    /// Secret wherever they appear in the name.
    const ANYWHERE: [&str; 5] = ["password", "passwd", "passphrase", "passcode", "secret"];
    /// Secret as a whole word only: `pin` is, `shipping` is not.
    const WORDS: [&str; 6] = ["pwd", "pass", "pin", "otp", "cvc", "cvv"];
    let mut squeezed = String::with_capacity(name.len());
    let mut words = vec![String::new()];
    let mut after_lower = false;
    for c in name.chars() {
        if !c.is_alphanumeric() {
            words.push(String::new());
            after_lower = false;
            continue;
        }
        if c.is_uppercase() && after_lower {
            words.push(String::new());
        }
        after_lower = c.is_lowercase();
        for lower in c.to_lowercase() {
            squeezed.push(lower);
            if let Some(word) = words.last_mut() {
                word.push(lower);
            }
        }
    }
    ANYWHERE.iter().any(|part| squeezed.contains(part))
        || words
            .iter()
            .any(|word| WORDS.contains(&word.trim_end_matches(|c: char| c.is_ascii_digit())))
}

/// The session key a failed post waits under, between the action's redirect and its page.
pub(crate) const SUBMISSION_KEY: &str = "_cf_submission";

/// A [`Submission`] as the session keeps it, with the page it belongs to.
#[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq, Eq)]
pub(crate) struct Flashed {
    pub(crate) page: String,
    pub(crate) action: String,
    pub(crate) old: Vec<(String, String)>,
    pub(crate) fields: Vec<(String, String)>,
    pub(crate) messages: Vec<String>,
}

impl Flashed {
    pub(crate) fn new(page: &str, submission: &Submission) -> Self {
        Self {
            page: page.to_owned(),
            action: submission.action.clone().into_owned(),
            old: submission.old.clone(),
            fields: submission
                .invalid
                .fields
                .iter()
                .map(|(field, message)| (field.to_string(), message.to_string()))
                .collect(),
            messages: submission.invalid.messages().map(str::to_owned).collect(),
        }
    }

    pub(crate) fn into_submission(self) -> Submission {
        Submission {
            action: Cow::Owned(self.action),
            old: self.old,
            invalid: Invalid {
                fields: self
                    .fields
                    .into_iter()
                    .map(|(field, message)| (Cow::Owned(field), Cow::Owned(message)))
                    .collect(),
                messages: self.messages.into_iter().map(Cow::Owned).collect(),
            },
        }
    }
}

/// The state of `A`'s form on this page: the errors and old input after a failed post, or nothing.
///
/// Take it as a page or layout argument, next to the form:
///
/// ```ignore
/// #[page]
/// async fn page(form: FormState<sign>) -> View {
///     view! {
///         <ActionForm action={sign}>
///             <input name="name" value={form.old("name")} />
///             {form.error("name").map(|error| view! { <p class="error">{error}</p> })}
///             <button>"Sign"</button>
///         </ActionForm>
///     }
/// }
/// ```
///
/// It is typed by the action, so two forms on one page never show each other's errors.
pub struct FormState<A> {
    submission: Option<Arc<Submission>>,
    action: PhantomData<fn() -> A>,
}

impl<A: Action> FormState<A> {
    /// What was sent in the field `name`, to put back in it. `None` before any post, so
    /// `value={form.old("name")}` leaves the attribute out.
    ///
    /// Always `None` for a field whose name says it is a secret (`password`, `new_password`,
    /// `pin`, `otp`...): those are never kept, so the visitor types them again.
    #[must_use]
    pub fn old(&self, name: &str) -> Option<&str> {
        self.submission
            .as_ref()?
            .old
            .iter()
            .find_map(|(field, value)| (field == name).then_some(value.as_str()))
    }

    /// The first error on the field `name`.
    #[must_use]
    pub fn error(&self, name: &str) -> Option<&str> {
        self.submission.as_ref()?.invalid.error(name)
    }

    /// Everything an `<input>` for the field `name` needs: its `name`, what was typed, the rules
    /// of the form's `#[derive(Validate)]` for the browser to check (`required`, `minlength`,
    /// `min`, `type="email"`...) and `aria-invalid` when it has an error.
    ///
    /// ```ignore
    /// <label>"Email " <input {..form.input("email")} /></label>
    /// {form.error("email").map(|error| view! { <p class="error">{error}</p> })}
    /// ```
    ///
    /// Other attributes go next to it as usual. An attribute given twice counts once, the first
    /// time: write `<input type="tel" {..form.input("phone")} />` to choose the type yourself.
    pub fn input(&self, name: &str) -> Attributes {
        self.attributes(name, true).set("value", self.old(name))
    }

    /// The same for a `<select>` or a `<textarea>`, whose value is not an attribute: `name`, the
    /// rules that work there and `aria-invalid`.
    ///
    /// ```ignore
    /// <textarea {..form.control("note")}>{form.old("note")}</textarea>
    /// ```
    pub fn control(&self, name: &str) -> Attributes {
        self.attributes(name, false)
    }

    fn attributes(&self, name: &str, input: bool) -> Attributes {
        crate::validate::attributes(A::rules(), name, input)
            .set("name", name)
            .set("aria-invalid", self.error(name).map(|_| "true"))
    }

    /// The first error about the form as a whole.
    #[must_use]
    pub fn message(&self) -> Option<&str> {
        self.submission.as_ref()?.invalid.messages().next()
    }

    /// Every error, when the last post of this form failed.
    #[must_use]
    pub fn invalid(&self) -> Option<&Invalid> {
        self.submission
            .as_ref()
            .map(|submission| &submission.invalid)
    }

    /// Whether this page is showing this form again because its post failed.
    #[must_use]
    pub fn is_invalid(&self) -> bool {
        self.submission.is_some()
    }
}

impl<A> fmt::Debug for FormState<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FormState")
            .field("submission", &self.submission)
            .finish()
    }
}

impl<A: Action, S: Send + Sync> FromRequestParts<S> for FormState<A> {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Infallible> {
        let submission = parts
            .extensions
            .get::<Arc<Submission>>()
            .filter(|submission| submission.action == A::NAME)
            .cloned();
        Ok(Self {
            submission,
            action: PhantomData,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy)]
    struct Sign;
    impl Action for Sign {
        const NAME: &'static str = "sign";
        const PATH: &'static str = "/_cf/action/1";
    }

    #[derive(Clone, Copy)]
    struct Clear;
    impl Action for Clear {
        const NAME: &'static str = "clear";
        const PATH: &'static str = "/_cf/action/2";
    }

    #[test]
    fn check_passes_only_when_empty() {
        assert_eq!(Invalid::new().check(), Ok(()));
        let invalid = Invalid::field("name", "Write your name");
        assert_eq!(invalid.clone().check(), Err(invalid));
        assert!(Invalid::message("Full").check().is_err());
    }

    #[test]
    fn first_error_per_field_and_text_body() {
        let mut invalid = Invalid::message("Try again");
        invalid
            .add("name", "Too short")
            .add("name", "Not a name")
            .add("email", "Missing");
        assert_eq!(invalid.error("name"), Some("Too short"));
        assert_eq!(invalid.error("phone"), None);
        assert_eq!(
            invalid.to_string(),
            "Try again\nname: Too short\nname: Not a name\nemail: Missing"
        );
        let response = invalid.clone().into_response();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(response.extensions().get::<Invalid>(), Some(&invalid));
    }

    #[test]
    fn secrets_are_known_by_name() {
        for name in [
            "password",
            "Password",
            "new_password",
            "newPassword",
            "password-2",
            "user[password]",
            "pass_word",
            "client_secret",
            "link_secret",
            "pin",
            "cardPin",
            "otp",
            "otp1",
            "cvc",
            "db-pwd",
        ] {
            assert!(is_secret(name), "{name}");
        }
        for name in [
            "name",
            "email",
            "shipping",
            "pinned",
            "opinion",
            "compass",
            "passenger",
            "passport",
            "spin",
            "",
        ] {
            assert!(!is_secret(name), "{name}");
        }
    }

    #[test]
    fn a_submission_never_keeps_a_secret() {
        let old = vec![
            ("email".to_owned(), "ada@example.com".to_owned()),
            ("password".to_owned(), "correct horse".to_owned()),
        ];
        let submission = Submission::new("sign", old, Invalid::message("No"));
        assert_eq!(
            submission.old,
            [("email".to_owned(), "ada@example.com".to_owned())]
        );
    }

    async fn state<A: Action>(submission: Option<Submission>) -> FormState<A> {
        let mut request = axum::http::Request::new(());
        if let Some(submission) = submission {
            request.extensions_mut().insert(Arc::new(submission));
        }
        let (mut parts, ()) = request.into_parts();
        let Ok(state) = FormState::<A>::from_request_parts(&mut parts, &()).await;
        state
    }

    #[tokio::test]
    async fn form_state_belongs_to_one_action() {
        let submission = || Submission {
            action: "sign".into(),
            old: vec![("name".into(), "<Ada>".into())],
            invalid: Invalid::field("name", "Taken"),
        };
        let sign = state::<Sign>(Some(submission())).await;
        assert!(sign.is_invalid());
        assert_eq!(sign.old("name"), Some("<Ada>"));
        assert_eq!(sign.old("email"), None);
        assert_eq!(sign.error("name"), Some("Taken"));
        assert_eq!(sign.message(), None);

        let clear = state::<Clear>(Some(submission())).await;
        assert!(!clear.is_invalid());
        assert_eq!(clear.old("name"), None);

        let fresh = state::<Sign>(None).await;
        assert!(!fresh.is_invalid());
        assert_eq!(fresh.error("name"), None);
    }
}
