//! `Multipart`: the fields and files of an upload form, for actions.

use axum::extract::{FromRequest, Request};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use crate::Error;

/// One field of an upload: a file or a text input. Read it with `bytes()`, `text()` or chunk by
/// chunk with `chunk()`; `name()`, `file_name()` and `content_type()` describe it.
pub use multer::Field;

/// The largest upload an action takes by default: 10 MiB, all fields together.
///
/// Set `max_upload_bytes` under `[server]` in `coldforge.toml`, or `COLDFORGE_MAX_UPLOAD_BYTES`,
/// to change it.
pub const UPLOAD_LIMIT: usize = 10 * 1024 * 1024;

/// The upload limit `serve()` configured, as a request extension.
#[derive(Clone, Copy, Debug)]
pub(crate) struct UploadLimit(pub(crate) usize);

/// The largest upload this request may send: the configured limit, else [`UPLOAD_LIMIT`].
pub(crate) fn upload_limit(extensions: &axum::http::Extensions) -> usize {
    extensions
        .get::<UploadLimit>()
        .map_or(UPLOAD_LIMIT, |limit| limit.0)
}

/// The fields of a `multipart/form-data` post, as an `<ActionForm files={true}>` sends it.
///
/// ```ignore
/// #[action]
/// async fn upload(mut form: Multipart) -> Result<Redirect> {
///     let mut caption = String::new();
///     while let Some(field) = form.next_field().await? {
///         // Copy the name out: reading the contents consumes the field.
///         let name = field.name().unwrap_or_default().to_owned();
///         match name.as_str() {
///             "caption" => caption = field.text().await?,
///             "photo" => {
///                 let file = field.file_name().unwrap_or_default().to_owned();
///                 save(&file, field.bytes().await?).await?;
///             }
///             _ => {}
///         }
///     }
///     Ok(Redirect::back())
/// }
/// ```
///
/// Coldforge's own fields (the CSRF token and the form's page) are skipped, so the action sees
/// only what the form's inputs sent. An upload may be at most [`UPLOAD_LIMIT`] bytes (10 MiB)
/// unless `max_upload_bytes` in `coldforge.toml` says otherwise; a larger one is refused with
/// `413` before the action runs. One action can have its own limit, higher or lower:
/// `#[action(upload = "50MB")]`. A large upload waits in a temporary file, not in memory, and
/// `chunk()` reads it piece by piece.
///
/// Fields arrive in the order of the form. Text fields are kept as old input, so an action that
/// answers [`Invalid`](crate::Invalid) shows the form again with them filled in; file inputs never
/// keep their file, as in any browser.
pub struct Multipart {
    inner: multer::Multipart<'static>,
}

impl std::fmt::Debug for Multipart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Multipart").finish_non_exhaustive()
    }
}

impl Multipart {
    /// The next field of the form, or `None` after the last.
    ///
    /// # Errors
    ///
    /// Fails with `400` when the body is not well-formed, and `413` past the upload limit.
    pub async fn next_field(&mut self) -> Result<Option<Field<'static>>, Error> {
        loop {
            let field = self.inner.next_field().await.map_err(read_error)?;
            match field {
                Some(field)
                    if field
                        .name()
                        .is_some_and(|name| name.starts_with(crate::submit::RESERVED_PREFIX)) => {}
                other => return Ok(other),
            }
        }
    }
}

impl<S: Send + Sync> FromRequest<S> for Multipart {
    type Rejection = Response;

    async fn from_request(request: Request, _: &S) -> Result<Self, Response> {
        let boundary = request
            .headers()
            .get(axum::http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| multer::parse_boundary(value).ok())
            .ok_or_else(|| {
                Error::new(
                    StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    "Send this form as multipart/form-data: give its ActionForm files={true}.",
                )
                .into_response()
            })?;
        let limit = upload_limit(request.extensions()) as u64;
        let constraints =
            multer::Constraints::new().size_limit(multer::SizeLimit::new().whole_stream(limit));
        let stream = request.into_body().into_data_stream();
        Ok(Self {
            inner: multer::Multipart::with_constraints(stream, boundary, constraints),
        })
    }
}

/// The error for a body that could not be read: too large, or not well-formed.
pub(crate) fn read_error(error: multer::Error) -> Error {
    match error {
        multer::Error::StreamSizeExceeded { .. } | multer::Error::FieldSizeExceeded { .. } => {
            Error::new(StatusCode::PAYLOAD_TOO_LARGE, "The upload is too large.")
        }
        _ => Error::new(StatusCode::BAD_REQUEST, "The form could not be read."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::header;

    const BOUNDARY: &str = "XyZ";

    /// A multipart body with `fields`: `(name, file name, value)`.
    pub(crate) fn body(fields: &[(&str, Option<&str>, &str)]) -> String {
        let mut body = String::new();
        for (name, file, value) in fields {
            body.push_str(&format!("--{BOUNDARY}\r\n"));
            match file {
                Some(file) => body.push_str(&format!(
                    "Content-Disposition: form-data; name=\"{name}\"; filename=\"{file}\"\r\n\
                     Content-Type: text/plain\r\n\r\n"
                )),
                None => body.push_str(&format!(
                    "Content-Disposition: form-data; name=\"{name}\"\r\n\r\n"
                )),
            }
            body.push_str(value);
            body.push_str("\r\n");
        }
        body.push_str(&format!("--{BOUNDARY}--\r\n"));
        body
    }

    fn request(body: impl Into<Body>) -> axum::http::Request<Body> {
        axum::http::Request::post("/")
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={BOUNDARY}"),
            )
            .body(body.into())
            .unwrap()
    }

    #[tokio::test]
    async fn reads_fields_in_order_and_skips_coldforges_own() {
        let body = body(&[
            ("_cf_csrf", None, "token"),
            ("_cf_page", None, "/photos"),
            ("caption", None, "A cat"),
            ("photo", Some("cat.txt"), "meow"),
        ]);
        let mut form = Multipart::from_request(request(body), &()).await.unwrap();
        let caption = form.next_field().await.unwrap().unwrap();
        assert_eq!(caption.name(), Some("caption"));
        assert_eq!(caption.text().await.unwrap(), "A cat");
        let photo = form.next_field().await.unwrap().unwrap();
        assert_eq!(photo.file_name(), Some("cat.txt"));
        assert_eq!(&photo.bytes().await.unwrap()[..], b"meow");
        assert!(form.next_field().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn refuses_other_bodies_and_uploads_over_the_limit() {
        let json = axum::http::Request::post("/")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{}"))
            .unwrap();
        let response = Multipart::from_request(json, &()).await.unwrap_err();
        assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

        let big = body(&[("photo", Some("big.bin"), &"x".repeat(UPLOAD_LIMIT + 1))]);
        let mut form = Multipart::from_request(request(big), &()).await.unwrap();
        let error = loop {
            match form.next_field().await {
                Ok(Some(field)) => {
                    if let Err(error) = field.bytes().await {
                        break read_error(error);
                    }
                }
                Ok(None) => panic!("an upload over the limit was read"),
                Err(error) => break error,
            }
        };
        assert_eq!(error.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[tokio::test]
    async fn a_configured_limit_replaces_the_default() {
        let upload = body(&[("photo", Some("small.bin"), &"x".repeat(64))]);
        let mut small = request(upload.clone());
        small.extensions_mut().insert(UploadLimit(32));
        let mut form = Multipart::from_request(small, &()).await.unwrap();
        let error = loop {
            match form.next_field().await {
                Ok(Some(field)) => {
                    if let Err(error) = field.bytes().await {
                        break read_error(error);
                    }
                }
                Ok(None) => panic!("an upload over the configured limit was read"),
                Err(error) => break error,
            }
        };
        assert_eq!(error.status(), StatusCode::PAYLOAD_TOO_LARGE);

        let mut large = request(upload);
        large.extensions_mut().insert(UploadLimit(1024));
        let mut form = Multipart::from_request(large, &()).await.unwrap();
        let photo = form.next_field().await.unwrap().unwrap();
        assert_eq!(photo.bytes().await.unwrap().len(), 64);
        assert_eq!(upload_limit(&axum::http::Extensions::new()), UPLOAD_LIMIT);
    }
}
