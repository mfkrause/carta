//! List-tightness, block spacing, and ordered-list numerals and delimiters.

#[cfg(any(feature = "html", feature = "docx", feature = "latex"))]
use carta_ast::Inline;
use carta_ast::{Block, ListNumberDelim, ListNumberStyle};

/// Whether each item is empty, opens with plain text, or is nothing but a tight nested list.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "latex",
        feature = "markdown",
        feature = "plain",
        feature = "typst"
    )),
    allow(dead_code)
)]
pub(crate) fn list_is_tight(items: &[Vec<Block>]) -> bool {
    let mut pending: Vec<_> = items.iter().collect();
    while let Some(item) = pending.pop() {
        match item.as_slice() {
            [] | [Block::Plain(_), ..] => {}
            [Block::BulletList(children) | Block::OrderedList(_, children)] => {
                pending.extend(children);
            }
            _ => return false,
        }
    }
    true
}

/// Whether an item's first block requires loose spacing.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "plain"
    )),
    allow(dead_code)
)]
pub(crate) fn is_loose(items: &[Vec<Block>]) -> bool {
    !list_is_tight(items)
}

/// The separator between two list items at the given layout density: a blank line when loose, a
/// single newline when tight.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "org",
        feature = "plain"
    )),
    allow(dead_code)
)]
pub(crate) fn item_separator(loose: bool) -> &'static str {
    if loose { "\n\n" } else { "\n" }
}

/// Append `text` to `out` after `separator`, a run of line breaks. Blank lines that already close
/// `out` count toward the blank lines the separator makes, the larger count winning.
#[cfg_attr(not(feature = "plain"), allow(dead_code))]
pub(crate) fn push_merging_blanks(out: &mut String, separator: &str, text: &str) {
    push_after_closing(out, closing_newlines(out), separator, text);
}

/// Append `text` to `out` after `separator` as [`push_merging_blanks`] does, taking `closing` as
/// the count of blank lines that close `out`. A closing line need not be empty: a block quote's
/// bare `>` line counts as a blank line.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "plain"
    )),
    allow(dead_code)
)]
pub(crate) fn push_after_closing(out: &mut String, closing: usize, separator: &str, text: &str) {
    let blank_lines = separator.len().saturating_sub(1).max(closing);
    for _ in closing..=blank_lines {
        out.push('\n');
    }
    out.push_str(text);
}

/// Rendered block text with how it meets the text around it.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "plain"
    )),
    allow(dead_code)
)]
#[derive(Debug, Default)]
pub(crate) struct BlockText {
    pub(crate) text: String,
    /// How many lines closing `text` stand for blank lines, a block quote's bare `>` lines
    /// included, which merge with the blank line after it (see [`push_after_closing`]).
    pub(crate) closing: usize,
    /// Whether `text` opens with the empty line left where a paragraph's opening space broke,
    /// which any line above it absorbs.
    #[cfg_attr(
        not(any(feature = "commonmark", feature = "gfm", feature = "markdown")),
        allow(dead_code)
    )]
    pub(crate) soft_opening: bool,
}

#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "plain"
    )),
    allow(dead_code)
)]
impl BlockText {
    /// Text closed by the line breaks it ends with.
    pub(crate) fn new(text: String) -> Self {
        Self::closed_by(text, 0)
    }

    /// Text closed by the line breaks it ends with or by `nested`, the closing of the content it
    /// ends with, whichever is more.
    pub(crate) fn closed_by(text: String, nested: usize) -> Self {
        Self {
            closing: closing_newlines(&text).max(nested),
            text,
            soft_opening: false,
        }
    }

    /// Append `part` after `separator` as [`push_after_closing`] places it, taking its closing.
    pub(crate) fn push(&mut self, separator: &str, part: &Self) {
        push_after_closing(&mut self.text, self.closing, separator, &part.text);
        self.closing = part.closing;
    }

    /// Join parts with `separator` between each pair, closed as the last part is.
    #[cfg_attr(
        not(any(feature = "commonmark", feature = "gfm", feature = "markdown")),
        allow(dead_code)
    )]
    pub(crate) fn join(parts: Vec<Self>, separator: &str) -> Self {
        let mut parts = parts.into_iter();
        let mut out = parts.next().unwrap_or_default();
        for part in parts {
            out.push(separator, &part);
        }
        out
    }
}

/// The count of line breaks closing `text`.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "plain"
    )),
    allow(dead_code)
)]
pub(crate) fn closing_newlines(text: &str) -> usize {
    text.len() - text.trim_end_matches('\n').len()
}

/// Join rendered parts with `separator` as [`push_merging_blanks`] places it between each pair.
#[cfg_attr(not(feature = "plain"), allow(dead_code))]
pub(crate) fn join_merging_blanks(parts: &[String], separator: &str) -> String {
    let mut out = String::new();
    for (index, part) in parts.iter().enumerate() {
        if index == 0 {
            out.push_str(part);
        } else {
            push_merging_blanks(&mut out, separator, part);
        }
    }
    out
}

/// Make `out` close with at least `count` blank lines (line breaks after its last text).
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "plain"
    )),
    allow(dead_code)
)]
pub(crate) fn close_with_blank_lines(out: &mut String, count: usize) {
    for _ in closing_newlines(out)..count {
        out.push('\n');
    }
}

/// Whether rendered text holds nothing but the blank lines a block leaves after itself.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "plain"
    )),
    allow(dead_code)
)]
pub(crate) fn is_blank_lines(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte == b'\n')
}

/// Join already-rendered blocks with the document's default blank-line spacing, dropping blocks that
/// produced no output. A [`Block::Plain`] contributes only a single newline (not a blank line)
/// before the next visible block when a raw block that rendered empty falls between them. An empty
/// opening paragraph leaves an empty first line before the next visible block.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "plain"
    )),
    allow(dead_code)
)]
pub(crate) fn join_loose(rendered: Vec<(&Block, BlockText)>) -> BlockText {
    let mut out = String::new();
    let mut closing = 0;
    let mut previous_was_plain: Option<bool> = None;
    let mut dropped_raw_since_previous = false;
    for (block, part) in rendered {
        let text = part.text;
        if text.is_empty() {
            match previous_was_plain {
                Some(_) => dropped_raw_since_previous |= matches!(block, Block::RawBlock(..)),
                None if matches!(block, Block::Plain(_) | Block::Para(_)) => {
                    previous_was_plain = Some(false);
                }
                None => {}
            }
            continue;
        }
        if is_blank_lines(&text) {
            // Blank lines with no text before them vanish; after text they merge with its own.
            if previous_was_plain.is_some() && !out.is_empty() {
                for _ in closing..text.len() {
                    out.push('\n');
                }
                closing = closing.max(text.len());
            }
            continue;
        }
        if let Some(was_plain) = previous_was_plain {
            let separator = if was_plain && dropped_raw_since_previous {
                "\n"
            } else {
                "\n\n"
            };
            push_after_closing(&mut out, closing, separator, &text);
        } else {
            out.push_str(&text);
        }
        closing = part.closing;
        previous_was_plain = Some(matches!(block, Block::Plain(_)));
        dropped_raw_since_previous = false;
    }
    BlockText {
        text: out,
        closing,
        soft_opening: false,
    }
}

/// Wrap an ordered-list numeral in its delimiter: `n.`, `n)`, or `(n)`.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "latex",
        feature = "man",
        feature = "markdown",
        feature = "plain",
        feature = "rst",
        feature = "rtf"
    )),
    allow(dead_code)
)]
pub(crate) fn wrap_delim(numeral: &str, delim: ListNumberDelim) -> String {
    match delim {
        ListNumberDelim::DefaultDelim | ListNumberDelim::Period => format!("{numeral}."),
        ListNumberDelim::OneParen => format!("{numeral})"),
        ListNumberDelim::TwoParens => format!("({numeral})"),
    }
}

/// The leading marker for the item at `offset` in an ordered list that starts at `start`: its number
/// in the list's numeral style, wrapped in the list's delimiter. An alphabetic list that starts
/// below 1 counts from `a`, since no letter stands for a non-positive number.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "man",
        feature = "markdown",
        feature = "plain",
        feature = "rst",
        feature = "rtf"
    )),
    allow(dead_code)
)]
pub(crate) fn ordered_marker(
    start: i64,
    offset: usize,
    style: ListNumberStyle,
    delim: ListNumberDelim,
) -> String {
    let first = match style {
        ListNumberStyle::LowerAlpha | ListNumberStyle::UpperAlpha => start.max(1),
        _ => start,
    };
    let number = first.saturating_add(super::offset_as_i64(offset));
    wrap_delim(&numeral(number, style), delim)
}

/// The spaces per tab stop when the writer options set none.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "plain"
    )),
    allow(dead_code)
)]
pub(crate) const DEFAULT_TAB_STOP: usize = 4;

/// The field an ordered-list marker is padded to: one space past the marker, at least four
/// columns, and at least one tab stop.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "plain"
    )),
    allow(dead_code)
)]
pub(crate) fn ordered_field(marker: &str, tab_stop: usize) -> usize {
    (marker.chars().count() + 1).max(4).max(tab_stop)
}

/// Left-align a marker in a field of the given character width by appending spaces. A marker
/// already at or past the field width is returned unpadded, so no field width can make this fail.
#[cfg_attr(
    not(any(
        feature = "gfm",
        feature = "markdown",
        feature = "plain",
        feature = "rst"
    )),
    allow(dead_code)
)]
pub(crate) fn pad_marker(marker: &str, field: usize) -> String {
    let padding = field.saturating_sub(marker.chars().count());
    let mut out = String::with_capacity(marker.len() + padding);
    out.push_str(marker);
    out.push_str(&" ".repeat(padding));
    out
}

/// Render a number in a list's numeral style.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "latex",
        feature = "man",
        feature = "markdown",
        feature = "plain",
        feature = "rst",
        feature = "rtf"
    )),
    allow(dead_code)
)]
pub(crate) fn numeral(number: i64, style: ListNumberStyle) -> String {
    match style {
        ListNumberStyle::DefaultStyle | ListNumberStyle::Decimal | ListNumberStyle::Example => {
            number.to_string()
        }
        ListNumberStyle::LowerAlpha => alpha(number, false),
        ListNumberStyle::UpperAlpha => alpha(number, true),
        ListNumberStyle::LowerRoman => roman(number, false),
        ListNumberStyle::UpperRoman => roman(number, true),
    }
}

/// Whether `text` reads as an ordered-list marker: a number (see [`is_list_number`]) closed by
/// `.` or `)`, or enclosed in parentheses.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "plain"
    )),
    allow(dead_code)
)]
pub(crate) fn is_ordered_marker(text: &str) -> bool {
    let number = match text.strip_prefix('(') {
        Some(rest) => rest.strip_suffix(')'),
        None => text.strip_suffix('.').or_else(|| text.strip_suffix(')')),
    };
    number.is_some_and(is_list_number)
}

/// Whether `number` is the numbering part of an ordered-list marker: decimal digits, a single
/// letter, a roman numeral, `#`, or an `@` example label.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "plain"
    )),
    allow(dead_code)
)]
pub(crate) fn is_list_number(number: &str) -> bool {
    match number.as_bytes() {
        [] => false,
        [b'#'] => true,
        [b'@', label @ ..] => label
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')),
        [letter] if letter.is_ascii_alphabetic() => true,
        digits => digits.iter().all(u8::is_ascii_digit) || is_roman_numeral(number),
    }
}

/// Whether `text` is a roman numeral in a single letter case: its value groups in descending
/// order, each subtractive pair and each five-valued letter at most once.
#[cfg_attr(
    not(any(
        feature = "asciidoc",
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "plain"
    )),
    allow(dead_code)
)]
pub(crate) fn is_roman_numeral(text: &str) -> bool {
    const GROUPS: [(&str, bool); 13] = [
        ("m", true),
        ("cm", false),
        ("d", false),
        ("cd", false),
        ("c", true),
        ("xc", false),
        ("l", false),
        ("xl", false),
        ("x", true),
        ("ix", false),
        ("v", false),
        ("iv", false),
        ("i", true),
    ];
    let lower = text.to_ascii_lowercase();
    if text != lower && text != text.to_ascii_uppercase() {
        return false;
    }
    let mut rest = lower.as_str();
    for (group, repeats) in GROUPS {
        while let Some(tail) = rest.strip_prefix(group) {
            rest = tail;
            if !repeats {
                break;
            }
        }
    }
    !text.is_empty() && rest.is_empty()
}

/// Alphabetic numeral that cycles through the 26 letters (1 -> a, 26 -> z, 27 -> a), so every
/// marker stays a single letter that reads back as an alphabetic list item.
pub(crate) fn alpha(number: i64, upper: bool) -> String {
    let base = if upper { b'A' } else { b'a' };
    let index = u8::try_from(number.saturating_sub(1).rem_euclid(26)).unwrap_or(0);
    char::from(base + index).to_string()
}

/// Roman numeral for a number in `1..=3999`, the range the subtractive notation covers. Anything
/// outside that range falls back to the decimal form; besides having no conventional Roman
/// spelling, such numbers would need one repeated `m` per thousand, so the fallback also caps the
/// numeral at a handful of characters no matter the input.
pub(crate) fn roman(number: i64, upper: bool) -> String {
    const UNITS: [(i64, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    if !(1..=3999).contains(&number) {
        return number.to_string();
    }
    let mut remaining = number;
    let mut out = String::new();
    for (value, symbol) in UNITS {
        while remaining >= value {
            out.push_str(symbol);
            remaining -= value;
        }
    }
    if upper { out.to_uppercase() } else { out }
}

#[cfg(any(feature = "html", feature = "docx", feature = "latex"))]
/// A list item is a task-list entry when its first block opens with a ballot-box character followed
/// by a space; the boolean reports whether the box is checked.
pub(crate) fn checkbox_state(item: &[Block]) -> Option<bool> {
    let (Block::Plain(inlines) | Block::Para(inlines)) = item.first()? else {
        return None;
    };
    let [Inline::Str(marker), Inline::Space, ..] = inlines.as_slice() else {
        return None;
    };
    match marker.as_str() {
        "\u{2610}" => Some(false),
        "\u{2612}" => Some(true),
        _ => None,
    }
}

#[cfg(any(feature = "docx", feature = "latex"))]
/// A task item's blocks with the leading ballot-box glyph and the space after it removed from the
/// first paragraph, so the checkbox does not double as both the marker and inline text.
pub(crate) fn strip_checkbox(item: &[Block]) -> Vec<Block> {
    let mut blocks = item.to_vec();
    if let Some(Block::Plain(inlines) | Block::Para(inlines)) = blocks.first_mut() {
        let cut = inlines.len().min(2);
        inlines.drain(..cut);
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;
    use carta_ast::{Format, Inline};

    #[test]
    fn numeral_renders_every_style() {
        assert_eq!(numeral(5, ListNumberStyle::Decimal), "5");
        assert_eq!(numeral(5, ListNumberStyle::DefaultStyle), "5");
        assert_eq!(numeral(5, ListNumberStyle::Example), "5");
        assert_eq!(numeral(1, ListNumberStyle::LowerAlpha), "a");
        assert_eq!(numeral(26, ListNumberStyle::LowerAlpha), "z");
        assert_eq!(numeral(27, ListNumberStyle::LowerAlpha), "a");
        assert_eq!(numeral(1, ListNumberStyle::UpperAlpha), "A");
        assert_eq!(numeral(28, ListNumberStyle::UpperAlpha), "B");
        assert_eq!(numeral(4, ListNumberStyle::LowerRoman), "iv");
        assert_eq!(numeral(9, ListNumberStyle::LowerRoman), "ix");
        assert_eq!(numeral(2024, ListNumberStyle::UpperRoman), "MMXXIV");
    }

    #[test]
    fn ordered_marker_shapes() {
        for marker in [
            "2.", "10)", "(1)", "b)", "(B)", "iv.", "xcx.", "MCMXCIV)", "#.", "(#)", "@.", "(@a)",
        ] {
            assert!(is_ordered_marker(marker), "{marker}");
        }
        for word in [
            "ab.", "Iv.", "vix.", "(a.)", "1.)", "(1.", "()", ".", "\u{e9}.",
        ] {
            assert!(!is_ordered_marker(word), "{word}");
        }
    }

    #[test]
    fn numeral_non_positive_falls_back_to_decimal() {
        assert_eq!(roman(0, false), "0");
        assert_eq!(roman(-1, true), "-1");
    }

    #[test]
    fn roman_out_of_range_falls_back_to_decimal() {
        assert_eq!(roman(3999, false), "mmmcmxcix");
        assert_eq!(roman(4000, false), "4000");
        assert_eq!(roman(i64::MAX, true), i64::MAX.to_string());
    }

    #[test]
    fn pad_marker_left_aligns_within_field() {
        assert_eq!(pad_marker("3.", 4), "3.  ");
        assert_eq!(pad_marker("iv)", 3), "iv)");
        assert_eq!(pad_marker("long-marker", 4), "long-marker");
        assert_eq!(pad_marker("", 2), "  ");
    }

    #[test]
    fn wrap_delim_and_marker() {
        assert_eq!(wrap_delim("3", ListNumberDelim::Period), "3.");
        assert_eq!(wrap_delim("3", ListNumberDelim::DefaultDelim), "3.");
        assert_eq!(wrap_delim("3", ListNumberDelim::OneParen), "3)");
        assert_eq!(wrap_delim("3", ListNumberDelim::TwoParens), "(3)");
        assert_eq!(
            ordered_marker(2, 0, ListNumberStyle::LowerRoman, ListNumberDelim::OneParen),
            "ii)"
        );
        assert_eq!(
            ordered_marker(-2, 2, ListNumberStyle::Decimal, ListNumberDelim::Period),
            "0."
        );
        assert_eq!(
            ordered_marker(-2, 2, ListNumberStyle::LowerAlpha, ListNumberDelim::Period),
            "c."
        );
        assert_eq!(
            ordered_marker(
                i64::MIN,
                0,
                ListNumberStyle::UpperAlpha,
                ListNumberDelim::Period
            ),
            "A."
        );
    }

    #[test]
    fn tightness_and_separators() {
        let tight = vec![vec![Block::Plain(vec![])], vec![]];
        let loose = vec![vec![Block::Para(vec![])]];
        assert!(list_is_tight(&tight));
        assert!(!is_loose(&tight));
        assert!(is_loose(&loose));
        assert!(list_is_tight(&[vec![Block::BulletList(tight.clone())]]));
        assert!(!list_is_tight(&[vec![Block::BulletList(loose)]]));
        assert!(!list_is_tight(&[vec![
            Block::BulletList(tight.clone()),
            Block::Plain(vec![])
        ]]));
        assert!(list_is_tight(&[vec![
            Block::Plain(vec![]),
            Block::Para(vec![])
        ]]));
        assert!(!list_is_tight(&[vec![Block::CodeBlock(
            Box::default(),
            "x".into()
        )]]));
        assert_eq!(item_separator(true), "\n\n");
        assert_eq!(item_separator(false), "\n");
    }

    #[test]
    fn join_loose_spaces_blocks() {
        let plain = |text: &str| Block::Plain(vec![Inline::Str(text.into())]);
        let empty_para = Block::Para(Vec::new());
        let raw = Block::RawBlock(Format("latex".into()), "x".into());
        let (a, b) = (plain("a"), plain("b"));
        let join = |blocks: &[(&Block, &str)]| {
            join_loose(
                blocks
                    .iter()
                    .map(|(block, text)| (*block, BlockText::new((*text).to_owned())))
                    .collect(),
            )
            .text
        };
        assert_eq!(join(&[(&a, "a"), (&empty_para, ""), (&b, "b")]), "a\n\nb");
        assert_eq!(join(&[(&a, "a"), (&raw, ""), (&b, "b")]), "a\nb");
        assert_eq!(join(&[(&empty_para, ""), (&b, "b")]), "\n\nb");
        assert_eq!(join(&[(&raw, ""), (&b, "b")]), "b");
    }

    #[cfg(feature = "plain")]
    #[test]
    fn merging_blanks_keeps_the_larger_gap() {
        // Each newline closing the text already counts as one blank line below it.
        let push = |out: &str, separator: &str| {
            let mut out = out.to_owned();
            push_merging_blanks(&mut out, separator, "b");
            out
        };
        assert_eq!(push("x", "\n\n"), "x\n\nb");
        assert_eq!(push("x\n", "\n\n"), "x\n\nb");
        assert_eq!(push("x\n\n", "\n\n"), "x\n\n\nb");
        assert_eq!(push("x\n\n", "\n"), "x\n\n\nb");
        let parts = ["a\n".to_owned(), "b".to_owned(), "c".to_owned()];
        assert_eq!(join_merging_blanks(&parts, "\n"), "a\n\nb\nc");
    }
}
