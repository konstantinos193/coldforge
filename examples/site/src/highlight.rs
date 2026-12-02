//! A small syntax highlighter for the code samples. It runs on the server and wraps tokens in
//! `<span class="tok-...">`, so the site still ships no JavaScript.

use coldforge::Html;

/// The language of a code sample.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lang {
    /// Rust, including markup inside `view!`.
    #[default]
    Rust,
    /// `Cargo.toml` and friends.
    Toml,
    /// Shell commands.
    Shell,
    /// No highlighting.
    Plain,
}

const KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "false",
    "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref",
    "return", "self", "Self", "static", "struct", "super", "trait", "true", "type", "use", "where",
    "while",
];

/// Highlight `code`. The output escapes everything it is given, so it is safe to trust.
#[must_use]
pub fn highlight(code: &str, lang: Lang) -> Html {
    let html = match lang {
        Lang::Rust => rust(code),
        Lang::Toml => by_line(code, toml_line),
        Lang::Shell => by_line(code, shell_line),
        Lang::Plain => {
            let mut out = String::with_capacity(code.len());
            push_escaped(&mut out, code);
            out
        }
    };
    Html::trusted(html)
}

fn push_escaped(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
}

fn span(out: &mut String, class: &str, text: &str) {
    out.push_str("<span class=\"tok-");
    out.push_str(class);
    out.push_str("\">");
    push_escaped(out, text);
    out.push_str("</span>");
}

fn by_line(code: &str, line: fn(&mut String, &str)) -> String {
    let mut out = String::with_capacity(code.len() * 2);
    for (index, text) in code.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        line(&mut out, text);
    }
    out
}

fn shell_line(out: &mut String, line: &str) {
    if line.trim_start().starts_with('#') {
        span(out, "comment", line);
        return;
    }
    match line.split_once(' ') {
        Some((command, rest)) => {
            span(out, "fn", command);
            out.push(' ');
            out.push_str(&rust(rest));
        }
        None => span(out, "fn", line),
    }
}

fn toml_line(out: &mut String, line: &str) {
    let trimmed = line.trim_start();
    if trimmed.starts_with('[') {
        span(out, "kw", line);
    } else if trimmed.starts_with('#') {
        span(out, "comment", line);
    } else if let Some((key, value)) = line.split_once('=') {
        span(out, "attr", key);
        out.push('=');
        out.push_str(&rust(value));
    } else {
        push_escaped(out, line);
    }
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn rust(code: &str) -> String {
    let chars: Vec<char> = code.chars().collect();
    let text = |from: usize, to: usize| {
        chars
            .get(from..to)
            .unwrap_or_default()
            .iter()
            .collect::<String>()
    };
    let at = |index: usize| chars.get(index).copied();
    let mut out = String::with_capacity(code.len() * 2);
    let mut previous: Option<char> = None;
    let mut i = 0;
    while let Some(c) = at(i) {
        let start = i;
        if c == '/' && at(i + 1) == Some('/') {
            while at(i).is_some_and(|c| c != '\n') {
                i += 1;
            }
            span(&mut out, "comment", &text(start, i));
        } else if c == '"' {
            i += 1;
            while let Some(c) = at(i) {
                i += 1;
                if c == '\\' {
                    i += 1;
                } else if c == '"' {
                    break;
                }
            }
            i = i.min(chars.len());
            span(&mut out, "str", &text(start, i));
        } else if c == '#' && at(i + 1) == Some('[') {
            while at(i).is_some_and(|c| c != ']') {
                i += 1;
            }
            i = (i + 1).min(chars.len());
            span(&mut out, "attr", &text(start, i));
        } else if c == '<'
            && at(i + 1).is_some_and(|next| next.is_alphabetic() || next == '/' || next == '!')
            && !previous.is_some_and(|p| is_ident(p) || p == ':')
        {
            // Markup inside `view!`: `<h1`, `</h1`, `<Badge`, `<!DOCTYPE`.
            i += 1;
            if at(i).is_some_and(|c| c == '/' || c == '!') {
                i += 1;
            }
            while at(i).is_some_and(|c| is_ident(c) || c == '-') {
                i += 1;
            }
            span(&mut out, "tag", &text(start, i));
        } else if c.is_alphabetic() || c == '_' {
            while at(i).is_some_and(is_ident) {
                i += 1;
            }
            let word = text(start, i);
            if at(i) == Some('!') {
                i += 1;
                span(&mut out, "macro", &text(start, i));
            } else if KEYWORDS.contains(&word.as_str()) {
                span(&mut out, "kw", &word);
            } else if word.starts_with(char::is_uppercase) {
                span(&mut out, "type", &word);
            } else if at(i) == Some('(') {
                span(&mut out, "fn", &word);
            } else {
                push_escaped(&mut out, &word);
            }
        } else if c.is_ascii_digit() {
            while at(i).is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.') {
                i += 1;
            }
            span(&mut out, "num", &text(start, i));
        } else {
            i += 1;
            push_escaped(&mut out, &text(start, i));
        }
        if let Some(last) = text(start, i).chars().rev().find(|c| !c.is_whitespace()) {
            previous = Some(last);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_and_marks_tokens() {
        let html = highlight(
            r#"let a = Path<u32>; view! { <h1>"x < y"</h1> }"#,
            Lang::Rust,
        );
        let html = html.as_str();
        assert!(html.contains(r#"<span class="tok-kw">let</span>"#));
        assert!(html.contains(r#"<span class="tok-type">Path</span>&lt;u32&gt;"#));
        assert!(html.contains(r#"<span class="tok-tag">&lt;h1</span>"#));
        assert!(html.contains(r#"<span class="tok-str">&quot;x &lt; y&quot;</span>"#));
        assert!(!html.contains("<h1"));
    }
}
