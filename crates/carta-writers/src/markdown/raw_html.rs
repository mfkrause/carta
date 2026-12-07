//! Raw HTML blocks under the `markdown_attribute` extension, which marks an element left open at
//! the end of a block as holding markdown.

use crate::common::{escape_html_attr, is_tag_space};
use crate::entities::decode_entities;

/// One piece of a raw HTML block.
#[derive(Debug, PartialEq, Eq)]
enum Token<'a> {
    Text(&'a str),
    Open {
        name: &'a str,
        attributes: Vec<(&'a str, Option<&'a str>)>,
        self_closing: bool,
    },
    Close(&'a str),
    /// A comment, declaration, or processing instruction, kept as written.
    Verbatim(&'a str),
}

/// Rewrite a raw HTML block whose last tag opens an element so that tag carries `markdown="1"`,
/// telling a reader to parse the element's content as markdown. The rewritten block is serialized
/// afresh: attribute values double-quoted, character references normalized. A block whose last tag
/// closes an element, closes itself, or is no tag at all yields `None`.
pub(super) fn mark_markdown_content(html: &str) -> Option<String> {
    let tokens = tokenize(html);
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
                    let value = value.map(decode_entities).unwrap_or_default();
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
        }
    }
    Some(out)
}

/// Split raw HTML into text and markup. A `<` that opens no well-formed piece of markup is text.
fn tokenize(html: &str) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut text_start = 0;
    let mut position = 0;
    while let Some(offset) = html.get(position..).and_then(|rest| rest.find('<')) {
        let start = position + offset;
        match html.get(start..).and_then(markup) {
            Some((token, length)) => {
                if text_start < start
                    && let Some(text) = html.get(text_start..start)
                {
                    tokens.push(Token::Text(text));
                }
                tokens.push(token);
                position = start + length;
                text_start = position;
            }
            None => position = start + 1,
        }
    }
    if let Some(text) = html.get(text_start..)
        && !text.is_empty()
    {
        tokens.push(Token::Text(text));
    }
    tokens
}

/// The markup that `rest` (which starts with `<`) opens, with its length.
fn markup(rest: &str) -> Option<(Token<'_>, usize)> {
    if let Some(body) = rest.strip_prefix("<!--") {
        let length = 4 + body.find("-->")? + 3;
        return Some((Token::Verbatim(rest.get(..length)?), length));
    }
    if rest.starts_with("<!") || rest.starts_with("<?") {
        let length = rest.find('>')? + 1;
        return Some((Token::Verbatim(rest.get(..length)?), length));
    }
    if let Some(after) = rest.strip_prefix("</") {
        let name = tag_name(after)?;
        let length = 2 + after.find('>')? + 1;
        return Some((Token::Close(name), length));
    }
    let after = rest.get(1..)?;
    let name = tag_name(after)?;
    let mut position = 1 + name.len();
    let mut attributes = Vec::new();
    loop {
        let tail = rest.get(position..)?;
        let skipped = tail.len() - tail.trim_start_matches(is_tag_space).len();
        position += skipped;
        let tail = rest.get(position..)?;
        if tail.starts_with("/>") {
            return Some((
                Token::Open {
                    name,
                    attributes,
                    self_closing: true,
                },
                position + 2,
            ));
        }
        match tail.chars().next()? {
            '>' => {
                return Some((
                    Token::Open {
                        name,
                        attributes,
                        self_closing: false,
                    },
                    position + 1,
                ));
            }
            '/' => {
                position += 1;
                continue;
            }
            _ => {}
        }
        // A name may open with `=`; after that, `=` ends it.
        let name_length = tail
            .char_indices()
            .find(|&(index, ch)| {
                is_tag_space(ch) || matches!(ch, '/' | '>') || (ch == '=' && index > 0)
            })
            .map_or(tail.len(), |(index, _)| index);
        let attribute = tail.get(..name_length)?;
        position += name_length;
        let after_name = rest.get(position..)?;
        let before_equals = after_name.trim_start_matches(is_tag_space);
        let Some(value_text) = before_equals.strip_prefix('=') else {
            attributes.push((attribute, None));
            continue;
        };
        let value_text = value_text.trim_start_matches(is_tag_space);
        position = rest.len() - value_text.len();
        let (value, length) = if let quote @ ('"' | '\'') = value_text.chars().next()? {
            let body = value_text.get(1..)?;
            let end = body.find(quote)?;
            (body.get(..end)?, end + 2)
        } else {
            let end = value_text
                .find(|ch: char| is_tag_space(ch) || ch == '>')
                .unwrap_or(value_text.len());
            (value_text.get(..end)?, end)
        };
        attributes.push((attribute, Some(value)));
        position += length;
    }
}

/// The tag name at the start of `text`: an ASCII letter and everything up to whitespace, `/`, or
/// `>`.
fn tag_name(text: &str) -> Option<&str> {
    if !text.starts_with(|ch: char| ch.is_ascii_alphabetic()) {
        return None;
    }
    let end = text
        .find(|ch: char| is_tag_space(ch) || matches!(ch, '/' | '>'))
        .unwrap_or(text.len());
    text.get(..end)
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
