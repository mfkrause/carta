//! Raw HTML blocks under the `markdown_attribute` extension, which marks an element left open at
//! the end of a block as holding markdown.

use crate::common::escape_html_attr;
use crate::common::html_tokens::{Policy, Token, tokenize};
use crate::entities::decode_entities;

/// Only well-formed markup counts; comments, declarations, and instructions stay as written.
const WELL_FORMED: Policy = Policy {
    complete_cut_off: false,
    unicode_tag_start: false,
    script_text: false,
    parse_other_markup: false,
};

/// Rewrite a raw HTML block whose last tag opens an element so that tag carries `markdown="1"`,
/// telling a reader to parse the element's content as markdown. The rewritten block is serialized
/// afresh: attribute values double-quoted, character references normalized. A block whose last tag
/// closes an element, closes itself, or is no tag at all yields `None`.
pub(super) fn mark_markdown_content(html: &str) -> Option<String> {
    let tokens = tokenize(html, WELL_FORMED);
    let last = tokens
        .iter()
        .rposition(|token| !matches!(token, Token::Text(_)))?;
    if !matches!(
        tokens.get(last),
        Some(Token::Open {
            self_closing: false,
            ..
        })
    ) {
        return None;
    }
    let mut out = String::with_capacity(html.len() + 16);
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::Text(text) => out.push_str(&escape_html_attr(&decode_entities(text))),
            Token::Open {
                name,
                attributes,
                self_closing,
            } => {
                let marked = index == last;
                out.push('<');
                out.push_str(name);
                if marked {
                    out.push_str(" markdown=\"1\"");
                }
                for (attribute, value) in attributes {
                    if marked && *attribute == "markdown" {
                        continue;
                    }
                    out.push(' ');
                    out.push_str(attribute);
                    let value = decode_entities(value);
                    if !value.is_empty() {
                        out.push_str("=\"");
                        out.push_str(&escape_html_attr(&value));
                        out.push('"');
                    }
                }
                out.push_str(if *self_closing { " />" } else { ">" });
            }
            Token::Close(name) => {
                out.push_str("</");
                out.push_str(name);
                out.push('>');
            }
            Token::Verbatim(text) => out.push_str(text),
            // The well-formed policy yields none of these.
            Token::Cdata(_)
            | Token::Script(_)
            | Token::Comment(_)
            | Token::Declaration(_)
            | Token::Instruction { .. } => {}
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_the_element_left_open_at_the_end() {
        assert_eq!(
            mark_markdown_content("<div>").as_deref(),
            Some("<div markdown=\"1\">")
        );
        assert_eq!(
            mark_markdown_content("<p class=a>x &amp; y</p>\n<div\nclass='b'>\n").as_deref(),
            Some("<p class=\"a\">x &amp; y</p>\n<div markdown=\"1\" class=\"b\">\n")
        );
        assert_eq!(
            mark_markdown_content("<div markdown=\"0\" title=\"\" a==b>").as_deref(),
            Some("<div markdown=\"1\" title a=\"=b\">")
        );
        assert_eq!(
            mark_markdown_content("<br/><x title='a\"b'>a<").as_deref(),
            Some("<br /><x markdown=\"1\" title=\"a&quot;b\">a&lt;")
        );
    }

    #[test]
    fn leaves_blocks_that_end_otherwise() {
        for html in [
            "<div>a</div>",
            "<div/>",
            "<div><!-- c -->",
            "text",
            "<div class=\"a>",
        ] {
            assert_eq!(mark_markdown_content(html), None, "{html}");
        }
    }
}
