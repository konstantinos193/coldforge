//! The checks behind `#[derive(Validate)]`, the messages they answer with, and the same rules as
//! HTML attributes.
//!
//! The checks run on what the form sent, before it is read into its type: "two" for a number is
//! then one error among the others, instead of the only one the visitor sees.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::marker::PhantomData;
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use axum::extract::{FromRequest, Request};
use axum::response::Response;
use coldforge_view::{Attributes, FieldRules, Rule, Validate};
use serde::de::DeserializeOwned;

use crate::{Form, Invalid};

/// What is wrong with a form, before it is put into words. [`FormMessages`] turns it into yours;
/// its `Display` is the default, in English.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Problem {
    /// Nothing was typed, or the field was not sent at all.
    Required,
    /// Not an email address.
    Email,
    /// Shorter than `min` characters.
    TooShort {
        /// The fewest characters allowed.
        min: usize,
    },
    /// Longer than `max` characters.
    TooLong {
        /// The most characters allowed.
        max: usize,
    },
    /// Not a number between `min` and `max`, or not a whole one where that is asked.
    Range {
        /// The smallest number allowed.
        min: Option<f64>,
        /// The largest number allowed.
        max: Option<f64>,
    },
    /// It does not match the field's pattern.
    Pattern,
    /// It does not fit the field's type.
    Unreadable,
    /// The form sent a field its type refuses (`deny_unknown_fields`).
    UnknownField,
    /// The form as a whole could not be read.
    Malformed,
    /// The words written next to the rule, or returned by a `custom` function.
    Message(Cow<'static, str>),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let characters = |n: usize| if n == 1 { "character" } else { "characters" };
        match self {
            Self::Required => f.write_str("Fill in this field."),
            Self::Email => f.write_str("Enter an email address."),
            Self::TooShort { min } => write!(f, "Use at least {min} {}.", characters(*min)),
            Self::TooLong { max } => write!(f, "Use at most {max} {}.", characters(*max)),
            Self::Range {
                min: Some(min),
                max: Some(max),
            } => write!(f, "Enter a number from {min} to {max}."),
            Self::Range {
                min: Some(min),
                max: None,
            } => write!(f, "Enter {min} or more."),
            Self::Range {
                min: None,
                max: Some(max),
            } => write!(f, "Enter {max} or less."),
            Self::Range { .. } | Self::Pattern | Self::Unreadable => {
                f.write_str("Enter a valid value.")
            }
            Self::UnknownField => f.write_str(
                "The form sent a field this page does not expect. Reload the page and try again.",
            ),
            Self::Malformed => {
                f.write_str("The form could not be read. Check what you typed and send it again.")
            }
            Self::Message(text) => f.write_str(text),
        }
    }
}

type Words = dyn Fn(&str, &Problem) -> Option<String> + Send + Sync;

/// Your own words for what is wrong with a form, in the visitor's language.
///
/// Put it on the request in `app/middleware.rs`, where the language is known:
///
/// ```ignore
/// pub async fn middleware(mut request: Request, next: Next) -> Response {
///     if speaks_greek(request.headers()) {
///         request.extensions_mut().insert(FormMessages::new(|field, problem| match problem {
///             Problem::Required => Some("Συμπληρώστε το πεδίο.".to_owned()),
///             Problem::TooShort { min } => Some(format!("Τουλάχιστον {min} χαρακτήρες.")),
///             _ => None, // the English default
///         }));
///     }
///     next.run(request).await
/// }
/// ```
///
/// The function gets the field's name (empty for the form as a whole) and the problem. A message
/// written next to a rule arrives as [`Problem::Message`], so it can be a key to look up.
#[derive(Clone)]
pub struct FormMessages(Arc<Words>);

impl FormMessages {
    /// Ask `words` for each message; where it answers `None`, the default stays.
    pub fn new(words: impl Fn(&str, &Problem) -> Option<String> + Send + Sync + 'static) -> Self {
        Self(Arc::new(words))
    }
}

impl fmt::Debug for FormMessages {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FormMessages").finish_non_exhaustive()
    }
}

/// `problem` in the app's words, if it has any for it.
pub(crate) fn describe(
    messages: Option<&FormMessages>,
    field: &str,
    problem: Problem,
) -> Cow<'static, str> {
    if let Some(text) = messages.and_then(|messages| (messages.0)(field, &problem)) {
        return Cow::Owned(text);
    }
    match problem {
        Problem::Message(text) => text,
        other => Cow::Owned(other.to_string()),
    }
}

/// The problem with one submitted value, if it has one.
fn problem(field: &FieldRules, value: Option<&str>) -> Option<Problem> {
    let own = |message: &Option<&'static str>, problem: Problem| {
        message.map_or(problem, |text| Problem::Message(Cow::Borrowed(text)))
    };
    let value = value.unwrap_or_default();
    if value.is_empty() {
        if !field.required {
            return None;
        }
        // An explicit `required` says so in its words; otherwise the field's first rule does.
        let (_, message) = field
            .rules
            .iter()
            .find(|(rule, _)| *rule == Rule::Required)
            .or(field.rules.first())?;
        return Some(own(message, Problem::Required));
    }
    field
        .rules
        .iter()
        .find_map(|(rule, message)| broken(rule, value).map(|problem| own(message, problem)))
}

fn broken(rule: &Rule, value: &str) -> Option<Problem> {
    match *rule {
        Rule::Required => value.trim().is_empty().then_some(Problem::Required),
        Rule::Email => (!is_email(value)).then_some(Problem::Email),
        Rule::Length { min, max } => {
            let length = browser_length(value);
            match (min, max) {
                (Some(min), _) if length < min => Some(Problem::TooShort { min }),
                (_, Some(max)) if length > max => Some(Problem::TooLong { max }),
                _ => None,
            }
        }
        Rule::Range { min, max, whole } => {
            let text = value.trim();
            let number = if whole {
                text.parse::<i64>()
                    .ok()
                    .map(|_| ())
                    .and(text.parse::<f64>().ok())
            } else {
                text.parse::<f64>().ok().filter(|number| number.is_finite())
            };
            let fits = number.is_some_and(|number| {
                min.is_none_or(|min| number >= min) && max.is_none_or(|max| number <= max)
            });
            (!fits).then_some(Problem::Range { min, max })
        }
        Rule::Pattern(pattern) => (!matches(pattern, value)).then_some(Problem::Pattern),
    }
}

/// How long the browser says a value is: UTF-16 units, with a line break in a `<textarea>`
/// counted once although it is sent as two characters.
fn browser_length(value: &str) -> usize {
    value.encode_utf16().count() - value.matches("\r\n").count()
}

/// What `<input type="email">` accepts (the HTML standard's definition), and no longer than an
/// address can be. It has no space, line break, comma or bracket, so an accepted value is one
/// address and cannot add a header to an email.
pub(crate) fn is_email(value: &str) -> bool {
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    let label = |label: &str| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    };
    value.len() <= 254
        && !local.is_empty()
        && local
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".!#$%&'*+/=?^_`{|}~-".contains(&byte))
        && domain.split('.').all(label)
}

/// Whether the whole value matches, as the browser's `pattern` does. The patterns are literals
/// in the app's code, each compiled once.
fn matches(pattern: &'static str, value: &str) -> bool {
    static COMPILED: OnceLock<RwLock<HashMap<&'static str, Arc<regex_lite::Regex>>>> =
        OnceLock::new();
    let compiled = COMPILED.get_or_init(RwLock::default);
    let known = compiled
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(pattern)
        .cloned();
    let regex = match known {
        Some(regex) => regex,
        None => {
            // The macro compiled it already, so this cannot fail; if it ever did, nothing passes.
            let Ok(regex) = regex_lite::Regex::new(&format!("^(?:{pattern})$")) else {
                tracing::error!(pattern, "a form's pattern does not compile");
                return false;
            };
            let regex = Arc::new(regex);
            compiled
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(pattern, Arc::clone(&regex));
            regex
        }
    };
    regex.is_match(value)
}

/// Every broken rule among the submitted `pairs`.
fn check(
    rules: &[FieldRules],
    pairs: &[(Cow<'_, str>, Cow<'_, str>)],
    messages: Option<&FormMessages>,
) -> Invalid {
    let mut invalid = Invalid::new();
    for field in rules {
        let mut values = pairs
            .iter()
            .filter(|(name, _)| name == field.name)
            .map(|(_, value)| &**value)
            .peekable();
        let found = if values.peek().is_none() {
            problem(field, None)
        } else {
            values.find_map(|value| problem(field, Some(value)))
        };
        if let Some(problem) = found {
            invalid.add(field.name, describe(messages, field.name, problem));
        }
    }
    invalid
}

/// Read a form and check its rules: what `#[action]` does for a `Form<T>` whose `T` has any.
pub(crate) fn read<T: DeserializeOwned + Validate>(
    bytes: &[u8],
    messages: Option<&FormMessages>,
) -> Result<T, Invalid> {
    let pairs: Vec<_> = form_urlencoded::parse(bytes).collect();
    let mut invalid = check(T::RULES, &pairs, messages);
    match crate::body::parse::<T>(bytes) {
        Ok(form) => {
            let mut custom = Vec::new();
            form.__cf_custom(&mut |field, text| custom.push((field, text)));
            for (field, text) in custom {
                if invalid.error(field).is_none() {
                    invalid.add(field, describe(messages, field, Problem::Message(text)));
                }
            }
            invalid.check().map(|()| form)
        }
        Err((None, problem)) => {
            invalid.add_message(describe(messages, "", problem));
            Err(invalid)
        }
        Err((Some(field), problem)) => {
            if invalid.error(&field).is_none() {
                // "2.5" for a whole number, say: the rule's own message fits better.
                let own = T::RULES
                    .iter()
                    .find(|rules| rules.name == field)
                    .and_then(|rules| rules.rules.iter().find_map(|(_, message)| *message));
                let problem = own.map_or(problem, |text| Problem::Message(Cow::Borrowed(text)));
                let text = describe(messages, &field, problem);
                invalid.add(field, text);
            }
            Err(invalid)
        }
    }
}

/// The attributes the browser checks for the field `name`: `required`, `minlength`, `type`...
pub(crate) fn attributes(rules: &[FieldRules], name: &str, input: bool) -> Attributes {
    let mut out = Attributes::new();
    let Some(field) = rules.iter().find(|field| field.name == name) else {
        return out;
    };
    if field.required {
        out = out.set("required", true);
    }
    for (rule, _) in field.rules {
        match *rule {
            Rule::Required => {}
            Rule::Email if input => out = out.set("type", "email"),
            Rule::Length { min, max } => {
                if let Some(min) = min {
                    out = out.set("minlength", min);
                }
                if let Some(max) = max {
                    out = out.set("maxlength", max);
                }
            }
            Rule::Range { min, max, whole } if input => {
                out = out.set("type", "number");
                if let Some(min) = min {
                    out = out.set("min", min.to_string());
                }
                if let Some(max) = max {
                    out = out.set("max", max.to_string());
                }
                if !whole {
                    out = out.set("step", "any");
                }
            }
            Rule::Pattern(pattern) if input => out = out.set("pattern", pattern),
            Rule::Email | Rule::Range { .. } | Rule::Pattern(_) => {}
        }
    }
    out
}

/// Stands for an action's last argument in generated code. The code asks it for the argument's
/// rules through [`WithRules`] and [`WithoutRules`]: method lookup takes the first when the form
/// has rules, and falls back to the second for every other argument.
#[doc(hidden)]
pub struct Probe<L, M = ()>(PhantomData<fn() -> (L, M)>);

impl<L, M> Probe<L, M> {
    /// A probe for the argument type `L`, extracted by way of `M`.
    #[must_use]
    pub const fn new() -> Self {
        Self(PhantomData)
    }
}

impl<L, M> Default for Probe<L, M> {
    fn default() -> Self {
        Self::new()
    }
}

/// A form with rules: they are checked before the action runs.
#[doc(hidden)]
pub trait WithRules {
    /// The argument.
    type Argument;
    /// Its rules.
    fn __cf_rules(&self) -> &'static [FieldRules];
    /// Read it from the request, and check it.
    fn __cf_extract<S: Send + Sync>(
        &self,
        request: Request,
        state: &S,
    ) -> impl Future<Output = Result<Self::Argument, Response>> + Send;
}

impl<T, M> WithRules for Probe<Form<T>, M>
where
    T: DeserializeOwned + Validate,
{
    type Argument = Form<T>;

    fn __cf_rules(&self) -> &'static [FieldRules] {
        T::RULES
    }

    fn __cf_extract<S: Send + Sync>(
        &self,
        request: Request,
        state: &S,
    ) -> impl Future<Output = Result<Form<T>, Response>> + Send {
        crate::body::extract(request, state, read::<T>)
    }
}

/// Every other argument: extracted as it is.
#[doc(hidden)]
pub trait WithoutRules<L, M> {
    /// None.
    fn __cf_rules(&self) -> &'static [FieldRules] {
        &[]
    }
    /// Extract it from the request.
    fn __cf_extract<S: Send + Sync>(
        &self,
        request: Request,
        state: &S,
    ) -> impl Future<Output = Result<L, L::Rejection>> + Send
    where
        L: FromRequest<S, M>,
    {
        L::from_request(request, state)
    }
}

impl<L, M> WithoutRules<L, M> for &Probe<L, M> {}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[derive(serde::Deserialize, Debug, PartialEq)]
    struct SignUp {
        email: String,
        password: String,
        nights: u8,
        code: Option<String>,
    }

    impl Validate for SignUp {
        const RULES: &'static [FieldRules] = &[
            FieldRules {
                name: "email",
                required: true,
                rules: &[(Rule::Required, None), (Rule::Email, None)],
            },
            FieldRules {
                name: "password",
                required: true,
                rules: &[(
                    Rule::Length {
                        min: Some(12),
                        max: None,
                    },
                    Some("Use at least 12 characters"),
                )],
            },
            FieldRules {
                name: "nights",
                required: true,
                rules: &[(
                    Rule::Range {
                        min: Some(1.0),
                        max: Some(14.0),
                        whole: true,
                    },
                    None,
                )],
            },
            FieldRules {
                name: "code",
                required: false,
                rules: &[(Rule::Pattern("[A-Z]{2}|[0-9]{4}"), None)],
            },
        ];

        fn __cf_custom(&self, report: &mut dyn FnMut(&'static str, Cow<'static, str>)) {
            if self.email.starts_with("admin@") {
                report("email", "That address is taken".into());
            }
        }
    }

    fn errors(form: &str) -> Vec<(String, String)> {
        read::<SignUp>(form.as_bytes(), None)
            .err()
            .map(|invalid| {
                invalid
                    .field_errors()
                    .map(|(field, text)| (field.to_owned(), text.to_owned()))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn every_problem_is_reported_at_once() {
        let expected = [
            ("email", "Enter an email address."),
            ("password", "Use at least 12 characters"),
            ("nights", "Enter a number from 1 to 14."),
            ("code", "Enter a valid value."),
        ]
        .map(|(field, text)| (field.to_owned(), text.to_owned()));
        assert_eq!(
            errors("email=nobody&password=short&nights=two&code=a1"),
            expected
        );
        // Nothing sent at all: the optional field is fine.
        let missing = errors("");
        assert_eq!(missing.len(), 3);
        assert_eq!(missing[0].1, "Fill in this field.");
        assert_eq!(missing[1].1, "Use at least 12 characters");
    }

    #[test]
    fn a_good_form_passes_and_custom_checks_run_on_it() {
        let good = "email=a%40b.example&password=correct+horse+battery&nights=14&code=";
        assert_eq!(errors(good), []);
        assert_eq!(
            errors(&good.replace("a%40", "admin%40")),
            [("email".to_owned(), "That address is taken".to_owned())]
        );
    }

    #[test]
    fn a_pattern_matches_the_whole_value() {
        for (value, fits) in [
            ("AB", true),
            ("1234", true),
            ("AB1234", false),
            ("xAB", false),
        ] {
            assert_eq!(matches("[A-Z]{2}|[0-9]{4}", value), fits, "{value}");
        }
        // `$` alone would let a trailing line break through in some engines.
        assert!(!matches("[A-Z]{2}", "AB\n"));
    }

    #[test]
    fn numbers_are_whole_unless_the_bounds_have_decimals() {
        let range = |whole| Rule::Range {
            min: Some(0.0),
            max: Some(10.0),
            whole,
        };
        for (value, whole, decimal) in [
            ("3", true, true),
            ("2.5", false, true),
            ("-1", false, false),
            ("NaN", false, false),
            ("inf", false, false),
            ("99999999999999999999", false, false),
            ("", false, false),
        ] {
            assert_eq!(broken(&range(true), value).is_none(), whole, "{value}");
            assert_eq!(broken(&range(false), value).is_none(), decimal, "{value}");
        }
    }

    #[test]
    fn lengths_count_as_the_browser_counts() {
        assert_eq!(browser_length("a\r\nb"), 3);
        assert_eq!(browser_length("\u{1F600}"), 2);
        assert_eq!(browser_length("καλημέρα"), 8);
    }

    #[test]
    fn an_email_is_one_address_and_nothing_else() {
        for good in [
            "a@b",
            "first.last+tag@mail.example.com",
            "o'neil@example.org",
        ] {
            assert!(is_email(good), "{good}");
        }
        let long = format!("{}@example.com", "a".repeat(250));
        for bad in [
            "",
            "a",
            "@b",
            "a@",
            "a@b@c",
            "a b@c.d",
            "a@b..c",
            "a@-b.c",
            "a@b.c\r\nBcc: x@y.z",
            "a@b.c,d@e.f",
            "<a@b.c>",
            &long,
        ] {
            assert!(!is_email(bad), "{bad:?}");
        }
    }

    #[test]
    fn messages_can_be_replaced_one_by_one() {
        let greek = FormMessages::new(|field, problem| match problem {
            Problem::Email => Some(format!("{field}: Γράψτε ένα email.")),
            Problem::Message(key) if key.starts_with("Use at least") => {
                Some("Τουλάχιστον 12 χαρακτήρες.".to_owned())
            }
            _ => None,
        });
        let invalid = read::<SignUp>(b"email=x&password=y&nights=0", Some(&greek)).unwrap_err();
        assert_eq!(invalid.error("email"), Some("email: Γράψτε ένα email."));
        assert_eq!(
            invalid.error("password"),
            Some("Τουλάχιστον 12 χαρακτήρες.")
        );
        assert_eq!(
            invalid.error("nights"),
            Some("Enter a number from 1 to 14.")
        );
    }

    #[test]
    fn the_browser_gets_the_same_rules() {
        use coldforge_view::{HtmlWriter, SpreadAttributes};
        let html = |name, input| {
            let mut out = HtmlWriter::new();
            attributes(SignUp::RULES, name, input).render_attributes(&mut out);
            out.finish().into_html()
        };
        assert_eq!(html("email", true), r#" required type="email""#);
        assert_eq!(html("password", true), r#" minlength="12" required"#);
        assert_eq!(
            html("nights", true),
            r#" max="14" min="1" required type="number""#
        );
        assert_eq!(html("nights", false), " required");
        assert_eq!(html("code", true), r#" pattern="[A-Z]{2}|[0-9]{4}""#);
        assert_eq!(html("other", true), "");
    }
}
