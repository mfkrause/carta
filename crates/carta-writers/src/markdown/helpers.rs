//! Free helpers for block, list, and code-fence rendering in the markdown engine.

use carta_ast::{Attr, Block, Format, Inline};

use crate::markdown_common::attr_is_empty;

use super::attr_braces;

/// Whether a raw-format name denotes TeX, which Markdown dialects with `raw_tex` embed verbatim.
/// `ConTeXt` and other TeX-adjacent formats are excluded: only `tex`/`latex` take the verbatim
/// path; everything else is rendered via the `raw_attribute` fenced form.
pub(super) fn is_tex_format(format: &Format) -> bool {
    matches!(format.0.as_str(), "tex" | "latex")
}

pub(super) fn collapse_trailing_newline(text: &str) -> String {
    text.strip_suffix('\n').unwrap_or(text).to_owned()
}

/// The inline content of a list item that is exactly one paragraph, so its content can be filled
/// directly under the item marker without first rendering the item's block sequence.
pub(super) fn single_paragraph(item: &[Block]) -> Option<&[Inline]> {
    match item {
        [Block::Plain(inlines) | Block::Para(inlines)] => Some(inlines),
        _ => None,
    }
}

/// The info string for a fenced code block when fenced-code attributes are available, or `None` to
/// render it indented (no attributes). A lone class becomes a bare language tag; anything richer
/// uses the attribute block form.
pub(super) fn extended_code_info(attr: &Attr) -> Option<String> {
    if attr_is_empty(attr) {
        return None;
    }
    if attr.id.is_empty()
        && attr.attributes.is_empty()
        && let [class] = attr.classes.as_slice()
    {
        return Some(format!(" {class}"));
    }
    Some(format!(" {}", attr_braces(attr)))
}

/// The info string for a fenced code block when fenced-code attributes are unavailable, or `None`
/// for indented output: only the first class survives, as a bare language tag.
pub(super) fn github_code_info(attr: &Attr) -> Option<String> {
    match attr.classes.first() {
        Some(class) => Some(format!(" {class}")),
        None if attr_is_empty(attr) => None,
        None => Some(String::new()),
    }
}

/// The fence length for a fenced code block built from `fence`: longer than the longest leading run
/// of that character already in the body (so the fence cannot close early), and at least three.
pub(super) fn fence_run_len(text: &str, fence: char) -> usize {
    let mut longest = 0;
    for line in text.split('\n') {
        let run = line.chars().take_while(|&c| c == fence).count();
        longest = longest.max(run);
    }
    (longest + 1).max(3)
}

/// The colon-fence length for a fenced div: longer than the longest leading colon run already in the
/// body (so a nested div's fence is strictly shorter), and at least three.
pub(super) fn colon_fence_len(body: &str) -> usize {
    let mut longest = 0;
    for line in body.split('\n') {
        let run = line.chars().take_while(|&c| c == ':').count();
        longest = longest.max(run);
    }
    (longest + 1).max(3)
}

/// The number of divs a block sequence nests through divs alone: its own divs and, in turn, the
/// divs those nest the same way. A fenced div's fence grows by one colon for each.
pub(super) fn nested_div_count(blocks: &[Block]) -> usize {
    blocks
        .iter()
        .map(|block| match block {
            Block::Div(_, children) => 1 + nested_div_count(children),
            _ => 0,
        })
        .sum()
}

/// The text following a fenced-div opener: a bare class when the div carries only a single class and
/// the shorthand is allowed (`braced` is false), otherwise an attribute block.
pub(super) fn div_opener(attr: &Attr, braced: bool) -> String {
    if !braced
        && attr.id.is_empty()
        && attr.attributes.is_empty()
        && let [class] = attr.classes.as_slice()
    {
        return if class.is_empty() {
            String::new()
        } else {
            format!(" {class}")
        };
    }
    format!(" {}", attr_braces(attr))
}

/// Flatten a figure caption's blocks into one inline sequence for the implicit-figure form: each
/// paragraph contributes its inlines and successive paragraphs are joined by a line break. An empty
/// caption yields an empty sequence. Returns `None` if any block is not a paragraph, leaving a
/// richly structured caption to fall back to an HTML figure.
pub(super) fn caption_blocks_as_inlines(blocks: &[Block]) -> Option<Vec<Inline>> {
    let mut inlines = Vec::new();
    for (index, block) in blocks.iter().enumerate() {
        let (Block::Plain(paragraph) | Block::Para(paragraph)) = block else {
            return None;
        };
        if index > 0 {
            inlines.push(Inline::LineBreak);
        }
        inlines.extend(paragraph.iter().cloned());
    }
    Some(inlines)
}

/// Whether a header's explicit `{#id}` block is redundant and can be dropped.
/// It is when the attributes are exactly the identifier a reader would derive from the text with
/// `slug` (`section` when the text yields none). Without a `slug` only an empty identifier is
/// implicit.
pub(super) fn header_attr_implicit(
    attr: &Attr,
    inlines: &[Inline],
    slug: Option<fn(&str) -> String>,
) -> bool {
    if !attr.classes.is_empty() || !attr.attributes.is_empty() {
        return false;
    }
    if attr.id.is_empty() {
        return true;
    }
    let Some(slug) = slug else {
        return false;
    };
    let derived = slug(&carta_ast::to_plain_text(inlines));
    let expected = if derived.is_empty() {
        "section"
    } else {
        &derived
    };
    attr.id == expected
}

/// Whether a list item's first block opens with a checkbox glyph, and if so whether it is checked.
/// `None` when the item is not a checkbox item.
pub(super) fn checkbox_state(item: &[Block]) -> Option<bool> {
    let (Block::Plain(inlines) | Block::Para(inlines)) = item.first()? else {
        return None;
    };
    match inlines.first()? {
        Inline::Str(text) if text == "\u{2610}" => Some(false),
        Inline::Str(text) if text == "\u{2612}" => Some(true),
        _ => None,
    }
}

/// Remove the leading checkbox glyph and the space after it from a list item's first block.
pub(super) fn strip_checkbox(item: &[Block]) -> Vec<Block> {
    let mut blocks = item.to_vec();
    if let Some(Block::Plain(inlines) | Block::Para(inlines)) = blocks.first_mut()
        && matches!(inlines.first(), Some(Inline::Str(text)) if text == "\u{2610}" || text == "\u{2612}")
    {
        inlines.remove(0);
        if matches!(inlines.first(), Some(Inline::Space)) {
            inlines.remove(0);
        }
    }
    blocks
}
