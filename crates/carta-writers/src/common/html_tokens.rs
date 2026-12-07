//! A tokenizer for raw HTML fragments, with a [`Policy`] for the edge rules on which callers differ.

use super::is_tag_space;

/// The edge rules [`tokenize`] follows.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct Policy {
    /// Markup cut off by the input's end (a tag, a quoted value, a comment) runs to that end;
    /// otherwise its `<` is text.
    pub(crate) complete_cut_off: bool,
    /// A tag name may start with any alphabetic character, not only an ASCII letter.
    pub(crate) unicode_tag_start: bool,
    /// The body of a `script` element is one [`Token::Script`].
    pub(crate) script_text: bool,
    /// Comments, CDATA, declarations, instructions, and a `</` without a name are parsed into their
    /// parts. Otherwise each `<!` or `<?` construct is one [`Token::Verbatim`] through its first
    /// closer (`-->` for a comment, else `>`), and a `</` without a name is text.
    pub(crate) parse_other_markup: bool,
}

/// One piece of a raw HTML fragment.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Token<'a> {
    /// Character data with its references still encoded.
    Text(&'a str),
    /// The content of a CDATA section.
    Cdata(&'a str),
    /// The body of a `script` element, which holds no markup.
    Script(&'a str),
    /// A start tag; an attribute without a value has an empty one.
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
    /// Markup kept exactly as written, delimiters included.
    Verbatim(&'a str),
}

/// Split raw HTML into text and markup. A `<` that opens no markup is text.
pub(crate) fn tokenize(html: &str, policy: Policy) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut text_start = 0;
    let mut position = 0;
    while let Some(offset) = html.get(position..).and_then(|rest| rest.find('<')) {
        let start = position + offset;
        let Some((token, length)) = html.get(start..).and_then(|rest| markup(rest, policy)) else {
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
        if policy.script_text && opens_script {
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

/// The markup that `rest` (which starts with `<`) opens, with its length.
fn markup(rest: &str, policy: Policy) -> Option<(Token<'_>, usize)> {
    if rest.starts_with("<!") || rest.starts_with("<?") {
        return if policy.parse_other_markup {
            other_markup(rest, policy)
        } else {
            verbatim(rest, policy)
        };
    }
    if let Some(body) = rest.strip_prefix("</") {
        if starts_tag_name(body, policy) {
            let name_length = body.find(ends_tag_name).unwrap_or(body.len());
            let (length, closer) = until(body, ">", policy)?;
            return Some((Token::Close(body.get(..name_length)?), 2 + length + closer));
        }
        if !policy.parse_other_markup || body.is_empty() || body.starts_with('>') {
            return None;
        }
        let (length, closer) = until(body, ">", policy)?;
        return Some((Token::Comment(body.get(..length)?), 2 + length + closer));
    }
    let Tag {
        name,
        attributes,
        self_closing,
        length,
    } = tag(rest.get(1..)?, false, policy)?;
    let token = Token::Open {
        name,
        attributes,
        self_closing,
    };
    Some((token, 1 + length))
}

/// The `<!` or `<?` construct `rest` opens, kept whole through its first closer.
fn verbatim(rest: &str, policy: Policy) -> Option<(Token<'_>, usize)> {
    let (opener, closer) = if rest.starts_with("<!--") {
        (4, "-->")
    } else {
        (2, ">")
    };
    let (length, closer) = until(rest.get(opener..)?, closer, policy)?;
    let length = opener + length + closer;
    Some((Token::Verbatim(rest.get(..length)?), length))
}

/// The comment, CDATA section, declaration, or instruction that `rest` (which starts with `<!` or
/// `<?`) opens, parsed into its parts.
fn other_markup(rest: &str, policy: Policy) -> Option<(Token<'_>, usize)> {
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
            return policy
                .complete_cut_off
                .then_some((Token::Comment(content), rest.len()));
        };
        return Some((Token::Comment(body.get(..length)?), 4 + length + closer));
    }
    if let Some(body) = rest.strip_prefix("<![CDATA[") {
        let (length, closer) = until(body, "]]>", policy)?;
        return Some((Token::Cdata(body.get(..length)?), 9 + length + closer));
    }
    if let Some(body) = rest.strip_prefix("<!") {
        let (length, closer) = until(body, ">", policy)?;
        let content = body.get(..length)?;
        let token = if body.starts_with(char::is_alphabetic) {
            Token::Declaration(content)
        } else {
            Token::Comment(content)
        };
        return Some((token, 2 + length + closer));
    }
    let Tag {
        name,
        attributes,
        length,
        ..
    } = tag(rest.get(2..)?, true, policy)?;
    Some((Token::Instruction { name, attributes }, 2 + length))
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

/// The length of `body` before its first `closer`, with the closer's length. Without a closer,
/// the whole body when the policy completes cut-off markup.
fn until(body: &str, closer: &str, policy: Policy) -> Option<(usize, usize)> {
    match body.find(closer) {
        Some(end) => Some((end, closer.len())),
        None => policy.complete_cut_off.then_some((body.len(), 0)),
    }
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
fn tag(body: &str, instruction: bool, policy: Policy) -> Option<Tag<'_>> {
    if !starts_tag_name(body, policy) {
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
            None if !policy.complete_cut_off => return None,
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
            match inner.find(quote) {
                Some(end) => (inner.get(..end)?, end + 2),
                None if policy.complete_cut_off => (inner, value_text.len()),
                None => return None,
            }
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

fn starts_tag_name(body: &str, policy: Policy) -> bool {
    body.starts_with(|ch: char| {
        if policy.unicode_tag_start {
            ch.is_alphabetic()
        } else {
            ch.is_ascii_alphabetic()
        }
    })
}

fn ends_tag_name(ch: char) -> bool {
    is_tag_space(ch) || matches!(ch, '/' | '>')
}

#[cfg(test)]
mod tests {
    use super::{Policy, Token, tokenize};

    const STRICT: Policy = Policy {
        complete_cut_off: false,
        unicode_tag_start: false,
        script_text: false,
        parse_other_markup: false,
    };

    fn open<'a>(name: &'a str, attributes: Vec<(&'a str, &'a str)>) -> Token<'a> {
        Token::Open {
            name,
            attributes,
            self_closing: false,
        }
    }

    #[test]
    fn cut_off_markup_completes_only_when_the_policy_says_so() {
        let complete = Policy {
            complete_cut_off: true,
            ..STRICT
        };
        for html in ["<b c=\"d", "<b c=", "<b", "</p x", "<!x", "<?x"] {
            assert_eq!(tokenize(html, STRICT), [Token::Text(html)], "{html}");
        }
        assert_eq!(
            tokenize("<b c=\"d", complete),
            [open("b", vec![("c", "d")])]
        );
        assert_eq!(tokenize("</p x", complete), [Token::Close("p")]);
        assert_eq!(tokenize("<!--x-", complete), [Token::Verbatim("<!--x-")]);
        let parsed = Policy {
            parse_other_markup: true,
            ..complete
        };
        assert_eq!(tokenize("<!--x-", parsed), [Token::Comment("x")]);
        assert_eq!(tokenize("<![CDATA[a<b", parsed), [Token::Cdata("a<b")]);
        let parsed_strict = Policy {
            parse_other_markup: true,
            ..STRICT
        };
        assert_eq!(tokenize("<!--x-", parsed_strict), [Token::Text("<!--x-")]);
    }

    #[test]
    fn tag_names_start_with_a_letter_by_policy() {
        let unicode = Policy {
            unicode_tag_start: true,
            ..STRICT
        };
        assert_eq!(tokenize("<é></é>", STRICT), [Token::Text("<é></é>")]);
        assert_eq!(
            tokenize("<é></é>", unicode),
            [open("é", Vec::new()), Token::Close("é")]
        );
    }

    #[test]
    fn bare_and_empty_attributes_have_empty_values() {
        assert_eq!(
            tokenize("<p hidden a=''>", STRICT),
            [open("p", vec![("hidden", ""), ("a", "")])]
        );
    }

    #[test]
    fn other_markup_is_verbatim_unless_parsed() {
        let html = "<!-->x--!>--><?y z?>";
        assert_eq!(
            tokenize(html, STRICT),
            [Token::Verbatim("<!-->x--!>-->"), Token::Verbatim("<?y z?>")]
        );
        let parsed = Policy {
            parse_other_markup: true,
            ..STRICT
        };
        assert_eq!(
            tokenize(html, parsed),
            [
                Token::Comment(""),
                Token::Text("x--!>-->"),
                Token::Instruction {
                    name: "y",
                    attributes: vec![("z", "")]
                }
            ]
        );
        assert_eq!(tokenize("</1>", STRICT), [Token::Text("</1>")]);
        assert_eq!(tokenize("</1>", parsed), [Token::Comment("1")]);
    }

    #[test]
    fn script_bodies_are_raw_text_by_policy() {
        let html = "<script>a<b>";
        assert_eq!(
            tokenize(html, STRICT),
            [
                open("script", Vec::new()),
                Token::Text("a"),
                open("b", Vec::new())
            ]
        );
        let script = Policy {
            script_text: true,
            ..STRICT
        };
        assert_eq!(
            tokenize(html, script),
            [open("script", Vec::new()), Token::Script("a<b>")]
        );
    }
}
