//! Shared text-writer helpers, re-exported through `crate::common`.
#![allow(unused_imports)]

mod dimensions;
mod fill;
mod html_attr;
#[cfg(feature = "html")]
pub(crate) mod html_tokens;
mod lists;
#[cfg(any(feature = "odt", feature = "epub"))]
mod metadata;
mod notes;
#[cfg(any(feature = "plain", feature = "markdown", feature = "gfm"))]
mod table_layout;
mod tables;
mod uri;
mod width;

pub(crate) use dimensions::*;
pub(crate) use fill::*;
pub(crate) use html_attr::*;
pub(crate) use lists::*;
#[cfg(any(feature = "odt", feature = "epub"))]
pub(crate) use metadata::*;
pub(crate) use notes::*;
#[cfg(any(feature = "plain", feature = "markdown", feature = "gfm"))]
pub(crate) use table_layout::*;
pub(crate) use tables::*;
pub(crate) use uri::*;
pub(crate) use width::*;

use carta_ast::QuoteType;

/// Whether `ch` is a whitespace control or a Unicode space separator; the next-line control and the
/// line and paragraph separators are not spaces here.
#[cfg_attr(
    not(any(
        feature = "html",
        feature = "plain",
        feature = "docbook",
        feature = "man",
        feature = "jira",
        feature = "typst",
        feature = "docx",
        feature = "odt",
        feature = "rtf",
        feature = "latex"
    )),
    allow(dead_code)
)]
pub(crate) fn is_space(ch: char) -> bool {
    matches!(
        ch,
        '\t'..='\r'
            | ' '
            | '\u{00a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
    )
}

/// A run without the spaces and soft breaks at its edges.
#[cfg_attr(not(any(feature = "asciidoc", feature = "odt")), allow(dead_code))]
pub(crate) fn trim_surrounding_space(inlines: &[carta_ast::Inline]) -> &[carta_ast::Inline] {
    use carta_ast::Inline;
    let blank = |inline: &Inline| matches!(inline, Inline::Space | Inline::SoftBreak);
    let start = inlines
        .iter()
        .position(|inline| !blank(inline))
        .unwrap_or(inlines.len());
    let end = inlines
        .iter()
        .rposition(|inline| !blank(inline))
        .map_or(start, |last| last + 1);
    inlines.get(start..end).unwrap_or_default()
}

/// Hold each breakable space before a lone block marker in a finished inline sequence.
/// The marker would open a list or quote at the start of a continuation line, so a space held is
/// one followed by a lone `-`, `+`, `1.`, or `1)` and then another breakable space. With
/// `bare_symbols`, for output that leaves them unescaped, `*` and any word that opens with `>`
/// count too; with `nested`, inside a list item or definition, any ordered-list marker does. A
/// soft break is breakable unless `preserve_softs`. Run it over the whole sequence: a space and
/// its marker may come from different nested containers.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "plain"
    )),
    allow(dead_code)
)]
pub(crate) fn hold_block_markers(
    pieces: &mut [Piece],
    bare_symbols: bool,
    nested: bool,
    preserve_softs: bool,
) {
    let breakable = |piece: Option<&Piece>| match piece {
        Some(Piece::Space) => true,
        Some(Piece::Soft) => !preserve_softs,
        _ => false,
    };
    for index in 0..pieces.len() {
        let marker = matches!(
            pieces.get(index + 1),
            Some(Piece::Text(text)) if *text == "-" || *text == "+" || *text == "1." || *text == "1)"
                || (bare_symbols && (*text == "*" || text.starts_with('>')))
                || (nested && is_ordered_marker(text))
        );
        if marker
            && breakable(pieces.get(index))
            && breakable(pieces.get(index + 2))
            && let Some(piece) = pieces.get_mut(index)
        {
            *piece = Piece::text(" ");
        }
    }
}

/// Whether inline content holds a hard line break outside its notes.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "docbook"
    )),
    allow(dead_code)
)]
pub(crate) fn has_line_break(inlines: &[carta_ast::Inline]) -> bool {
    use carta_ast::Inline;
    inlines.iter().any(|inline| match inline {
        Inline::LineBreak => true,
        Inline::Emph(children)
        | Inline::Underline(children)
        | Inline::Strong(children)
        | Inline::Strikeout(children)
        | Inline::Superscript(children)
        | Inline::Subscript(children)
        | Inline::SmallCaps(children)
        | Inline::Quoted(_, children)
        | Inline::Cite(_, children)
        | Inline::Link(_, children, _)
        | Inline::Image(_, children, _)
        | Inline::Span(_, children) => has_line_break(children),
        _ => false,
    })
}

/// Whether inline content holds a hard line break outside its notes and image descriptions.
#[cfg_attr(
    not(any(feature = "plain", feature = "markdown", feature = "gfm")),
    allow(dead_code)
)]
pub(crate) fn has_line_break_outside_images(inlines: &[carta_ast::Inline]) -> bool {
    use carta_ast::Inline;
    let mut pending = vec![inlines];
    while let Some(inlines) = pending.pop() {
        for inline in inlines {
            match inline {
                Inline::LineBreak => return true,
                Inline::Emph(children)
                | Inline::Strong(children)
                | Inline::Underline(children)
                | Inline::Strikeout(children)
                | Inline::SmallCaps(children)
                | Inline::Superscript(children)
                | Inline::Subscript(children)
                | Inline::Quoted(_, children)
                | Inline::Span(_, children)
                | Inline::Link(_, children, _)
                | Inline::Cite(_, children) => pending.push(children),
                _ => {}
            }
        }
    }
    false
}

/// Whether `inlines` hold a space or soft break at any depth outside notes.
#[cfg_attr(
    not(any(feature = "mediawiki", feature = "rst", feature = "typst")),
    allow(dead_code)
)]
pub(crate) fn has_space(inlines: &[carta_ast::Inline]) -> bool {
    use carta_ast::Inline;
    let mut pending = vec![inlines];
    while let Some(inlines) = pending.pop() {
        for inline in inlines {
            match inline {
                Inline::Space | Inline::SoftBreak => return true,
                Inline::Emph(children)
                | Inline::Strong(children)
                | Inline::Underline(children)
                | Inline::Strikeout(children)
                | Inline::SmallCaps(children)
                | Inline::Superscript(children)
                | Inline::Subscript(children)
                | Inline::Quoted(_, children)
                | Inline::Span(_, children)
                | Inline::Link(_, children, _)
                | Inline::Image(_, children, _) => pending.push(children),
                _ => {}
            }
        }
    }
    false
}

/// The open and close smart-quote glyphs for a quote kind.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "dokuwiki",
        feature = "epub",
        feature = "gfm",
        feature = "html",
        feature = "latex",
        feature = "markdown",
        feature = "mediawiki",
        feature = "org",
        feature = "plain",
        feature = "rst",
        feature = "rtf"
    )),
    allow(dead_code)
)]
pub(crate) fn quote_marks(kind: &QuoteType) -> (char, char) {
    match kind {
        QuoteType::SingleQuote => ('\u{2018}', '\u{2019}'),
        QuoteType::DoubleQuote => ('\u{201c}', '\u{201d}'),
    }
}

/// Flatten inlines to plain text like [`carta_ast::to_plain_text`], except that each quote span keeps
/// its smart-quote glyphs around its text.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "docx",
        feature = "epub",
        feature = "gfm",
        feature = "html",
        feature = "jira",
        feature = "latex",
        feature = "markdown",
        feature = "mediawiki",
        feature = "rst",
        feature = "typst"
    )),
    allow(dead_code)
)]
pub(crate) fn plain_text_with_quotes(inlines: &[carta_ast::Inline]) -> String {
    use carta_ast::Inline;
    let mut out = String::new();
    let mut pending = vec![(inlines.iter(), None)];
    while let Some((inlines, close)) = pending.last_mut() {
        let Some(inline) = inlines.next() else {
            if let Some(close) = *close {
                out.push(close);
            }
            pending.pop();
            continue;
        };
        match inline {
            Inline::Str(text) | Inline::Code(_, text) | Inline::Math(_, text) => out.push_str(text),
            Inline::Space | Inline::SoftBreak | Inline::LineBreak => out.push(' '),
            Inline::Quoted(kind, children) => {
                let (open, close) = quote_marks(kind);
                out.push(open);
                pending.push((children.iter(), Some(close)));
            }
            Inline::Emph(children)
            | Inline::Underline(children)
            | Inline::Strong(children)
            | Inline::Strikeout(children)
            | Inline::Superscript(children)
            | Inline::Subscript(children)
            | Inline::SmallCaps(children)
            | Inline::Cite(_, children)
            | Inline::Link(_, children, _)
            | Inline::Image(_, children, _)
            | Inline::Span(_, children) => pending.push((children.iter(), None)),
            Inline::RawInline(..) | Inline::Note(_) => {}
        }
    }
    out
}

/// The ASCII rendering of a Unicode smart-punctuation character: the form a `smart`-enabled writer
/// emits so the text round-trips through a non-Unicode reader. Returns `None` for any other char.
/// Curly quotes collapse to straight quotes, en/em dashes to `--`/`---`, and the ellipsis to `...`.
#[cfg_attr(not(any(feature = "plain", feature = "rst")), allow(dead_code))]
pub(crate) fn ascii_punctuation(ch: char) -> Option<&'static str> {
    Some(match ch {
        '\u{2018}' | '\u{2019}' => "'",
        '\u{201c}' | '\u{201d}' => "\"",
        '\u{2013}' => "--",
        '\u{2014}' => "---",
        '\u{2026}' => "...",
        _ => return None,
    })
}

/// Convert a zero-based item offset to the signed step added to a list's start number, saturating an
/// out-of-range offset rather than overflowing.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "org",
        feature = "plain",
        feature = "rst",
        feature = "rtf"
    )),
    allow(dead_code)
)]
pub(crate) fn offset_as_i64(offset: usize) -> i64 {
    i64::try_from(offset).unwrap_or(i64::MAX)
}

/// Byte length of the longest prefix of `text` that contains no trigger byte, per `is_trigger`. An
/// escaper copies this prefix verbatim and resumes its per-character work at the first trigger.
///
/// `is_trigger` must classify bytes so the returned length always falls on a `char` boundary: match
/// only ASCII bytes (`< 0x80`), or, for an escaper that acts on non-ASCII input, additionally
/// treat *every* byte `>= 0x80` as a trigger. Under that contract the first trigger byte is either an
/// ASCII byte or the leading byte of a multibyte character, never a continuation byte.
pub(crate) fn clean_prefix_len(text: &str, is_trigger: impl Fn(u8) -> bool) -> usize {
    text.as_bytes()
        .iter()
        .position(|&byte| is_trigger(byte))
        .unwrap_or(text.len())
}

/// How a raw-passthrough payload's trailing newlines are handled before emission.
#[derive(Clone, Copy)]
pub(crate) enum RawTrim {
    /// Emit the payload verbatim.
    #[cfg_attr(not(feature = "rtf"), allow(dead_code))]
    Keep,
    /// Drop a single trailing newline.
    #[cfg_attr(not(feature = "asciidoc"), allow(dead_code))]
    DropOne,
    /// Drop every trailing newline.
    #[cfg_attr(not(any(feature = "dokuwiki", feature = "rtf")), allow(dead_code))]
    DropAll,
}

/// Emit a raw block or inline payload only when its format names this writer's token, otherwise drop
/// it. Recognition is case-insensitive. The trailing-newline policy is the writer's own.
#[cfg_attr(
    not(any(feature = "asciidoc", feature = "dokuwiki", feature = "rtf")),
    allow(dead_code)
)]
pub(crate) fn raw_passthrough(
    format: &carta_ast::Format,
    text: &str,
    token: &str,
    trim: RawTrim,
) -> String {
    if !format.0.eq_ignore_ascii_case(token) {
        return String::new();
    }
    match trim {
        RawTrim::Keep => text.to_owned(),
        RawTrim::DropOne => text.strip_suffix('\n').unwrap_or(text).to_owned(),
        RawTrim::DropAll => text.trim_end_matches('\n').to_owned(),
    }
}

/// Whether a code block carries both the program language and literate presentation classes.
#[cfg(any(
    feature = "html",
    feature = "latex",
    feature = "markdown",
    feature = "gfm",
    feature = "rst",
    feature = "plain"
))]
pub(crate) fn is_literate_code(attr: &carta_ast::Attr) -> bool {
    ["haskell", "literate"]
        .iter()
        .all(|wanted| attr.classes.iter().any(|class| class == wanted))
}

/// Prefix literal program lines without padding a leading empty line.
#[cfg(any(
    feature = "markdown",
    feature = "gfm",
    feature = "rst",
    feature = "plain"
))]
pub(crate) fn literate_tracks(text: &str) -> String {
    let body = quote_block(text);
    match body.strip_prefix("> \n") {
        Some(rest) => format!(">\n{rest}"),
        None => body,
    }
}

/// Whether a block's rendering opens with paragraph, line block, or code block lines (directly or
/// as the first block of a bare div), so that empty lines leading them merge into a line above it.
#[cfg(any(
    feature = "commonmark",
    feature = "markdown",
    feature = "gfm",
    feature = "plain"
))]
pub(crate) fn opens_with_text_lines(block: &carta_ast::Block) -> bool {
    use carta_ast::Block;
    let mut current = block;
    loop {
        match current {
            Block::CodeBlock(..) | Block::Para(_) | Block::Plain(_) | Block::LineBlock(_) => {
                return true;
            }
            Block::Div(_, children) => match children.first() {
                Some(first) => current = first,
                None => return false,
            },
            _ => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_marker_needs_a_break_after_it() {
        let held = |pieces: &[Piece], bare_symbols: bool, nested: bool| {
            let mut pieces = pieces.to_vec();
            hold_block_markers(&mut pieces, bare_symbols, nested, false);
            matches!(pieces.get(1), Some(Piece::Text(text)) if *text == " ")
        };
        let line = |marker: &str, after: Piece| {
            vec![
                Piece::text("a"),
                Piece::Space,
                Piece::text(marker),
                after,
                Piece::text("b"),
            ]
        };
        assert!(held(&line("1.", Piece::Space), false, false));
        assert!(held(&line("-", Piece::Soft), false, false));
        assert!(!held(&line("*", Piece::Space), false, false));
        assert!(held(&line("*", Piece::Space), true, false));
        assert!(held(&line(">x", Piece::Space), true, false));
        assert!(!held(&line(">x", Piece::Space), false, false));
        assert!(!held(&line("*x", Piece::Space), true, false));
        assert!(!held(&line("1.", Piece::text("x")), false, false));
        assert!(!held(&line("2.", Piece::Space), false, false));
        assert!(held(&line("2.", Piece::Space), false, true));
        assert!(held(&line("(iv)", Piece::Space), false, true));
        assert!(!held(&line("ab.", Piece::Space), false, true));
        assert!(!held(&line("-", Piece::Space)[..3], false, false));
        let mut preserved = vec![Piece::Space, Piece::text("-"), Piece::Soft, Piece::Space];
        hold_block_markers(&mut preserved, false, false, true);
        assert!(matches!(preserved.first(), Some(Piece::Space)));
    }

    #[test]
    fn offset_conversion_saturates() {
        assert_eq!(offset_as_i64(0), 0);
        assert_eq!(offset_as_i64(7), 7);
        assert_eq!(offset_as_i64(usize::MAX), i64::MAX);
    }

    #[test]
    fn quote_marks_per_kind() {
        assert_eq!(
            quote_marks(&QuoteType::SingleQuote),
            ('\u{2018}', '\u{2019}')
        );
        assert_eq!(
            quote_marks(&QuoteType::DoubleQuote),
            ('\u{201c}', '\u{201d}')
        );
    }
}
