//! URL building for the generated `Route` enum.
//!
//! Parameter values are percent-encoded so `Route::Docs { slug: vec!["a b".into()] }` becomes
//! `/docs/a%20b`, which Axum's `Path` decodes back to `a b`.

use std::fmt::{self, Write};

/// Write `value` as one percent-encoded path segment.
///
/// # Errors
///
/// Only if the formatter fails.
pub fn write_segment(f: &mut fmt::Formatter<'_>, value: &dyn fmt::Display) -> fmt::Result {
    write!(Encoder(f), "{value}")
}

/// Write each value as `/segment`, percent-encoded. Used for catch-all routes.
///
/// # Errors
///
/// Only if the formatter fails.
pub fn write_segments<T: fmt::Display>(f: &mut fmt::Formatter<'_>, values: &[T]) -> fmt::Result {
    for value in values {
        f.write_char('/')?;
        write_segment(f, value)?;
    }
    Ok(())
}

struct Encoder<'a, 'b>(&'a mut fmt::Formatter<'b>);

impl fmt::Write for Encoder<'_, '_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for byte in s.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
                self.0.write_char(char::from(byte))?;
            } else {
                write!(self.0, "%{byte:02X}")?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct One<'a>(&'a str);
    impl fmt::Display for One<'_> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write_segment(f, &self.0)
        }
    }

    struct Many<'a>(&'a [&'a str]);
    impl fmt::Display for Many<'_> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write_segments(f, self.0)
        }
    }

    #[test]
    fn encodes_reserved_and_unicode() {
        assert_eq!(One("a b/c?d#e").to_string(), "a%20b%2Fc%3Fd%23e");
        assert_eq!(
            One("δωμάτιο").to_string(),
            "%CE%B4%CF%89%CE%BC%CE%AC%CF%84%CE%B9%CE%BF"
        );
        assert_eq!(One("plain-ok_1.2~").to_string(), "plain-ok_1.2~");
    }

    #[test]
    fn joins_catch_all_segments() {
        assert_eq!(
            Many(&["guide", "intro page"]).to_string(),
            "/guide/intro%20page"
        );
        assert_eq!(Many(&[]).to_string(), "");
    }
}
