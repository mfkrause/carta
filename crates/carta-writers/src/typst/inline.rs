//! Inline rendering and line filling for the Typst writer.

use carta_ast::{Attr, Block, Citation, CitationMode, Inline, Target};
use carta_core::WrapMode;

use crate::common::{attribute_value, display_width, has_space, word_line_metrics};

use super::escape::{
    TextStyle, escape_string, escape_text, image_call, inline_code, math, quote_marks,
    raw_inline_passthrough,
};
use super::{BlockEnd, Fragment, Opening, block_end, dissolved_division, label, label_target};

/// Render inline content laid out per the document's wrap mode (paragraph context), opening at
/// `opening`.
pub(super) fn fill_inlines(
    items: &[Inline],
    width: usize,
    wrap: WrapMode,
    style: TextStyle,
    opening: Opening,
) -> String {
    let mut fragments = fragments(items, width, wrap, style);
    let (line_start, first) = match opening {
        Opening::Line => (true, 0),
        Opening::Block { line_end, column } => {
            escape_block_head(&mut fragments, line_end);
            (false, column)
        }
    };
    fill(&fragments, width, wrap, line_start, first)
}

/// How a run of inline content set on one line writes its spaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Spacing {
    /// Adjacent spaces fold into one.
    Fold,
    /// As `Fold`, except that a run of spaces holding a soft break becomes one line break.
    FoldLines,
    /// Every space and soft break is written as a space where it sits.
    Keep,
    /// As `Keep`, except that a soft break starts a new line.
    KeepLines,
    /// As `Keep`, except that a soft break inside a bracketed content block starts a new line.
    KeepBracketedLines,
}

impl Spacing {
    /// The spacing of a run that a line end would cut short, such as an `=` heading or a term:
    /// under `Preserve`, soft breaks start new lines only inside content blocks.
    pub(super) fn line_bound(wrap: WrapMode) -> Self {
        if matches!(wrap, WrapMode::Preserve) {
            Self::KeepBracketedLines
        } else {
            Self::Keep
        }
    }

    /// The spacing of a run filling a content block, whose spaces fold.
    pub(super) fn content_block(wrap: WrapMode) -> Self {
        if matches!(wrap, WrapMode::Preserve) {
            Self::FoldLines
        } else {
            Self::Fold
        }
    }

    /// Whether a soft break, inside a content block of the run or not, starts a new line.
    fn breaks_at(self, bracketed: bool) -> bool {
        match self {
            Self::KeepLines => true,
            Self::KeepBracketedLines => bracketed,
            Self::Fold | Self::FoldLines | Self::Keep => false,
        }
    }
}

/// Render inline content without wrapping, continuing a line a delimiter opened (nested markup
/// context, where the surrounding construct controls layout). With `block_start` set, the run opens
/// a content block, where Typst reads a line marker heading it.
pub(super) fn inline_run(
    items: &[Inline],
    width: usize,
    wrap: WrapMode,
    style: TextStyle,
    spacing: Spacing,
    block_start: bool,
) -> String {
    let mut fragments = fragments(items, width, wrap, style);
    if block_start {
        escape_block_head(&mut fragments, false);
    }
    line_run(&fragments, spacing)
}

/// Join fragments on one line, breaking only inside multi-line words or at the soft breaks
/// `spacing` keeps. A line marker is escaped where it opens a new line.
fn line_run(fragments: &[Fragment], spacing: Spacing) -> String {
    let mut out = String::new();
    let mut spaces = 0usize;
    let mut folded_break = false;
    let close_run = |out: &mut String, spaces: &mut usize, folded_break: &mut bool| {
        if std::mem::take(folded_break) {
            if !out.ends_with('\n') {
                out.push('\n');
            }
        } else {
            out.extend(std::iter::repeat_n(' ', *spaces));
        }
        *spaces = 0;
    };
    for fragment in fragments {
        match fragment {
            Fragment::Marker(text) | Fragment::Atom(text) => {
                close_run(&mut out, &mut spaces, &mut folded_break);
                if matches!(fragment, Fragment::Marker(_)) && out.ends_with('\n') {
                    out.push('\\');
                }
                out.push_str(text);
            }
            Fragment::Soft { bracketed } if spacing.breaks_at(*bracketed) => {
                if spaces > 0 || !out.ends_with('\n') {
                    out.extend(std::iter::repeat_n(' ', spaces));
                    out.push('\n');
                }
                spaces = 0;
            }
            Fragment::Soft { .. } if spacing == Spacing::FoldLines => folded_break = true,
            Fragment::Space | Fragment::Soft { .. } => match spacing {
                Spacing::Fold | Spacing::FoldLines => spaces = 1,
                Spacing::Keep | Spacing::KeepLines | Spacing::KeepBracketedLines => spaces += 1,
            },
        }
    }
    close_run(&mut out, &mut spaces, &mut folded_break);
    out
}

/// Whether a text token opens with a character that starts a Typst list, enumeration, term, or
/// heading marker, or is a number closed by a period.
fn is_line_marker(text: &str) -> bool {
    text.starts_with(['-', '+', '=', '/']) || is_enumerator(text)
}

/// Whether `word` is exactly a marker Typst reads before whitespace.
fn is_marker_token(word: &str) -> bool {
    matches!(word, "-" | "+" | "/")
        || (!word.is_empty() && word.bytes().all(|byte| byte == b'='))
        || is_enumerator(word)
}

/// Whether `word` is a number closed by a period.
fn is_enumerator(word: &str) -> bool {
    word.strip_suffix('.').is_some_and(|digits| {
        !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
    })
}

/// Escape the word heading content that opens a list item or content block when Typst would read it
/// as a marker there: a marker token followed by whitespace, or by the line end that `line_end`
/// tells follows the content.
pub(super) fn escape_block_head(content: &mut [Fragment], line_end: bool) {
    let Some(head) = content
        .iter()
        .position(|fragment| !matches!(fragment, Fragment::Space | Fragment::Soft { .. }))
    else {
        return;
    };
    let spaced = match content.get(head + 1) {
        None => line_end,
        Some(Fragment::Space | Fragment::Soft { .. }) => true,
        Some(Fragment::Marker(text) | Fragment::Atom(text)) => text.starts_with('\n'),
    };
    if let Some(fragment) = content.get_mut(head)
        && let Fragment::Marker(word) = fragment
    {
        let token = word.trim_end_matches('\n');
        if is_marker_token(token) && (spaced || token.len() < word.len()) {
            *fragment = Fragment::Atom(format!("\\{word}"));
        }
    }
}

/// Build the fragment stream for an inline sequence. A text's leading `(` is escaped unless the
/// text pairs with the space or break before it: each space or break that does not itself close a
/// pair opens one with the inline after it.
pub(super) fn fragments(
    items: &[Inline],
    width: usize,
    wrap: WrapMode,
    style: TextStyle,
) -> Vec<Fragment> {
    let mut out = Vec::new();
    let mut paired = false;
    for (index, item) in items.iter().enumerate() {
        let opens_pair =
            !paired && matches!(item, Inline::Space | Inline::SoftBreak | Inline::LineBreak);
        match item {
            Inline::Str(text) => {
                let escaped = escape_text(text, !paired, style);
                out.push(if is_line_marker(text) {
                    Fragment::Marker(escaped)
                } else {
                    Fragment::Atom(escaped)
                });
            }
            Inline::Space => out.push(Fragment::Space),
            Inline::SoftBreak => out.push(Fragment::Soft { bracketed: false }),
            Inline::LineBreak => out.extend([
                Fragment::Space,
                Fragment::Atom("\\".to_owned()),
                Fragment::Space,
            ]),
            Inline::Emph(inner) => {
                extend_markup(&mut out, "emph", inner, width, wrap, style);
            }
            Inline::Strong(inner) => {
                extend_markup(&mut out, "strong", inner, width, wrap, style);
            }
            Inline::Strikeout(inner) => {
                extend_markup(&mut out, "strike", inner, width, wrap, style);
            }
            Inline::Underline(inner) => {
                extend_markup(&mut out, "underline", inner, width, wrap, style);
            }
            Inline::SmallCaps(inner) => {
                extend_markup(&mut out, "smallcaps", inner, width, wrap, style);
            }
            Inline::Superscript(inner) => {
                extend_markup(&mut out, "super", inner, width, wrap, style);
            }
            Inline::Subscript(inner) => {
                extend_markup(&mut out, "sub", inner, width, wrap, style);
            }
            Inline::Quoted(kind, inner) => {
                let (open, close) = quote_marks(kind, style);
                let content = fragments(inner, width, wrap, style);
                splice(&mut out, &open.to_string(), content, &close.to_string());
            }
            Inline::Span(attr, inner) => {
                let label = label(&attr.id);
                // A label opening the sequence would otherwise attach to the preceding markup.
                if label.is_some() && index == 0 {
                    out.push(Fragment::Atom("\u{200b}".to_owned()));
                }
                let (open, close) = span_wrapper(attr);
                let mut content = fragments(inner, width, wrap, style);
                if !open.is_empty() {
                    escape_block_head(&mut content, false);
                }
                splice(&mut out, open, content, close);
                out.extend(label.map(Fragment::Atom));
            }
            Inline::Cite(citations, _) => {
                for citation in citations {
                    extend_citation(&mut out, citation, width, wrap, style);
                }
            }
            Inline::Note(items) => {
                let content = block_fragments(
                    items,
                    width,
                    wrap,
                    style,
                    Opening::Block {
                        line_end: false,
                        column: 0,
                    },
                );
                splice(&mut out, "#footnote[", content, "]");
            }
            other => {
                let rendered = inline(other, width, wrap, style);
                if !rendered.is_empty() {
                    out.push(Fragment::Atom(rendered));
                }
            }
        }
        paired = opens_pair;
    }
    fuse_words(out)
}

/// Fuse fragments with no space between them into one word, which keeps its first variant.
fn fuse_words(fragments: Vec<Fragment>) -> Vec<Fragment> {
    let mut grouped = Vec::new();
    for fragment in fragments {
        if let (
            Some(Fragment::Marker(previous) | Fragment::Atom(previous)),
            Fragment::Marker(text) | Fragment::Atom(text),
        ) = (grouped.last_mut(), &fragment)
            && !previous.ends_with('\n')
        {
            previous.push_str(text);
        } else {
            grouped.push(fragment);
        }
    }
    grouped
}

/// The fragments of a block sequence opening at `opening`.
fn block_fragments(
    items: &[Block],
    width: usize,
    wrap: WrapMode,
    style: TextStyle,
    opening: Opening,
) -> Vec<Fragment> {
    let mut out = Vec::new();
    let mut blocks = BlockFragments {
        out: &mut out,
        previous: None,
        opening,
    };
    blocks.extend(items, width, wrap, style);
    if let Opening::Block { line_end, .. } = opening {
        escape_block_head(&mut out, line_end);
    }
    out
}

/// A block sequence being split into fragments, with how its last block so far ends.
struct BlockFragments<'a> {
    out: &'a mut Vec<Fragment>,
    previous: Option<BlockEnd>,
    opening: Opening,
}

impl BlockFragments<'_> {
    fn extend(&mut self, items: &[Block], width: usize, wrap: WrapMode, style: TextStyle) {
        for item in items {
            if let Some((heading, rest)) = dissolved_division(item) {
                self.push(&heading, width, wrap, style);
                carta_core::with_stack(|| self.extend(rest, width, wrap, style));
            } else {
                self.push(item, width, wrap, style);
            }
        }
    }

    fn push(&mut self, item: &Block, width: usize, wrap: WrapMode, style: TextStyle) {
        let opening = if self.previous.is_some() {
            Opening::Line
        } else {
            self.opening
        };
        let mut rendered = match item {
            Block::Plain(inlines) | Block::Para(inlines) => fragments(inlines, width, wrap, style),
            Block::BlockQuote(items) => {
                let mut body = vec![Fragment::Atom("#quote(block: true)[\n".to_owned())];
                body.extend(block_fragments(items, width, wrap, style, Opening::Line));
                body.push(Fragment::Atom("\n]".to_owned()));
                body
            }
            _ => vec![Fragment::Atom(super::block(
                item, width, wrap, style, opening,
            ))],
        };
        while matches!(
            rendered.last(),
            Some(Fragment::Space | Fragment::Soft { .. })
        ) {
            rendered.pop();
        }
        let visible = rendered.iter().any(|fragment| match fragment {
            Fragment::Atom(text) | Fragment::Marker(text) => !text.is_empty(),
            Fragment::Space | Fragment::Soft { .. } => false,
        });
        if !visible {
            match item {
                // An empty paragraph still sets what follows off by a blank line.
                Block::Para(_) | Block::LineBlock(_) => self.previous = Some(BlockEnd::Blank),
                // Spaces after the opening bracket still end its line.
                Block::Plain(inlines)
                    if matches!(opening, Opening::Block { .. }) && has_space(inlines) =>
                {
                    self.previous = Some(BlockEnd::Open);
                }
                _ => {}
            }
            return;
        }
        let rule = matches!(item, Block::HorizontalRule);
        let separator = match self.previous {
            Some(BlockEnd::Blank) => "\n\n",
            Some(_) if rule => "\n\n",
            Some(_) => "\n",
            None if rule && matches!(opening, Opening::Block { .. }) => "\n\n",
            None if rule => "\n",
            None => "",
        };
        if !separator.is_empty() {
            self.out.push(Fragment::Atom(separator.to_owned()));
        }
        self.out.extend(rendered);
        self.previous = Some(block_end(item));
    }
}

/// Splice content into `out` between `open` and `close` delimiters, keeping its spaces as wrap
/// points: each delimiter fuses to the word beside it, so a long run can break across physical
/// lines, and a space just inside a delimiter stays inside it.
fn splice(out: &mut Vec<Fragment>, open: &str, mut content: Vec<Fragment>, close: &str) {
    if !open.is_empty() {
        out.push(Fragment::Atom(open.to_owned()));
    }
    if open.ends_with('[') {
        for fragment in &mut content {
            if let Fragment::Soft { bracketed } = fragment {
                *bracketed = true;
            }
        }
    }
    out.append(&mut content);
    if !close.is_empty() {
        out.push(Fragment::Atom(close.to_owned()));
    }
}

/// Splice styled content into `out` as a call to the Typst function `name`. A word opening with a
/// marker character is escaped at the head of the content, as at the start of a line.
fn extend_markup(
    out: &mut Vec<Fragment>,
    name: &str,
    items: &[Inline],
    width: usize,
    wrap: WrapMode,
    style: TextStyle,
) {
    let mut content = fragments(items, width, wrap, style);
    if let Some(head) = content.first_mut()
        && let Fragment::Marker(word) = head
    {
        *head = Fragment::Atom(format!("\\{word}"));
    } else {
        escape_block_head(&mut content, false);
    }
    splice(out, &format!("#{name}["), content, "]");
}

/// Splice one citation into `out`: a bare `@key` reference for a default-mode citation whose key is
/// a plain label, a `#cite` call otherwise. The suffix, less a leading comma and space, follows as
/// the supplement.
fn extend_citation(
    out: &mut Vec<Fragment>,
    citation: &Citation,
    width: usize,
    wrap: WrapMode,
    style: TextStyle,
) {
    let key = label_target(&citation.id);
    let form = match citation.mode {
        CitationMode::NormalCitation => "",
        CitationMode::AuthorInText => ", form: \"prose\"",
        CitationMode::SuppressAuthor => ", form: \"year\"",
    };
    let bare = form.is_empty() && key.starts_with('<');
    let (mut open, mut close) = if bare {
        (format!("@{}", citation.id), String::new())
    } else {
        (format!("#cite({key}{form}"), ")".to_owned())
    };
    if matches!(citation.mode, CitationMode::SuppressAuthor) {
        open.insert(0, '(');
        close.push(')');
    }
    if citation.suffix.is_empty() {
        out.push(Fragment::Atom(open + &close));
        return;
    }
    let supplement = match citation.suffix.as_slice() {
        [Inline::Str(comma), Inline::Space, rest @ ..] if comma == "," => rest,
        whole => whole,
    };
    if bare {
        open.push('[');
    } else {
        open.push_str(", supplement: [");
    }
    close.insert(0, ']');
    let mut content = fragments(supplement, width, wrap, style);
    escape_block_head(&mut content, false);
    splice(out, &open, content, &close);
}

/// The delimiters wrapping a span's content: the `mark` class highlights it, otherwise the content
/// renders bare.
fn span_wrapper(attr: &Attr) -> (&'static str, &'static str) {
    if attr.classes.iter().any(|class| class == "mark") {
        ("#highlight[", "]")
    } else {
        ("", "")
    }
}

/// Greedily fill fragments to the fill column (paragraph context), laid out per the document's wrap
/// mode. Unless `line_start` is set, the first line continues one a delimiter opened.
fn fill(
    fragments: &[Fragment],
    width: usize,
    wrap: WrapMode,
    line_start: bool,
    first: usize,
) -> String {
    let width = if matches!(wrap, WrapMode::Auto) {
        width.max(1)
    } else {
        usize::MAX
    };
    fill_with(
        fragments,
        width,
        first,
        0,
        matches!(wrap, WrapMode::Preserve),
        0,
        line_start,
    )
}

/// Fill fragments for a table cell whose first line begins at `first` columns in (after the opening
/// bracket) and whose wrapped continuation lines sit at `indent` columns. Continuation lines are
/// emitted at column zero; the caller applies the indent. The cell content is `#table` source rather
/// than a bordered field, so it follows the document wrap mode: only `Auto` reflows to the fill
/// column, while `None` and `Preserve` keep it on physical lines split solely on source soft breaks.
pub(super) fn fill_cell(
    fragments: &[Fragment],
    first: usize,
    indent: usize,
    width: usize,
    wrap: WrapMode,
    glue: usize,
) -> String {
    let width = if matches!(wrap, WrapMode::Auto) {
        width
    } else {
        usize::MAX
    };
    fill_with(
        fragments,
        width,
        first,
        indent,
        matches!(wrap, WrapMode::Preserve),
        glue,
        false,
    )
}

/// Lay fragments out into lines no wider than `width` (already resolved to a sentinel when no width
/// wrap is wanted). The first line is laid out as if `first` columns are already consumed; each
/// continuation line reserves `indent` columns. A line marker is escaped where it opens a physical
/// line: on a continuation line, or on the first line when `line_start` is set. A source soft break
/// forces a fresh physical line when `preserve_softs` is set, and is otherwise inter-word space.
/// `glue` is the width of the non-breaking text that follows the last word on its physical line, so
/// that word's wrap decision keeps it with the trailing run rather than overflowing the line.
fn fill_with(
    fragments: &[Fragment],
    width: usize,
    first: usize,
    indent: usize,
    preserve_softs: bool,
    glue: usize,
    line_start: bool,
) -> String {
    let last_word = fragments
        .iter()
        .rposition(|fragment| matches!(fragment, Fragment::Marker(_) | Fragment::Atom(_)));
    let mut out = String::new();
    let mut column = first;
    let mut at_line_start = line_start;
    let mut physical_line_start = line_start;
    let mut pending_space = false;
    for (position, fragment) in fragments.iter().enumerate() {
        match fragment {
            Fragment::Soft { .. } if preserve_softs => {
                // A second break in a row would end the paragraph; one opening a line adds nothing.
                if !out.ends_with('\n') && (!out.is_empty() || !line_start) {
                    out.push('\n');
                }
                column = indent;
                pending_space = false;
                at_line_start = true;
                physical_line_start = true;
            }
            Fragment::Space | Fragment::Soft { .. } => pending_space = true,
            Fragment::Marker(text) | Fragment::Atom(text) => {
                let marker = matches!(fragment, Fragment::Marker(_));
                let (word_width, multiline, last_width) =
                    word_line_metrics(&[text], display_width(text));
                let trailing = if Some(position) == last_word { glue } else { 0 };
                if at_line_start {
                    push_word(&mut out, text, marker && physical_line_start);
                    column += word_width;
                    at_line_start = false;
                } else if pending_space && column + 1 + word_width + trailing > width {
                    out.push('\n');
                    push_word(&mut out, text, marker);
                    column = indent + word_width;
                    physical_line_start = true;
                } else {
                    if pending_space {
                        out.push(' ');
                        column += 1;
                    }
                    push_word(&mut out, text, false);
                    column += word_width;
                }
                pending_space = false;
                if multiline {
                    column = indent + last_width;
                    at_line_start = last_width == 0;
                    physical_line_start = last_width == 0;
                }
            }
        }
    }
    out
}

/// Append a word, escaping its leading line marker when `escape` is set.
fn push_word(out: &mut String, word: &str, escape: bool) {
    if escape {
        out.push('\\');
    }
    out.push_str(word);
}

/// Render an inline that [`fragments`] carries as one atom.
fn inline(value: &Inline, width: usize, wrap: WrapMode, style: TextStyle) -> String {
    match value {
        Inline::Code(attr, text) => inline_code(attr, text, style),
        Inline::Math(kind, text) => math(kind, text, style),
        Inline::RawInline(format, text) => raw_inline_passthrough(format, text),
        Inline::Link(attr, items, target) => link(attr, items, target, width, wrap, style),
        Inline::Image(attr, alt, target) => format!("#box({})", image_call(attr, alt, target)),
        _ => inline_run(
            std::slice::from_ref(value),
            width,
            wrap,
            style,
            Spacing::Fold,
            false,
        ),
    }
}

fn link(
    attr: &Attr,
    items: &[Inline],
    target: &Target,
    width: usize,
    wrap: WrapMode,
    style: TextStyle,
) -> String {
    // A numbered cross-reference names its label alone: Typst supplies the number.
    if let Some(id) = target.url.strip_prefix('#')
        && attribute_value(attr, "reference-type") == Some("ref")
    {
        let key = label_target(id);
        return if key.starts_with('<') {
            format!("@{id}")
        } else {
            format!("#ref({key})")
        };
    }
    let destination = match target.url.strip_prefix('#') {
        Some(id) => label_target(id),
        None => format!("\"{}\"", escape_string(&target.url)),
    };
    if matches!(items, [Inline::Str(text)] if *text == target.url) {
        format!("#link({destination})")
    } else {
        let spacing = if matches!(wrap, WrapMode::Preserve) {
            Spacing::KeepLines
        } else {
            Spacing::Keep
        };
        let mut content = fragments(items, width, wrap, style);
        escape_block_head(&mut content, false);
        let label = line_run(&content, spacing);
        format!("#link({destination})[{label}]")
    }
}
