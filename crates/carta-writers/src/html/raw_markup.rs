//! Re-serialization of raw HTML for an XHTML page.

use crate::common::{escape_html_attr, is_tag_space};
use crate::entities::decode_entities;

/// One piece of a raw HTML fragment.
#[derive(Debug)]
enum Token<'a> {
    /// Character data with its references still encoded.
    Text(&'a str),
    /// The content of a CDATA section.
    Cdata(&'a str),
    /// The body of a `script` element, which holds no markup.
    Script(&'a str),
    Open {
        name: &'a str,
        attributes: Vec<(&'a str, &'a str)>,
        self_closing: bool,
    },
    Close(&'a str),
    Comment(&'a str),
    /// A `<!name ...>` declaration, kept as written.
    Declaration(&'a str),
    Instruction {
        name: &'a str,
        attributes: Vec<(&'a str, &'a str)>,
    },
}

/// Serialize a raw HTML fragment afresh for an XHTML page: attribute values double-quoted (an empty
/// one as a bare name), text and values decoded and re-escaped, CDATA as escaped text, and a tag,
/// comment or instruction cut off by the fragment's end completed. The text of a `script` or `style`
/// element is written unescaped, and only the elements in [`is_minimized`] collapse to `<name />`.
pub(super) fn normalize(html: &str) -> String {
    let tokens = tokenize(html);
    let mut out = String::with_capacity(html.len() + 16);
    let mut unescaped = false;
    let mut tokens = tokens.iter().peekable();
    while let Some(token) = tokens.next() {
        match token {
            Token::Text(text) => push_text(&mut out, &decode_entities(text), unescaped),
            Token::Cdata(text) => push_text(&mut out, text, unescaped),
            Token::Script(text) => out.push_str(text),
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

/// Split raw HTML into text and markup. A `<` that opens no markup is text.
fn tokenize(html: &str) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut text_start = 0;
    let mut position = 0;
    while let Some(offset) = html.get(position..).and_then(|rest| rest.find('<')) {
        let start = position + offset;
        let Some((token, length)) = html.get(start..).and_then(markup) else {
            position = start + 1;
            continue;
        };
        if let Some(text) = html.get(text_start..start).filter(|text| !text.is_empty()) {
            tokens.push(Token::Text(text));
        }
        position = start + length;
        let opens_script = matches!(token, Token::Open { name, self_closing: false, .. }
            if name.eq_ignore_ascii_case("script"));
        tokens.push(token);
        if opens_script {
            let rest = html.get(position..).unwrap_or_default();
            let body = script_body_length(rest);
            if let Some(script) = rest.get(..body).filter(|script| !script.is_empty()) {
                tokens.push(Token::Script(script));
            }
            position += body;
        }
        text_start = position;
    }
    if let Some(text) = html.get(text_start..).filter(|text| !text.is_empty()) {
        tokens.push(Token::Text(text));
    }
    tokens
}

/// The length of a script body: everything up to its `</script` end tag, or to the end.
fn script_body_length(rest: &str) -> usize {
    let mut from = 0;
    while let Some(offset) = rest.get(from..).and_then(|tail| tail.find("</")) {
        let start = from + offset;
        let after = rest.get(start + 2..).unwrap_or_default();
        let names_script = after
            .get(..6)
            .is_some_and(|name| name.eq_ignore_ascii_case("script"));
        let ends_name = after
            .get(6..)
            .is_some_and(|tail| tail.chars().next().is_none_or(ends_tag_name));
        if names_script && ends_name {
            return start;
        }
        from = start + 2;
    }
    rest.len()
}

/// The markup that `rest` (which starts with `<`) opens, with its length. A construct cut off by
/// the end of the fragment runs to that end.
fn markup(rest: &str) -> Option<(Token<'_>, usize)> {
    if let Some(body) = rest.strip_prefix("<!--") {
        if body.starts_with('>') {
            return Some((Token::Comment(""), 5));
        }
        if body.starts_with("->") {
            return Some((Token::Comment(""), 6));
        }
        let Some((length, closer)) = comment_end(body) else {
            // Dashes at the cut-off end began a closer, so they are not content.
            let content = body
                .strip_suffix("--")
                .or_else(|| body.strip_suffix('-'))
                .unwrap_or(body);
            return Some((Token::Comment(content), rest.len()));
        };
        return Some((Token::Comment(body.get(..length)?), 4 + length + closer));
    }
    if let Some(body) = rest.strip_prefix("<![CDATA[") {
        let (length, closer) = body.find("]]>").map_or((body.len(), 0), |end| (end, 3));
        return Some((Token::Cdata(body.get(..length)?), 9 + length + closer));
    }
    if let Some(body) = rest.strip_prefix("<!") {
        let (length, closer) = body.find('>').map_or((body.len(), 0), |end| (end, 1));
        let content = body.get(..length)?;
        let token = if body.starts_with(char::is_alphabetic) {
            Token::Declaration(content)
        } else {
            Token::Comment(content)
        };
        return Some((token, 2 + length + closer));
    }
    if let Some(body) = rest.strip_prefix("<?") {
        let Tag {
            name,
            attributes,
            length,
            ..
        } = tag(body, true)?;
        return Some((Token::Instruction { name, attributes }, 2 + length));
    }
    if let Some(body) = rest.strip_prefix("</") {
        let first = body.chars().next()?;
        if first.is_alphabetic() {
            let name_length = body.find(ends_tag_name).unwrap_or(body.len());
            let length = body.find('>').map_or(body.len(), |end| end + 1);
            return Some((Token::Close(body.get(..name_length)?), 2 + length));
        }
        if first == '>' {
            return None;
        }
        let (length, closer) = body.find('>').map_or((body.len(), 0), |end| (end, 1));
        return Some((Token::Comment(body.get(..length)?), 2 + length + closer));
    }
    let Tag {
        name,
        attributes,
        self_closing,
        length,
    } = tag(rest.get(1..)?, false)?;
    let token = Token::Open {
        name,
        attributes,
        self_closing,
    };
    Some((token, 1 + length))
}

/// Where the first `-->` or `--!>` in a comment's `body` starts, with that closer's length.
fn comment_end(body: &str) -> Option<(usize, usize)> {
    let mut from = 0;
    while let Some(offset) = body.get(from..).and_then(|tail| tail.find("--")) {
        let start = from + offset;
        let after = body.get(start + 2..).unwrap_or_default();
        if after.starts_with('>') {
            return Some((start, 3));
        }
        if after.starts_with("!>") {
            return Some((start, 4));
        }
        from = start + 1;
    }
    None
}

/// A tag as parsed: its name, its attributes, whether `/>` closes it, and its length.
struct Tag<'a> {
    name: &'a str,
    attributes: Vec<(&'a str, &'a str)>,
    self_closing: bool,
    length: usize,
}

/// The tag `body` (the text after its opening `<` or `<?`) holds. An instruction's name and
/// attributes stop at `?`.
fn tag(body: &str, instruction: bool) -> Option<Tag<'_>> {
    if !body.starts_with(char::is_alphabetic) {
        return None;
    }
    let stops_name = |ch: char| ends_tag_name(ch) || (instruction && ch == '?');
    let name_length = body.find(stops_name).unwrap_or(body.len());
    let name = body.get(..name_length)?;
    let mut position = name_length;
    let mut attributes = Vec::new();
    loop {
        let tail = body.get(position..)?;
        position += tail.len() - tail.trim_start_matches(is_tag_space).len();
        let tail = body.get(position..)?;
        match tail.chars().next() {
            None | Some('>') => {
                let length = position + usize::from(!tail.is_empty());
                return Some(Tag {
                    name,
                    attributes,
                    self_closing: false,
                    length,
                });
            }
            Some('/') if tail.starts_with("/>") => {
                return Some(Tag {
                    name,
                    attributes,
                    self_closing: true,
                    length: position + 2,
                });
            }
            Some('/') => {
                position += 1;
                continue;
            }
            Some('?') if instruction => {
                position += 1;
                continue;
            }
            Some(_) => {}
        }
        // A name may open with `=`; after that, `=` ends it.
        let attribute_length = tail
            .char_indices()
            .find(|&(index, ch)| stops_name(ch) || (ch == '=' && index > 0))
            .map_or(tail.len(), |(index, _)| index);
        let attribute = tail.get(..attribute_length)?;
        position += attribute_length;
        let after_name = body.get(position..)?;
        let Some(value_text) = after_name
            .trim_start_matches(is_tag_space)
            .strip_prefix('=')
        else {
            attributes.push((attribute, ""));
            continue;
        };
        let value_text = value_text.trim_start_matches(is_tag_space);
        position = body.len() - value_text.len();
        let (value, length) = if let Some(quote @ ('"' | '\'')) = value_text.chars().next() {
            let inner = value_text.get(1..)?;
            inner.find(quote).map_or((inner, value_text.len()), |end| {
                (inner.get(..end).unwrap_or_default(), end + 2)
            })
        } else {
            let end = value_text
                .find(|ch: char| is_tag_space(ch) || ch == '>')
                .unwrap_or(value_text.len());
            (value_text.get(..end)?, end)
        };
        attributes.push((attribute, value));
        position += length;
    }
}

fn ends_tag_name(ch: char) -> bool {
    is_tag_space(ch) || matches!(ch, '/' | '>')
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
