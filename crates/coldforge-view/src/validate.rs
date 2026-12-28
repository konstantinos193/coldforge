//! The rules a form states about itself: what `#[derive(Validate)]` writes, and what the server's
//! checks and the browser's attributes are both read from.
//!
//! This crate holds the data only, since an `islands/` crate may define a form too. The checks
//! are in `coldforge-server`.

use std::borrow::Cow;

/// A form that states its rules once, on its fields. Derive it:
///
/// ```ignore
/// #[derive(Deserialize, Validate)]
/// struct SignUp {
///     #[validate(required, email)]
///     email: String,
///     #[validate(length(min = 12), message = "Use at least 12 characters")]
///     password: String,
///     #[validate(range(min = 1, max = 14))]
///     nights: u8,
///     #[validate(pattern = "[A-Z]{2}[0-9]{4}")]
///     code: Option<String>,
///     #[validate(custom = not_reserved)]
///     username: String,
/// }
///
/// fn not_reserved(name: &String) -> Result<(), &'static str> {
///     if name == "admin" { Err("That name is taken") } else { Ok(()) }
/// }
/// ```
///
/// An `#[action]` that takes `Form<SignUp>` checks every rule before it runs, and answers with
/// all the problems at once. `FormState::input` puts the same rules on the `<input>`, so the
/// browser checks first.
///
/// - `required`: not empty, and not only spaces.
/// - `email`: an address as `<input type="email">` accepts it.
/// - `length(min = .., max = ..)`: characters, counted as the browser counts them.
/// - `range(min = .., max = ..)`: a number. Whole bounds mean a whole number; write `0.0` to
///   accept decimals.
/// - `pattern = ".."`: a regular expression the whole value must match, checked when the app
///   compiles. No look-around or back-references, so no input can make it slow.
/// - `custom = path`: a function from `&FieldType` to `Result<(), M>`, where `M` is the message.
///   It runs once the form fits the type, for fields without another error.
/// - `message = ".."` replaces the message of the other rules in the same `#[validate(..)]`.
///
/// A field that is not an `Option` and has a rule may not be left empty. Make it an `Option` for
/// a field that may: the rules then apply only when something was typed.
///
/// Fields are known by the name the form sends, so `#[serde(rename)]` and
/// `#[serde(rename_all)]` are followed.
#[diagnostic::on_unimplemented(
    message = "`{Self}` states no rules",
    note = "add `#[derive(Validate)]` to it"
)]
pub trait Validate {
    /// The rules, field by field.
    #[doc(hidden)]
    const RULES: &'static [FieldRules];

    /// Run the `custom` functions, and hand each message to `report`.
    #[doc(hidden)]
    fn __cf_custom(&self, report: &mut dyn FnMut(&'static str, Cow<'static, str>)) {
        let _ = report;
    }
}

/// One field's rules.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FieldRules {
    /// The name the form sends.
    pub name: &'static str,
    /// Whether an empty value is refused: `required`, or any rule on a field that is no `Option`.
    pub required: bool,
    /// Each rule, with the message that replaces its own.
    pub rules: &'static [(Rule, Option<&'static str>)],
}

/// One rule.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Rule {
    /// Not blank.
    Required,
    /// An email address.
    Email,
    /// A length in UTF-16 units, as `minlength` and `maxlength` count.
    Length {
        /// The shortest.
        min: Option<usize>,
        /// The longest.
        max: Option<usize>,
    },
    /// A number between two others.
    Range {
        /// The smallest.
        min: Option<f64>,
        /// The largest.
        max: Option<f64>,
        /// No decimals.
        whole: bool,
    },
    /// A regular expression for the whole value.
    Pattern(&'static str),
}
