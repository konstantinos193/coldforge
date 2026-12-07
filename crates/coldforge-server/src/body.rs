//! `Form<T>`: a form body read into a type, whose failures show the form again.

use axum::body::Bytes;
use axum::extract::{FromRequest, Request};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::de::DeserializeOwned;

use crate::{Error, Invalid};

/// A urlencoded form read into `T`, like Axum's `Form`, for actions and handlers.
///
/// The difference is what happens when the form does not fit `T`: a missing field, or text where
/// `T` wants a number. Axum answers a plain `422`; this answers [`Invalid`], so in an action the
/// page the form came from renders again with an error next to that field and the old input kept.
///
/// ```ignore
/// #[derive(Deserialize)]
/// struct Booking {
///     name: String,
///     nights: u8, // "two" shows "Enter a valid value." next to the field
/// }
///
/// #[action]
/// async fn book(Form(booking): Form<Booking>) -> Result<Redirect> { /* ... */ }
/// ```
///
/// Those messages are generic, and only the first problem is reported. For messages in your own
/// words, and every problem at once, take the fields as `String` and check them yourself.
///
/// On `GET` and `HEAD` it reads the query string instead of the body. Other methods need an
/// `application/x-www-form-urlencoded` body, which is what `<ActionForm>` sends.
#[derive(Clone, Copy, Debug, Default)]
pub struct Form<T>(pub T);

impl<T, S> FromRequest<S> for Form<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request(request: Request, state: &S) -> Result<Self, Response> {
        if request.method() == Method::GET || request.method() == Method::HEAD {
            let query = request.uri().query().unwrap_or_default().to_owned();
            return parse(query.as_bytes())
                .map(Form)
                .map_err(|invalid| Error::from(invalid).into_response());
        }
        if !crate::submit::is_urlencoded(request.headers()) {
            return Err(Error::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "Send this form as application/x-www-form-urlencoded.",
            )
            .into_response());
        }
        let bytes = Bytes::from_request(request, state)
            .await
            .map_err(IntoResponse::into_response)?;
        parse(&bytes)
            .map(Form)
            .map_err(|invalid| Error::from(invalid).into_response())
    }
}

/// What an action's body extractor reads: `T` for `Form<T>`. `#[action(client = ...)]` checks an
/// island's `ServerAction<T>` against it, so the island cannot send another type.
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "`#[action(client = ...)]` needs the action's last argument to be `Form<T>`",
    label = "an island sends a form, so the action must read one"
)]
pub trait ActionInput {
    /// The form's type.
    type Input;
}

impl<T> ActionInput for Form<T> {
    type Input = T;
}

/// Whether two names are the same, at compile time: `#[action(client = ...)]` checks that the
/// island's stub names the action it is attached to.
#[doc(hidden)]
#[must_use]
pub const fn same_name(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Read `bytes` into `T`, or say which field did not fit.
fn parse<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Invalid> {
    let deserializer = serde_urlencoded::Deserializer::new(form_urlencoded::parse(bytes));
    serde_path_to_error::deserialize(deserializer).map_err(|error| {
        let message = error.inner().to_string();
        let path = error.path().to_string();
        tracing::debug!(field = %path, error = %message, "a form did not fit its type");
        describe(&path, &message)
    })
}

/// The [`Invalid`] for a serde error `message` at `path` (`.` for the form itself).
fn describe(path: &str, message: &str) -> Invalid {
    if let Some(field) = message
        .strip_prefix("missing field `")
        .and_then(|rest| rest.split_once('`'))
        .map(|(field, _)| field)
    {
        return Invalid::field(field.to_owned(), "Fill in this field.");
    }
    if message.starts_with("unknown field `") {
        return Invalid::message(
            "The form sent a field this page does not expect. Reload the page and try again.",
        );
    }
    if !path.is_empty() && path != "." {
        return Invalid::field(path.to_owned(), "Enter a valid value.");
    }
    Invalid::message("The form could not be read. Check what you typed and send it again.")
}

#[cfg(test)]
mod tests {
    #[test]
    fn same_name_compares_every_byte() {
        const { assert!(super::same_name("book", "book")) };
        assert!(!super::same_name("book", "books"));
        assert!(!super::same_name("book", "boot"));
        assert!(super::same_name("", ""));
    }

    use super::*;
    use axum::body::Body;
    use axum::http::header;
    use serde::Deserialize;

    #[derive(Debug, Deserialize, PartialEq)]
    struct Booking {
        name: String,
        nights: u8,
        #[serde(default)]
        note: Option<String>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)] // Only its errors are read.
    struct Strict {
        name: String,
    }

    #[test]
    fn a_fitting_form_parses() {
        let booking: Booking = parse(b"name=Ada+L&nights=3").unwrap();
        assert_eq!(
            booking,
            Booking {
                name: "Ada L".to_owned(),
                nights: 3,
                note: None
            }
        );
    }

    #[test]
    fn a_missing_field_is_an_error_on_that_field() {
        let invalid = parse::<Booking>(b"nights=3").unwrap_err();
        assert_eq!(invalid.error("name"), Some("Fill in this field."));
    }

    #[test]
    fn a_value_of_the_wrong_type_is_an_error_on_that_field() {
        let invalid = parse::<Booking>(b"name=Ada&nights=two").unwrap_err();
        assert_eq!(invalid.error("nights"), Some("Enter a valid value."));
        let invalid = parse::<Booking>(b"name=Ada&nights=300").unwrap_err();
        assert_eq!(invalid.error("nights"), Some("Enter a valid value."));
    }

    #[test]
    fn an_unexpected_field_is_a_message_about_the_form() {
        let invalid = parse::<Strict>(b"name=Ada&admin=1").unwrap_err();
        assert_eq!(invalid.field_errors().count(), 0);
        assert!(
            invalid
                .messages()
                .next()
                .unwrap()
                .contains("does not expect")
        );
    }

    async fn extract(request: axum::http::Request<Body>) -> Result<Form<Booking>, Response> {
        Form::<Booking>::from_request(request, &()).await
    }

    #[tokio::test]
    async fn bodies_and_query_strings_are_read() {
        let post = axum::http::Request::post("/")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from("name=Ada&nights=2"))
            .unwrap();
        assert_eq!(extract(post).await.unwrap().0.nights, 2);

        let get = axum::http::Request::get("/?name=Ada&nights=4")
            .body(Body::empty())
            .unwrap();
        assert_eq!(extract(get).await.unwrap().0.nights, 4);
    }

    #[tokio::test]
    async fn failures_answer_invalid_for_the_action_runner() {
        let post = axum::http::Request::post("/")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from("name=Ada"))
            .unwrap();
        let response = extract(post).await.unwrap_err();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let invalid = response.extensions().get::<Invalid>().unwrap();
        assert_eq!(invalid.error("nights"), Some("Fill in this field."));

        let json = axum::http::Request::post("/")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{}"))
            .unwrap();
        let response = extract(json).await.unwrap_err();
        assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
}
