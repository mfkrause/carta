//! Block and inline helpers shared by the Markdown-family writer engines. Both the `CommonMark`
//! engine and the multi-dialect Markdown engine render these constructs identically, so the layout
//! and escaping logic lives here once.

use carta_ast::{Attr, Block, Format, Inline, Target};
use carta_core::{Extension, Extensions};

use crate::common::{Piece, display_width, is_list_number, is_space, is_uri, label_escapes_to};
use crate::entities::entity_value;

mod layout;

pub(crate) use layout::*;

/// What an emoji span (a bare `emoji` class around a single string) writes in place of a span.
pub(crate) enum EmojiText<'a> {
    /// The `:name:` shortcode, written verbatim.
    Shortcode(String),
    /// The emoji itself, written as running text.
    Glyph(&'a Inline),
}

/// The text an emoji span renders as: its shortcode when `extensions` admit them and the span
/// names one, otherwise its string. `None` for any other span.
pub(crate) fn emoji_text<'a>(
    attr: &Attr,
    inlines: &'a [Inline],
    extensions: Extensions,
) -> Option<EmojiText<'a>> {
    let [glyph @ Inline::Str(_)] = inlines else {
        return None;
    };
    if !attr.id.is_empty() || attr.classes.len() != 1 || attr.classes.first()? != "emoji" {
        return None;
    }
    let name = attr
        .attributes
        .iter()
        .find_map(|(key, value)| (key == "data-emoji").then_some(value));
    Some(match name {
        Some(name) if extensions.contains(Extension::Emoji) => {
            EmojiText::Shortcode(format!(":{name}:"))
        }
        _ => EmojiText::Glyph(glyph),
    })
}

/// Render a wiki link only when its syntax can retain all link content and metadata.
pub(crate) fn wiki_link(
    attr: &Attr,
    inlines: &[Inline],
    target: &Target,
    extensions: Extensions,
) -> Option<String> {
    let after_pipe = extensions.contains(Extension::WikilinksTitleAfterPipe);
    if (!after_pipe && !extensions.contains(Extension::WikilinksTitleBeforePipe))
        || !attr.id.is_empty()
        || !attr.attributes.is_empty()
        || attr.classes.len() != 1
        || attr.classes.first().is_none_or(|class| class != "wikilink")
        || !target.title.is_empty()
        || inlines
            .iter()
            .any(|inline| !matches!(inline, Inline::Str(_) | Inline::Space))
    {
        return None;
    }
    let label = carta_ast::to_plain_text(inlines).replace('&', "&amp;");
    let destination = target.url.as_str();
    if [label.as_str(), destination]
        .iter()
        .any(|part| part.contains("]]") || part.contains(['\n', '\r', '\t']))
    {
        return None;
    }
    let first = if after_pipe {
        destination
    } else {
        label.as_str()
    };
    if first.contains('|') || first.starts_with('[') {
        return None;
    }
    if label == destination && !label.is_empty() {
        Some(format!("[[{destination}]]"))
    } else if after_pipe {
        Some(format!("[[{destination}|{label}]]"))
    } else {
        Some(format!("[[{label}|{destination}]]"))
    }
}

/// Whether an HTML comment must separate two consecutive blocks so the second is not absorbed into
/// the first: two lists of the same kind (definition lists included) would merge into one, and an
/// indented code block following a list would read as a continuation of the final item.
pub(crate) fn needs_separator(previous: &Block, current: &Block) -> bool {
    match (previous, current) {
        (Block::BulletList(_), Block::BulletList(_))
        | (Block::OrderedList(..), Block::OrderedList(..))
        | (Block::DefinitionList(_), Block::DefinitionList(_)) => true,
        (
            Block::BulletList(_) | Block::OrderedList(..) | Block::DefinitionList(_),
            Block::CodeBlock(attr, _),
        ) => attr_is_empty(attr),
        _ => false,
    }
}

/// The raw HTML comment written between a math node and a following text that opens with a digit.
/// It keeps the dollar-math rule from reading the closing `$` as text; `None` when no comment is
/// needed. Only ASCII digits count.
pub(crate) fn math_digit_separator(inline: &Inline, next: Option<&Inline>) -> Option<Inline> {
    let digit_follows =
        matches!(next, Some(Inline::Str(text)) if text.starts_with(|ch: char| ch.is_ascii_digit()));
    (matches!(inline, Inline::Math(..)) && digit_follows)
        .then(|| Inline::RawInline(Format("html".into()), "<!-- -->".into()))
}

/// A list item whose first block is a horizontal rule cannot place the rule on the marker line,
/// where it would read as part of the marker; the rule is pushed onto its own line below an empty
/// marker line by prefixing the rendered body with a blank line.
#[cfg_attr(not(feature = "commonmark"), allow(dead_code))]
pub(crate) fn offset_horizontal_rule(item: &[Block], body: String) -> String {
    if opens_with_rule(item) {
        format!("\n\n{body}")
    } else {
        body
    }
}

/// Whether the first block a `CommonMark` writer keeps (one that is no raw block of a format other
/// than HTML or markdown) is a horizontal rule.
#[cfg_attr(not(feature = "commonmark"), allow(dead_code))]
pub(crate) fn opens_with_rule(blocks: &[Block]) -> bool {
    let first = blocks.iter().find(|block| {
        !matches!(block, Block::RawBlock(format, _)
            if !is_html_format(format) && !is_markdown_format(format, true))
    });
    matches!(first, Some(Block::HorizontalRule))
}

/// The deepest heading an ATX marker can express: `######`.
const MAX_ATX_HEADING_LEVEL: i64 = 6;

/// The `#` run opening an ATX heading. The level is clamped into the marker's expressible range,
/// which also bounds the allocation against an absurd level in the document model.
pub(crate) fn atx_heading_marker(level: i64) -> String {
    "#".repeat(usize::try_from(level.clamp(1, MAX_ATX_HEADING_LEVEL)).unwrap_or(1))
}

/// The escaped form of a word that opens a paragraph and would otherwise start a list, or `None`
/// when the word is no list marker. A bullet (`-`/`+`) is escaped whatever follows it. An ordered
/// marker is escaped only when `break_follows` reports a space or the paragraph end after it: a
/// number (decimal, a single letter, a roman numeral, `#`, or an `@` example label) closed by `.`
/// or `)` or enclosed in parentheses, at most ten characters long. Only a later line of the same
/// paragraph is safe from being read as a list, so only the first word is at risk.
pub(crate) fn escaped_leading_marker(text: &str, break_follows: bool) -> Option<String> {
    if text == "-" || text == "+" {
        return Some(format!("\\{text}"));
    }
    if !break_follows || text.chars().count() > 10 {
        return None;
    }
    let (enclosed, body) = match text.strip_prefix('(') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let delimiter = body.chars().last()?;
    let number = body.strip_suffix(delimiter)?;
    let closes = match delimiter {
        ')' => true,
        // A capital before a period reads as an initial ("B. Russell"), not as a marker.
        '.' => !enclosed && !matches!(number.as_bytes(), [letter] if letter.is_ascii_uppercase()),
        _ => false,
    };
    if !closes || !is_list_number(number) {
        return None;
    }
    Some(if enclosed {
        format!("\\({number}\\)")
    } else {
        format!("{number}\\{delimiter}")
    })
}

/// Lay out heading pieces without wrapping: spaces stay as written, and breaks in a row or at the
/// end add no empty line. A leading break stays, since an ATX marker precedes the text.
pub(crate) fn heading_lines(pieces: &[Piece]) -> String {
    let mut out = String::new();
    for piece in pieces {
        match piece {
            Piece::Text(text) => out.push_str(text),
            Piece::Space | Piece::Soft => out.push(' '),
            Piece::LineStart(_) => {}
            Piece::Hard if out.ends_with('\n') => {}
            Piece::Hard => out.push('\n'),
        }
    }
    out.truncate(out.trim_end_matches('\n').len());
    out
}

/// A setext heading: `text` (with `suffix` on its last line) over a rule of `=` (level one) or `-`
/// as wide as the text's widest line.
pub(crate) fn setext_heading(level: i64, text: &str, suffix: &str) -> String {
    let text = text.trim_start_matches('\n');
    let width = text.split('\n').map(display_width).max().unwrap_or(0);
    let rule = if level <= 1 { "=" } else { "-" };
    format!("{text}{suffix}\n{}", rule.repeat(width))
}

/// Whether a raw node's format names a dialect of this writer's family, so its content passes
/// through verbatim: any `CommonMark` dialect (or `markdown`) for the `CommonMark` family when
/// `cmark`, else a `markdown` dialect. Names match without regard to ASCII case.
pub(crate) fn is_markdown_format(format: &Format, cmark: bool) -> bool {
    let names: &[&str] = if cmark {
        &["markdown", "gfm", "commonmark", "commonmark_x"]
    } else {
        &[
            "markdown",
            "markdown_strict",
            "markdown_github",
            "markdown_mmd",
            "markdown_phpextra",
        ]
    };
    names.iter().any(|name| format.0.eq_ignore_ascii_case(name))
}

/// A raw block in this writer's own format, written verbatim. Up to two final newlines drop: the
/// blank line that separates it from the next block stands in for them.
pub(crate) fn verbatim_raw_block(text: &str) -> String {
    let mut body = text;
    for _ in 0..2 {
        body = body.strip_suffix('\n').unwrap_or(body);
    }
    body.to_owned()
}

/// Keep an embedded HTML block a single `CommonMark` block: the newline closing each blank
/// (whitespace-only) line inside it becomes a `&#10;` character reference, which joins that line
/// to the next, and a trailing newline is dropped.
pub(crate) fn collapse_html_block(text: &str) -> String {
    let mut collapsed = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(position) = rest.find('\n') {
        let (line, after) = rest.split_at(position + 1);
        collapsed.push_str(line);
        rest = after;
        let blank_end = rest.find(|ch| ch == '\n' || !is_space(ch));
        let (spaces, tail) = rest.split_at(blank_end.unwrap_or(rest.len()));
        if let Some(next) = tail.strip_prefix('\n') {
            collapsed.push_str(spaces);
            collapsed.push_str("&#10;");
            rest = next;
        }
    }
    collapsed.push_str(rest);
    collapsed
        .strip_suffix('\n')
        .unwrap_or(&collapsed)
        .to_owned()
}

/// Whether a raw node targets HTML (in any letter case) and should pass its content through verbatim.
pub(crate) fn is_html_format(format: &Format) -> bool {
    ["html", "html4", "html5"]
        .iter()
        .any(|name| format.0.eq_ignore_ascii_case(name))
}

pub(crate) fn longest_backtick_run(text: &str) -> usize {
    let mut longest = 0;
    let mut current = 0;
    for ch in text.chars() {
        if ch == '`' {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    longest
}

pub(crate) fn attr_is_empty(attr: &Attr) -> bool {
    attr.id.is_empty() && attr.classes.is_empty() && attr.attributes.is_empty()
}

/// Whether a link's attributes consist solely of the `uri` or `email` class that marks it as an
/// autolink: with no id and no further attributes, such a link is written in angle-bracket form.
pub(crate) fn is_autolink_class(attr: &Attr) -> bool {
    attr.id.is_empty()
        && attr.attributes.is_empty()
        && matches!(attr.classes.as_slice(), [class] if class == "uri" || class == "email")
}

/// An inline code span, delimited by a backtick run one longer than the longest run it contains
/// (at least one). A single space pads each side exactly when the content holds a backtick, so the
/// delimiters and the embedded backtick stay distinct; content that merely has leading or trailing
/// spaces (or is entirely spaces) is wrapped without extra padding.
pub(crate) fn code_span(text: &str) -> String {
    let max_run = longest_backtick_run(text);
    let fence = "`".repeat((max_run + 1).max(1));
    if max_run > 0 {
        format!("{fence} {text} {fence}")
    } else {
        format!("{fence}{text}{fence}")
    }
}

/// The `(url "title")` destination tail of a link or image, with the title omitted when empty.
pub(crate) fn destination(target: &Target) -> String {
    if target.title.is_empty() {
        target.url.to_string()
    } else {
        format!("{} \"{}\"", target.url, target.title)
    }
}

/// The angle-bracket autolink form of a link whose text shows its own URL, else `None`.
/// The URL must be a genuine URI and the single-`Str` text the visible form (see
/// [`label_escapes_to`]) of that URL, or of the address of a `mailto:` URL. The angle-bracket form
/// carries the encoded URL (or address), not the text.
pub(crate) fn autolink(inlines: &[Inline], target: &Target) -> Option<String> {
    let [Inline::Str(text)] = inlines else {
        return None;
    };
    let shown = target.url.strip_prefix("mailto:").unwrap_or(&target.url);
    (is_uri(&target.url) && label_escapes_to(text, shown)).then(|| format!("<{shown}>"))
}

/// Append a raw-HTML run to the fill pieces. When `breakable`, the spaces separating a tag's
/// attributes become wrap points so a long tag may fold across lines, while a space inside a quoted
/// attribute value belongs to the value and stays put. Otherwise the run is one unbreakable piece.
/// Either way a non-space run abutting the next piece (a tag's `>` and the text after it) stays one
/// word.
pub(crate) fn push_html(out: &mut Vec<Piece>, html: &str, breakable: bool) {
    if !breakable {
        out.push(Piece::text(html.to_owned()));
        return;
    }
    let mut tokens: Vec<String> = vec![String::new()];
    let mut in_quote = false;
    for ch in html.chars() {
        match ch {
            '"' => {
                in_quote = !in_quote;
                if let Some(last) = tokens.last_mut() {
                    last.push(ch);
                }
            }
            ' ' if !in_quote => tokens.push(String::new()),
            _ => {
                if let Some(last) = tokens.last_mut() {
                    last.push(ch);
                }
            }
        }
    }
    for (index, part) in tokens.iter().enumerate() {
        // A self-closing tag's `/>` stays on the line of its last attribute.
        if index > 0 && part == "/>" {
            out.push(Piece::text(" />"));
            continue;
        }
        if index > 0 {
            out.push(Piece::Space);
        }
        if !part.is_empty() {
            out.push(Piece::text(part.clone()));
        }
    }
}

/// Append an HTML opening tag that may fold between its attributes. The first attribute stays on
/// the line of the tag name.
pub(crate) fn push_open_tag(out: &mut Vec<Piece>, tag: &str) {
    let start = out.len();
    push_html(out, tag, true);
    if let Some(space) = out
        .iter_mut()
        .skip(start)
        .find(|piece| matches!(piece, Piece::Space))
    {
        *space = Piece::text(" ");
    }
}

/// Whether `text` opens with a syntactically valid numeric character reference: `&#` followed by at
/// least one decimal digit, or `&#x`/`&#X` followed by at least one hex digit, terminated by `;`. The
/// reference syntax is wholly ASCII, so this scans bytes.
pub(crate) fn begins_character_reference(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.first() != Some(&b'&') || bytes.get(1) != Some(&b'#') {
        return false;
    }
    let hex = matches!(bytes.get(2), Some(b'x' | b'X'));
    let start = if hex { 3 } else { 2 };
    let mut pos = start;
    while bytes.get(pos).is_some_and(|byte| {
        if hex {
            byte.is_ascii_hexdigit()
        } else {
            byte.is_ascii_digit()
        }
    }) {
        pos += 1;
    }
    pos > start && bytes.get(pos) == Some(&b';')
}

/// Whether `text` opens with a valid named character reference: an ASCII letter followed by further
/// ASCII alphanumerics and a `;`, whose name is one the format recognizes. The reference syntax is
/// wholly ASCII, so this scans bytes.
pub(crate) fn begins_named_entity(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.first() != Some(&b'&') {
        return false;
    }
    if !bytes.get(1).is_some_and(u8::is_ascii_alphabetic) {
        return false;
    }
    let mut pos = 2;
    while bytes.get(pos).is_some_and(u8::is_ascii_alphanumeric) {
        pos += 1;
    }
    if bytes.get(pos) != Some(&b';') {
        return false;
    }
    let name = text.get(1..pos).unwrap_or_default();
    entity_value(name).is_some()
}

/// Whether an `_` with the given neighbors sits at a word boundary: at least one neighbor (treating
/// the ends of the run as boundaries) is not alphanumeric, so the `_` could flank emphasis.
pub(crate) fn is_word_boundary(before: Option<char>, after: Option<char>) -> bool {
    let alnum = |ch: Option<char>| ch.is_some_and(char::is_alphanumeric);
    !(alnum(before) && alnum(after))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collapse_html_block_joins_each_blank_line_to_the_next() {
        assert_eq!(
            collapse_html_block("<b>\n \n \n</b>\n"),
            "<b>\n &#10; \n</b>"
        );
        assert_eq!(collapse_html_block("<b>\n\n\n</b>"), "<b>\n&#10;\n</b>");
        assert_eq!(collapse_html_block("<b>\n\u{a0}\n"), "<b>\n\u{a0}&#10;");
        assert_eq!(collapse_html_block(" \n\u{2028}\nx"), " \n\u{2028}\nx");
    }

    fn str_inlines(text: &str) -> Vec<Inline> {
        vec![Inline::Str(text.to_owned().into())]
    }

    #[test]
    fn wiki_syntax_keeps_plain_links_and_declines_lossy_forms() {
        let mut attributes = Attr {
            classes: vec!["wikilink".into()],
            ..Attr::default()
        };
        let mut target = Target {
            url: "Page".into(),
            title: "".into(),
        };
        let after = Extensions::from_list(&[Extension::WikilinksTitleAfterPipe]);
        let before = Extensions::from_list(&[Extension::WikilinksTitleBeforePipe]);
        assert_eq!(
            wiki_link(&attributes, &str_inlines("label"), &target, after).as_deref(),
            Some("[[Page|label]]")
        );
        assert_eq!(
            wiki_link(&attributes, &str_inlines("label"), &target, before).as_deref(),
            Some("[[label|Page]]")
        );
        assert_eq!(
            wiki_link(&attributes, &str_inlines("Page"), &target, after).as_deref(),
            Some("[[Page]]")
        );
        assert_eq!(
            wiki_link(&attributes, &str_inlines("&amp;"), &target, after).as_deref(),
            Some("[[Page|&amp;amp;]]")
        );
        assert!(wiki_link(&attributes, &str_inlines("one|two"), &target, before).is_none());
        assert!(wiki_link(&attributes, &str_inlines("one]]two"), &target, after).is_none());
        assert!(
            wiki_link(
                &attributes,
                &[Inline::Emph(str_inlines("label"))],
                &target,
                after
            )
            .is_none()
        );
        target.title = "Title".into();
        assert!(wiki_link(&attributes, &str_inlines("label"), &target, after).is_none());
        target.title.clear();
        attributes.id = "anchor".into();
        assert!(wiki_link(&attributes, &str_inlines("label"), &target, after).is_none());
    }

    #[test]
    fn code_span_pads_only_when_backtick_bearing() {
        assert_eq!(code_span(""), "``");
        assert_eq!(code_span("plain"), "`plain`");
        assert_eq!(code_span("   "), "`   `");
        assert_eq!(code_span(" x "), "` x `");
        assert_eq!(code_span(" and "), "` and `");
        assert_eq!(code_span(" x"), "` x`");
        assert_eq!(code_span("x "), "`x `");
        assert_eq!(code_span("`x"), "`` `x ``");
        assert_eq!(code_span("x`"), "`` x` ``");
        assert_eq!(code_span("`x`"), "`` `x` ``");
        assert_eq!(code_span("a`b"), "`` a`b ``");
        assert_eq!(code_span("a``b"), "``` a``b ```");
        assert_eq!(code_span("`"), "`` ` ``");
        assert_eq!(longest_backtick_run("a``b`c"), 2);
    }

    #[test]
    fn destination_writes_title_verbatim() {
        assert_eq!(
            destination(&Target {
                url: "/p".into(),
                title: String::new().into()
            }),
            "/p"
        );
        assert_eq!(
            destination(&Target {
                url: "/p".into(),
                title: "T".into()
            }),
            "/p \"T\""
        );
        assert_eq!(
            destination(&Target {
                url: "/p".into(),
                title: "a\"b".into()
            }),
            "/p \"a\"b\""
        );
    }

    #[test]
    fn autolink_for_uri_and_mailto() {
        let uri = Target {
            url: "http://example.com".into(),
            title: String::new().into(),
        };
        assert_eq!(
            autolink(&str_inlines("http://example.com"), &uri),
            Some("<http://example.com>".to_owned())
        );
        let mail = Target {
            url: "mailto:a@b.com".into(),
            title: String::new().into(),
        };
        assert_eq!(
            autolink(&str_inlines("a@b.com"), &mail),
            Some("<a@b.com>".to_owned())
        );
        let plain = Target {
            url: "http://other".into(),
            title: String::new().into(),
        };
        assert_eq!(autolink(&str_inlines("text"), &plain), None);
    }

    #[test]
    fn autolink_accepts_label_that_escapes_to_url() {
        let target = |url: &str| Target {
            url: url.into(),
            title: String::new().into(),
        };
        assert_eq!(
            autolink(
                &str_inlines("http://e.com/a b"),
                &target("http://e.com/a%20b")
            ),
            Some("<http://e.com/a%20b>".to_owned())
        );
        assert_eq!(
            autolink(&str_inlines("a b@c"), &target("mailto:a%20b@c")),
            Some("<a%20b@c>".to_owned())
        );
        assert_eq!(
            autolink(
                &str_inlines("http://e.com/é"),
                &target("http://e.com/%C3%A9")
            ),
            None
        );
        assert_eq!(
            autolink(&str_inlines("a b@c"), &target("mailto:a b@c")),
            None
        );
        assert_eq!(
            autolink(&str_inlines("a##b@c"), &target("mailto:a##b@c")),
            None
        );
    }

    #[test]
    fn heading_lines_drop_edge_and_repeated_breaks() {
        let pieces = [
            Piece::Hard,
            Piece::text("a"),
            Piece::Hard,
            Piece::Hard,
            Piece::Space,
            Piece::text("b"),
            Piece::Hard,
        ];
        assert_eq!(heading_lines(&pieces), "\na\n b");
    }

    #[test]
    fn setext_rule_spans_the_widest_line_without_the_suffix() {
        assert_eq!(
            setext_heading(1, "\na\\\n\u{3042}\u{3042}", " {#x}"),
            "a\\\n\u{3042}\u{3042} {#x}\n===="
        );
        assert_eq!(setext_heading(2, "ab", ""), "ab\n--");
    }

    #[test]
    fn raw_formats_pass_through_only_within_their_family() {
        let format = |name: &str| Format(name.into());
        assert!(is_markdown_format(&format("Markdown_Strict"), false));
        assert!(!is_markdown_format(&format("gfm"), false));
        assert!(is_markdown_format(&format("GFM"), true));
        assert!(!is_markdown_format(&format("markdown_strict"), true));
        assert!(!is_markdown_format(&format("markdown+smart"), true));
        assert_eq!(verbatim_raw_block("x\n\n\n\n"), "x\n\n");
        assert_eq!(verbatim_raw_block("x\n"), "x");
    }
}
