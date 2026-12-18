//! What a `<JsIsland src="...">` names: a package or a file of the app's, and an export.

use std::fmt;

/// A parsed `src`: where the component comes from and which export it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spec {
    /// The import specifier: a package (`recharts`, `@scope/pkg/sub`) or a path relative to the
    /// app's folder, starting with `./` or `../`.
    pub module: String,
    /// The export: `default`, or a name.
    pub export: String,
}

impl Spec {
    /// Whether the module is a file of the app's rather than a package.
    #[must_use]
    pub fn is_file(&self) -> bool {
        self.module.starts_with("./") || self.module.starts_with("../")
    }
}

/// Why a `src` is not one Coldforge can bundle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpecError(String);

impl fmt::Display for SpecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SpecError {}

/// The forms `src` takes, for error messages.
pub const FORMS: &str = "write `package`, `package:Export`, `./file.jsx` or `./file.jsx:Export`";

/// Parse a `src`: `package`, `package:Export`, `./path/file.jsx` or `./path/file.jsx:Export`.
///
/// # Errors
///
/// When the module is empty, absolute or not a valid package name, or the export is not a
/// JavaScript identifier.
pub fn parse(src: &str) -> Result<Spec, SpecError> {
    let fail = |why: String| Err(SpecError(format!("`{src}`: {why}; {FORMS}")));
    let (module, export) = match src.rsplit_once(':') {
        Some((module, export)) => (module, export),
        None => (src, "default"),
    };
    if module.is_empty() {
        return fail("no module".to_owned());
    }
    if !is_identifier(export) {
        return fail(format!("`{export}` is not a JavaScript export name"));
    }
    if module.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return fail("the module has a space or a control character".to_owned());
    }
    if module.contains('\\') {
        return fail("use `/` in paths, on every system".to_owned());
    }
    let file = module.starts_with("./") || module.starts_with("../");
    if !file {
        if module.starts_with('/') || module.contains(':') {
            return fail("absolute paths and URLs are not bundled".to_owned());
        }
        if !is_package(module) {
            return fail(format!(
                "`{module}` is not a package name (a path to a file starts with `./`)"
            ));
        }
    }
    Ok(Spec {
        module: module.to_owned(),
        export: export.to_owned(),
    })
}

/// Whether `name` is an npm package name, optionally scoped and with a subpath:
/// `recharts`, `@scope/pkg`, `pkg/sub/path`.
fn is_package(name: &str) -> bool {
    let mut parts = name.split('/');
    let first = parts.next().unwrap_or_default();
    let valid = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '~'))
    };
    let package_ok = match first.strip_prefix('@') {
        Some(scope) => valid(scope) && parts.next().is_some_and(valid),
        None => valid(first) && !first.starts_with('.') && !first.starts_with('_'),
    };
    package_ok && parts.all(valid)
}

/// Whether `name` is a JavaScript identifier (ASCII letters, digits, `_` and `$`), or `default`.
fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests: panics are failures.

    use super::*;

    fn spec(module: &str, export: &str) -> Spec {
        Spec {
            module: module.to_owned(),
            export: export.to_owned(),
        }
    }

    #[test]
    fn packages_and_files_with_or_without_an_export() {
        assert_eq!(parse("recharts").unwrap(), spec("recharts", "default"));
        assert_eq!(
            parse("recharts:LineChart").unwrap(),
            spec("recharts", "LineChart")
        );
        assert_eq!(
            parse("@scope/pkg/sub:Picker").unwrap(),
            spec("@scope/pkg/sub", "Picker")
        );
        assert_eq!(
            parse("date-fns.v2_x~y:$format").unwrap(),
            spec("date-fns.v2_x~y", "$format")
        );
        let file = parse("./js/Chart.jsx").unwrap();
        assert_eq!(file, spec("./js/Chart.jsx", "default"));
        assert!(file.is_file());
        assert!(!parse("recharts").unwrap().is_file());
        assert_eq!(
            parse("../shared/Map.tsx:Map").unwrap(),
            spec("../shared/Map.tsx", "Map")
        );
    }

    #[test]
    fn refuses_what_cannot_be_bundled() {
        for bad in [
            "",
            ":Chart",
            "recharts:",
            "recharts:Line-Chart",
            "recharts:1Chart",
            "/abs/path.jsx",
            "https://esm.sh/recharts",
            "Re charts",
            "js\\Chart.jsx",
            "@scope",
            "@/pkg",
            ".hidden",
            "js/../x",
            "pkg//sub",
            "pkg\n",
        ] {
            let error = parse(bad).unwrap_err().to_string();
            assert!(error.contains(FORMS), "{bad:?}: {error}");
        }
        // Without `./` this is the package `js`: esbuild then says it cannot find it.
        assert!(!parse("js/Chart.jsx").unwrap().is_file());
        assert!(
            parse("js/Chart jsx")
                .unwrap_err()
                .to_string()
                .contains("space")
        );
    }
}
