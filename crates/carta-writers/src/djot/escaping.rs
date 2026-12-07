//! Backslash escaping for Djot text and attribute values.

/// Escapes one text node (a maximal run of words and spaces). With `smart`, typographic
/// punctuation turns back into the ASCII sequences the reader recognizes.
pub(super) fn escape_text(node: &str, smart: bool) -> String {
    escape_split(node, smart, node.len()).0
}

/// Escapes `node` as one text node, split into the escaped text before and from byte `boundary`;
/// after a blank, the text from `boundary` escapes its first character as a node of its own.
pub(super) fn escape_split(node: &str, smart: bool, boundary: usize) -> (String, String) {
    let mut before = String::with_capacity(node.len());
    let mut after = String::new();
    let mut previous_escaped = false;
    let mut last = None;
    let mut chars = node.char_indices();
    while let Some((offset, character)) = chars.next() {
        let previous = last
            .replace(character)
            .filter(|&before| offset != boundary || !matches!(before, ' ' | '\t'));
        let mut ahead = chars.clone().map(|(_, character)| character);
        let next = ahead.next();
        let after_next = ahead.next();
        let out = if offset < boundary {
            &mut before
        } else {
            &mut after
        };
        let escaped = needs_escape(character, previous, next, after_next, previous_escaped);
        if escaped {
            out.push('\\');
        }
        previous_escaped = escaped;
        match (smart, character) {
            (true, '\u{2019}') => out.push('\''),
            (true, '\u{201C}') => out.push('"'),
            (true, '\u{2026}') => out.push_str("..."),
            (true, '\u{2014}') => out.push_str("---"),
            (true, '\u{2013}') => out.push_str("--"),
            _ => out.push(character),
        }
    }
    (before, after)
}

/// Whether `character` needs a backslash given its neighbours within the text node.
fn needs_escape(
    character: char,
    previous: Option<char>,
    next: Option<char>,
    after_next: Option<char>,
    previous_escaped: bool,
) -> bool {
    match character {
        '-' => next == Some('-'),
        '.' => next == Some('.') && after_next == Some('.'),
        '$' => matches!(next, Some('`') | None),
        // The escaped '$' already keeps the pair from opening math.
        '`' => previous != Some('$'),
        ':' => {
            previous.is_none_or(|before| matches!(before, ']' | '-' | '.' | '$'))
                || (previous == Some('`') && !previous_escaped)
                || next.is_some_and(|after| after != ' ')
        }
        _ => matches!(
            character,
            '!' | '"'
                | '\''
                | '*'
                | '<'
                | '>'
                | '['
                | '\\'
                | ']'
                | '^'
                | '_'
                | '`'
                | '{'
                | '|'
                | '}'
                | '~'
        ),
    }
}
