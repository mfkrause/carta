//! Re-serialization of raw HTML for an XHTML page.

use crate::common::escape_html_attr;
use crate::common::html_tokens::{Policy, Token, tokenize};
use crate::entities::decode_entities;

/// Malformed or cut-off markup is still read as markup, so the re-serialized page is well-formed.
const XHTML: Policy = Policy {
    complete_cut_off: true,
    unicode_tag_start: true,
    script_text: true,
    parse_other_markup: true,
};

/// Serialize a raw HTML fragment afresh for an XHTML page: attribute values double-quoted (an empty
/// one as a bare name), text and values decoded and re-escaped, CDATA as escaped text, and a tag,
/// comment or instruction cut off by the fragment's end completed. The text of a `script` or `style`
/// element is written unescaped, and only the elements in [`is_minimized`] collapse to `<name />`.
pub(super) fn normalize(html: &str) -> String {
    let tokens = tokenize(html, XHTML);
    let mut out = String::with_capacity(html.len() + 16);
    let mut unescaped = false;
    let mut tokens = tokens.iter().peekable();
    while let Some(token) = tokens.next() {
        match token {
            Token::Text(text) => push_text(&mut out, &decode_entities(text), unescaped),
            Token::Cdata(text) => push_text(&mut out, text, unescaped),
            Token::Script(text) | Token::Verbatim(text) => out.push_str(text),
            Token::Open {
                name,
                attributes,
                self_closing,
            } => {
                out.push('<');
                out.push_str(name);
                push_attributes(&mut out, attributes);
                let minimized = is_minimized(name);
                let closed_next = !*self_closing
                    && minimized
                    && matches!(tokens.peek(), Some(Token::Close(close)) if close == name);
                if closed_next {
                    tokens.next();
                }
                unescaped = false;
                if minimized && (*self_closing || closed_next) {
                    out.push_str(" />");
                } else if *self_closing {
                    out.push_str("></");
                    out.push_str(name);
                    out.push('>');
                } else {
                    out.push('>');
                    unescaped = ["script", "style"]
                        .iter()
                        .any(|raw| name.eq_ignore_ascii_case(raw));
                }
            }
            Token::Close(name) => {
                out.push_str("</");
                out.push_str(name);
                out.push('>');
                unescaped = false;
            }
            Token::Comment(text) => {
                out.push_str("<!--");
                out.push_str(text);
                out.push_str("-->");
            }
            Token::Declaration(text) => {
                out.push_str("<!");
                out.push_str(text);
                out.push('>');
            }
            Token::Instruction { name, attributes } => {
                out.push_str("<?");
                out.push_str(name);
                push_attributes(&mut out, attributes);
                out.push_str(" ?>");
            }
        }
    }
    out
}

/// Whether an element written as an empty tag collapses to `<name />`.
fn is_minimized(name: &str) -> bool {
    [
        "br", "col", "hr", "img", "link", "meta", "path", "rect", "use",
    ]
    .iter()
    .any(|minimized| name.eq_ignore_ascii_case(minimized))
}

fn push_attributes(out: &mut String, attributes: &[(&str, &str)]) {
    for (name, value) in attributes {
        out.push(' ');
        out.push_str(name);
        let value = decode_entities(value);
        if !value.is_empty() {
            out.push_str("=\"");
            push_text(out, &value, false);
            out.push('"');
        }
    }
}

fn push_text(out: &mut String, text: &str, unescaped: bool) {
    if unescaped {
        out.push_str(text);
        return;
    }
    out.push_str(&escape_html_attr(text));
}

#[cfg(test)]
mod tests {
    use super::normalize;

    #[test]
    fn quotes_attributes_and_reescapes_text() {
        assert_eq!(
            normalize("<p a=1 b='x\"y' c=\"q&r\" d=&amp; e value=''>t &amp; u &nbsp;\"</p >"),
            "<p a=\"1\" b=\"x&quot;y\" c=\"q&amp;r\" d=\"&amp;\" e value>t &amp; u \u{a0}&quot;</p>"
        );
        assert_eq!(normalize("<p a=\"1\"b=c/ / >"), "<p a=\"1\" b=\"c/\">");
    }

    #[test]
    fn collapses_only_minimized_empty_elements() {
        assert_eq!(
            normalize("<br/><br></br><wbr/><p></p><BR/><path d=\"M0\"/>"),
            "<br /><br /><wbr></wbr><p></p><BR /><path d=\"M0\" />"
        );
    }

    #[test]
    fn closes_constructs_cut_off_at_the_end() {
        assert_eq!(normalize("a<b c=\"d"), "a<b c=\"d\">");
        assert_eq!(normalize("<!--x"), "<!--x-->");
        assert_eq!(normalize("<![CDATA[a<b"), "a&lt;b");
        assert_eq!(normalize("</p x"), "</p>");
        assert_eq!(normalize("<?x y?"), "<?x y ?>");
    }

    #[test]
    fn comments_end_at_their_first_closer() {
        assert_eq!(
            normalize("<!-- a ---><!--b--!>c<!--d--"),
            "<!-- a ---><!--b-->c<!--d-->"
        );
        assert_eq!(normalize("<br/></br>"), "<br /></br>");
    }

    #[test]
    fn keeps_unmatched_angle_brackets_as_text() {
        assert_eq!(
            normalize("< p> <> </> <1>"),
            "&lt; p&gt; &lt;&gt; &lt;/&gt; &lt;1&gt;"
        );
        assert_eq!(normalize("</ a><!x><!>"), "<!-- a--><!x><!---->");
    }

    #[test]
    fn script_and_style_text_stays_unescaped() {
        assert_eq!(
            normalize("<script>a<b &amp;</SCRIPT>c&d<style>e &amp; f</style>"),
            "<script>a<b &amp;</SCRIPT>c&amp;d<style>e & f</style>"
        );
    }
}
