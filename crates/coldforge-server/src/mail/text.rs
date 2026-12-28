//! The plain text version of an email, from its HTML.

/// Tags that start a new paragraph, and those that only start a new line.
const PARAGRAPHS: [&str; 12] = [
    "p",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "table",
    "ul",
    "ol",
    "blockquote",
    "hr",
];
const LINES: [&str; 10] = [
    "br", "div", "tr", "li", "section", "header", "footer", "article", "main", "pre",
];
/// What is not text to read.
const HIDDEN: [&str; 4] = ["head", "style", "script", "title"];

/// The words of `html`, which the views rendered: a line for each block, `- ` before a list's
/// items, and a link's address after its text.
pub(super) fn from_html(html: &str) -> String {
    let mut out = Writer::default();
    let mut link: Option<(String, usize)> = None;
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        out.text(&decode(&rest[..start]));
        rest = &rest[start..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.find("-->").map_or("", |end| &comment[end + 3..]);
            continue;
        }
        let end = tag_end(rest);
        let tag = &rest[1..end];
        rest = rest.get(end + 1..).unwrap_or("");
        let (closing, tag) = match tag.strip_prefix('/') {
            Some(tag) => (true, tag),
            None => (false, tag),
        };
        let name_end = tag
            .find(|c: char| c.is_ascii_whitespace() || c == '/')
            .unwrap_or(tag.len());
        let name = tag[..name_end].to_ascii_lowercase();
        let name = name.as_str();
        if !closing && HIDDEN.contains(&name) {
            let close = format!("</{name}");
            let lower = rest.to_ascii_lowercase();
            rest = lower.find(&close).map_or("", |end| &rest[end..]);
        } else if PARAGRAPHS.contains(&name) {
            out.breaks(2);
        } else if LINES.contains(&name) {
            out.breaks(1);
            if name == "li" && !closing {
                out.text("- ");
            }
        } else if (name == "td" || name == "th") && closing {
            out.text(" ");
        } else if name == "img" {
            out.text(&attribute(tag, "alt").unwrap_or_default());
        } else if name == "a" && !closing {
            link = attribute(tag, "href").map(|href| (href, out.done.len()));
        } else if name == "a"
            && let Some((href, from)) = link.take()
        {
            let shown = out.done.get(from..).unwrap_or_default().trim();
            if !href.starts_with('#')
                && shown != href
                && href.strip_prefix("mailto:") != Some(shown)
            {
                out.text(&if shown.is_empty() {
                    href
                } else {
                    format!(" ({href})")
                });
            }
        }
    }
    out.text(&decode(rest));
    out.done.trim_end().to_owned()
}

/// Where the tag at the start of `html` ends: a `>` that is not inside quotes.
fn tag_end(html: &str) -> usize {
    let mut quote = None;
    for (index, byte) in html.bytes().enumerate() {
        match (quote, byte) {
            (None, b'"' | b'\'') => quote = Some(byte),
            (Some(open), _) if open == byte => quote = None,
            (None, b'>') => return index,
            _ => {}
        }
    }
    html.len()
}

/// The value of `name="..."`, which is how views write an attribute.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let start = tag.find(&format!(" {name}=\""))? + name.len() + 3;
    let value = tag.get(start..)?;
    Some(decode(&value[..value.find('"')?]))
}

fn decode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        // The longest name here is short: a lone `&` is not searched to the end of the text.
        let end = rest.bytes().take(12).position(|byte| byte == b';');
        let decoded = end.and_then(|end| {
            Some(match &rest[1..end] {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => ' ',
                entity => {
                    let number = entity.strip_prefix('#')?;
                    let code = match number.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => number.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            })
        });
        match (decoded, end) {
            (Some(decoded), Some(end)) => {
                out.push(decoded);
                rest = &rest[end + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Text with its white space collapsed, as a browser shows it.
#[derive(Default)]
struct Writer {
    done: String,
    breaks: usize,
    space: bool,
}

impl Writer {
    fn breaks(&mut self, count: usize) {
        self.breaks = self.breaks.max(count);
        self.space = false;
    }

    fn text(&mut self, text: &str) {
        for c in text.chars() {
            if c.is_ascii_whitespace() {
                self.space = true;
                continue;
            }
            if self.breaks > 0 && !self.done.is_empty() {
                self.done.extend(std::iter::repeat_n('\n', self.breaks));
            } else if self.space && !self.done.is_empty() {
                self.done.push(' ');
            }
            self.breaks = 0;
            self.space = false;
            self.done.push(c);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::from_html;

    #[test]
    fn it_reads_like_the_page() {
        for (html, text) in [
            (
                "<h1>One</h1>\n  <p>two\n   three</p><p>four</p>",
                "One\n\ntwo three\n\nfour",
            ),
            ("a<br>b <b>c</b>!", "a\nb c!"),
            ("<ul><li>x</li><li>y</li></ul>z", "- x\n- y\n\nz"),
            ("<a href=\"/x?a=1&amp;b=2\">go</a>.", "go (/x?a=1&b=2)."),
            ("<a href=\"https://a.b\">https://a.b</a>", "https://a.b"),
            ("<a href=\"mailto:a@b.c\">a@b.c</a>", "a@b.c"),
            (
                "<head><title>T</title><style>p > a {}</style></head><p>x</p>",
                "x",
            ),
            ("<!-- no --><p title=\"a > b\">yes</p>", "yes"),
            (
                "&lt;b&gt; &#39;q&#x27; &amp;amp; &unknown; & done",
                "<b> 'q' &amp; &unknown; & done",
            ),
            (
                "<table><tr><td>a</td><td>1</td></tr><tr><td>b</td></tr></table>",
                "a 1\nb",
            ),
            ("Ünï <img src=\"x\" alt=\"logo\"> <a", "Ünï logo"),
            ("", ""),
        ] {
            assert_eq!(from_html(html), text, "{html}");
        }
    }
}
