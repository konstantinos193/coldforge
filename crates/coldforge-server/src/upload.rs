//! An upload on its way to the action: read once from the connection, kept in memory while it is
//! small and in a temporary file past that, then read again by the action's `Multipart`.
//!
//! It cannot go straight to the action: the CSRF token may come after the files, and nothing may
//! run before it is checked.

use std::io;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::StatusCode;
use futures_util::StreamExt;
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

use crate::Error;

/// What stays in memory. An upload past it goes to a file.
const IN_MEMORY: usize = 512 * 1024;
/// How much of the file is read at a time.
const CHUNK: usize = 64 * 1024;
/// All text fields of one upload together: they are kept as old input, in memory.
const TEXT_LIMIT: usize = 10 * 1024 * 1024;
/// The longest an upload of the default limit may take, and the pace a larger one must keep: it
/// allows slow mobile connections (about 90 KB/s).
const TIMEOUT: Duration = Duration::from_secs(120);

/// How long an upload of at most `limit` bytes may take to arrive.
pub(crate) fn time_for(limit: usize) -> Duration {
    let share = limit.div_ceil(crate::multipart::UPLOAD_LIMIT).max(1);
    TIMEOUT.saturating_mul(u32::try_from(share).unwrap_or(u32::MAX))
}

/// An upload that arrived whole.
pub(crate) enum Upload {
    Memory(Bytes),
    /// Deleted by the system when it is closed, so nothing is left behind by a crash either.
    Disk(File),
}

/// Read a body of at most `limit` bytes.
pub(crate) async fn receive(body: Body, limit: usize) -> Result<Upload, Error> {
    let too_large = || Error::new(StatusCode::PAYLOAD_TOO_LARGE, "The upload is too large.");
    // Refused before a byte of it is read, when the browser says how large it is.
    if http_body::Body::size_hint(&body).lower() > limit as u64 {
        return Err(too_large());
    }
    let mut stream = body.into_data_stream();
    let mut memory = Vec::new();
    let mut file: Option<File> = None;
    let mut disk = true;
    let mut length = 0_usize;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| {
            tracing::debug!(%error, "an upload stopped before its end");
            Error::new(StatusCode::BAD_REQUEST, "The form could not be read.")
        })?;
        length = length.saturating_add(chunk.len());
        if length > limit {
            return Err(too_large());
        }
        if file.is_none() && disk && length > IN_MEMORY {
            match temporary_file().await {
                Ok(mut created) => {
                    created.write_all(&memory).await.map_err(full)?;
                    memory = Vec::new();
                    file = Some(created);
                }
                // A container without a writable temporary folder: memory, up to the same limit.
                Err(error) => {
                    tracing::warn!(%error, "no temporary file for an upload, so it stays in memory");
                    disk = false;
                }
            }
        }
        match &mut file {
            Some(file) => file.write_all(&chunk).await.map_err(full)?,
            None => memory.extend_from_slice(&chunk),
        }
    }
    let Some(mut file) = file else {
        return Ok(Upload::Memory(memory.into()));
    };
    file.flush().await.map_err(full)?;
    Ok(Upload::Disk(file))
}

async fn temporary_file() -> io::Result<File> {
    let file = tokio::task::spawn_blocking(tempfile::tempfile)
        .await
        .map_err(io::Error::other)??;
    Ok(File::from_std(file))
}

/// The disk is full, or failed: the visitor can only try later.
fn full(error: io::Error) -> Error {
    tracing::error!(%error, "an upload could not be kept on disk");
    Error::new(
        StatusCode::INSUFFICIENT_STORAGE,
        "The upload could not be saved. Try again later.",
    )
}

impl Upload {
    /// The upload from its start, as a request body.
    async fn body(self) -> io::Result<Body> {
        let mut file = match self {
            Self::Memory(bytes) => return Ok(Body::from(bytes)),
            Self::Disk(file) => file,
        };
        file.rewind().await?;
        Ok(Body::from_stream(futures_util::stream::unfold(
            Some(file),
            |file| async {
                let mut file = file?;
                let mut chunk = vec![0; CHUNK];
                match file.read(&mut chunk).await {
                    Ok(0) => None,
                    Ok(read) => {
                        chunk.truncate(read);
                        Some((Ok(Bytes::from(chunk)), Some(file)))
                    }
                    Err(error) => Some((Err(error), None)),
                }
            },
        )))
    }

    /// Every text field (those without a file name) in order, and the whole upload again for the
    /// action.
    pub(crate) async fn text_fields(
        self,
        boundary: String,
    ) -> Result<(Vec<(String, String)>, Body), Error> {
        let (first, again) = match self {
            Self::Memory(bytes) => (Self::Memory(bytes.clone()), Self::Memory(bytes)),
            // Both share one position in the file, so the first is read to its end, and
            // `body` rewinds, before the second starts.
            Self::Disk(file) => {
                let twin = file.try_clone().await.map_err(full)?;
                (Self::Disk(twin), Self::Disk(file))
            }
        };
        let first = first.body().await.map_err(full)?;
        let mut multipart = multer::Multipart::new(first.into_data_stream(), boundary);
        let mut fields = Vec::new();
        let mut length = 0_usize;
        while let Some(mut field) = multipart
            .next_field()
            .await
            .map_err(crate::multipart::read_error)?
        {
            if field.file_name().is_some() {
                continue;
            }
            let Some(name) = field.name().map(str::to_owned) else {
                continue;
            };
            let mut value = Vec::new();
            while let Some(chunk) = field.chunk().await.map_err(crate::multipart::read_error)? {
                length = length.saturating_add(chunk.len());
                if length > TEXT_LIMIT {
                    return Err(Error::new(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "The form is too large.",
                    ));
                }
                value.extend_from_slice(&chunk);
            }
            fields.push((name, String::from_utf8_lossy(&value).into_owned()));
        }
        drop(multipart);
        Ok((fields, again.body().await.map_err(full)?))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    const BOUNDARY: &str = "XX";

    fn form(file: usize) -> Vec<u8> {
        let mut form = Vec::new();
        form.extend_from_slice(
            b"--XX\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nfirst\r\n",
        );
        form.extend_from_slice(
            b"--XX\r\nContent-Disposition: form-data; name=\"f\"; filename=\"x\"\r\n\r\n",
        );
        form.extend((0..file).map(|i| u8::try_from(i % 251).unwrap()));
        form.extend_from_slice(
            b"\r\n--XX\r\nContent-Disposition: form-data; name=\"b\"\r\n\r\nlast\r\n--XX--\r\n",
        );
        form
    }

    /// A body in chunks, without a length known ahead.
    fn chunked(bytes: Vec<u8>) -> Body {
        let chunks: Vec<_> = bytes
            .chunks(10_000)
            .map(|chunk| Ok::<_, io::Error>(Bytes::copy_from_slice(chunk)))
            .collect();
        Body::from_stream(futures_util::stream::iter(chunks))
    }

    #[tokio::test]
    async fn small_uploads_stay_in_memory_and_large_ones_go_to_disk() {
        for (size, on_disk) in [(1_000, false), (3 * IN_MEMORY, true)] {
            let sent = form(size);
            let upload = receive(chunked(sent.clone()), 100 << 20).await.unwrap();
            assert_eq!(matches!(upload, Upload::Disk(_)), on_disk, "{size}");
            let (fields, body) = upload.text_fields(BOUNDARY.to_owned()).await.unwrap();
            assert_eq!(
                fields,
                [("a", "first"), ("b", "last")].map(|(n, v)| (n.to_owned(), v.to_owned()))
            );
            // The action reads the same bytes, whole.
            let again = axum::body::to_bytes(body, usize::MAX).await.unwrap();
            assert!(again == sent, "{size}: {} bytes", again.len());
        }
    }

    #[tokio::test]
    async fn an_upload_past_the_limit_is_refused() {
        let status = |upload: Result<Upload, Error>| upload.err().unwrap().status();
        // Known from its length, and found while reading.
        let sent = form(5_000);
        assert_eq!(status(receive(Body::from(sent.clone()), 100).await), 413);
        assert_eq!(status(receive(chunked(sent), 100).await), 413);
    }

    #[test]
    fn a_larger_limit_gives_more_time() {
        assert_eq!(time_for(1), TIMEOUT);
        assert_eq!(time_for(crate::multipart::UPLOAD_LIMIT), TIMEOUT);
        assert_eq!(time_for(5 * crate::multipart::UPLOAD_LIMIT), TIMEOUT * 5);
    }
}
