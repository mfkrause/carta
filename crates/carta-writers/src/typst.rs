//! Render Typst markup, using code-mode functions for constructs without markup syntax.

use carta_ast::{
    Attr, Block, Caption, Document, Inline, ListAttributes, ListNumberDelim, ListNumberStyle,
};
use carta_core::{Extension, Result, TocStyle, WrapMode, Writer, WriterOptions};

use crate::common::{FILL_COLUMN, has_space, list_is_tight};

mod escape;
mod inline;
mod tables;

use escape::{TextStyle, escape_string, image_call, raw_passthrough};
use inline::{Spacing, fill_inlines, inline_run};
use tables::render_table;

/// Renders a document to Typst markup (no trailing newline).
#[derive(Debug, Default, Clone, Copy)]
pub struct TypstWriter;

impl Writer for TypstWriter {
    fn render_document(&self, document: &Document, options: &WriterOptions) -> Result<String> {
        let width = options.columns.unwrap_or(FILL_COLUMN);
        let style = TextStyle {
            smart: options.extensions.contains(Extension::Smart),
            term: false,
            #[cfg(feature = "highlight")]
            plain_code: options.highlight.disable_native,
            #[cfg(not(feature = "highlight"))]
            plain_code: false,
        };
        let body = blocks(&document.blocks, width, options.wrap, style, Opening::Line);
        Ok(body.trim_matches('\n').to_owned())
    }

    fn default_template(&self) -> Option<&'static str> {
        Some(include_str!("templates/default.typst"))
    }

    fn body_ends_with_newline(&self) -> bool {
        true
    }

    fn toc_style(&self) -> TocStyle {
        TocStyle::Native
    }

    fn numbers_sections_natively(&self) -> bool {
        true
    }
}

/// A fragment of rendered inline content awaiting line filling: words, which never break inside, and
/// the spaces between them.
#[derive(Debug, Clone)]
enum Fragment {
    /// A word opening with a line marker (see `is_line_marker`), escaped should it open a line.
    Marker(String),
    /// Any other word, or markup (`#strong[..]`, a link, …) carried whole.
    Atom(String),
    /// A breakable space.
    Space,
    /// A soft line break from the source: a breakable reflow point under `Auto`, a space under
    /// `None`, and a kept physical line break under `Preserve`. `bracketed` tells whether it sits
    /// inside a content block opened within the run, where a line break cannot end a heading.
    Soft { bracketed: bool },
}

/// How a rendered block leaves its last line: still open, ended, or followed by a blank line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BlockEnd {
    Open,
    Line,
    Blank,
}

pub(super) fn block_end(block: &Block) -> BlockEnd {
    match block {
        Block::Plain(_) | Block::RawBlock(..) | Block::Div(..) => BlockEnd::Open,
        // A heading's label sits on the line after it and leaves that line open.
        Block::Header(_, attr, _) if !attr.id.is_empty() => BlockEnd::Open,
        Block::Header(..) => BlockEnd::Line,
        _ => BlockEnd::Blank,
    }
}

/// Where content opens, which decides how a line marker heading it is escaped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opening {
    /// At the start of a line, where a word opening with a marker character is escaped.
    Line,
    /// After a list marker or a content block's bracket.
    /// There Typst reads a marker only before whitespace. `line_end` tells whether a line end
    /// follows the content, and `column` how far past the content's indent its first line starts,
    /// which wrapping counts.
    Block { line_end: bool, column: usize },
}

/// Render a block sequence without the spacing its last block asks for.
fn blocks(
    items: &[Block],
    width: usize,
    wrap: WrapMode,
    style: TextStyle,
    opening: Opening,
) -> String {
    let mut out = spaced_blocks(items, width, wrap, style, opening);
    out.truncate(out.trim_end_matches('\n').len());
    out
}

/// Render a block sequence with its boundary spacing: a leading newline when a blank line must
/// precede the first block, and a trailing newline or blank line as the last block ends. Content
/// opening inside a block first ends that line before a leading blank line.
fn spaced_blocks(
    items: &[Block],
    width: usize,
    wrap: WrapMode,
    style: TextStyle,
    opening: Opening,
) -> String {
    let mut run = BlockRun {
        out: String::new(),
        end: BlockEnd::Open,
        has_text: false,
        opening,
    };
    run.extend(items, width, wrap, style);
    match run.end {
        BlockEnd::Blank if run.has_text => run.out.push_str("\n\n"),
        BlockEnd::Blank | BlockEnd::Line => run.out.push('\n'),
        BlockEnd::Open => {}
    }
    run.out
}

/// A division led by a heading without a label of its own dissolves into its blocks: the heading,
/// which takes the division's label, and the blocks after it.
pub(super) fn dissolved_division(block: &Block) -> Option<(Block, &[Block])> {
    let Block::Div(attr, inner) = block else {
        return None;
    };
    let (Block::Header(level, heading, title), rest) = inner.split_first()? else {
        return None;
    };
    if !heading.id.is_empty() {
        return None;
    }
    let heading = Attr {
        id: attr.id.clone(),
        ..heading.as_ref().clone()
    };
    Some((
        Block::Header(*level, Box::new(heading), title.clone()),
        rest,
    ))
}

/// A block sequence being rendered, with the spacing state its next block needs.
struct BlockRun {
    out: String,
    end: BlockEnd,
    has_text: bool,
    /// Where the first block opens.
    opening: Opening,
}

impl BlockRun {
    /// Append `items`, splicing in the blocks of each division [`dissolved_division`] dissolves.
    fn extend(&mut self, items: &[Block], width: usize, wrap: WrapMode, style: TextStyle) {
        for (index, item) in items.iter().enumerate() {
            if let Some((heading, rest)) = dissolved_division(item) {
                self.push(&heading, true, width, wrap, style);
                carta_core::with_stack(|| self.extend(rest, width, wrap, style));
            } else {
                self.push(item, index + 1 < items.len(), width, wrap, style);
            }
        }
    }

    /// Append one block; `followed` tells whether more blocks follow it.
    fn push(
        &mut self,
        item: &Block,
        followed: bool,
        width: usize,
        wrap: WrapMode,
        style: TextStyle,
    ) {
        let opening = match self.opening {
            _ if self.has_text || self.end == BlockEnd::Blank => Opening::Line,
            Opening::Block { line_end, column } => Opening::Block {
                line_end: line_end || followed || block_end(item) != BlockEnd::Open,
                column,
            },
            Opening::Line => Opening::Line,
        };
        let piece = block(item, width, wrap, style, opening);
        if piece.is_empty() {
            match item {
                Block::Para(_) | Block::LineBlock(_) => self.end = BlockEnd::Blank,
                // Spaces after a marker or bracket still end its line.
                Block::Plain(inlines)
                    if matches!(opening, Opening::Block { .. }) && has_space(inlines) =>
                {
                    self.has_text = true;
                }
                _ => {}
            }
            return;
        }
        if matches!(item, Block::HorizontalRule) {
            self.end = BlockEnd::Blank;
        }
        // A kept soft break closing the previous block already ended its line.
        if self.has_text && !self.out.ends_with('\n') {
            self.out.push('\n');
        }
        if self.end == BlockEnd::Blank {
            if !self.has_text && self.opening != Opening::Line {
                self.out.push('\n');
            }
            if !self.out.ends_with("\n\n") {
                self.out.push('\n');
            }
        }
        self.out.push_str(&piece);
        self.has_text = true;
        self.end = block_end(item);
    }
}

/// Block content set on the lines below an opening delimiter, each indented; nothing when empty.
fn nested_lines(body: &str, indent: &str) -> String {
    if body.is_empty() {
        String::new()
    } else {
        indent_continuation(&format!("\n{body}"), indent)
    }
}

/// Spaced block content in brackets opened mid-line, with later lines indented. A closing bracket
/// on a line of its own is indented too.
/// Keeps the space that ends block content set before a bracket closing its last line: a final
/// plain block ending in a space, or in a soft break unless line breaks are kept.
pub(super) fn keep_closing_space(body: &mut String, content: &[Block], wrap: WrapMode) {
    let spaced = match content.last() {
        Some(Block::Plain(inlines)) => match inlines.last() {
            Some(Inline::Space) => true,
            Some(Inline::SoftBreak) => wrap != WrapMode::Preserve,
            _ => false,
        },
        _ => false,
    };
    if spaced && !body.ends_with([' ', '\n']) {
        body.push(' ');
    }
}

pub(super) fn bracketed(body: &str, indent: &str) -> String {
    let mut out = String::from("[");
    out.push_str(&indent_continuation(body, indent));
    if body.ends_with('\n') {
        out.push_str(indent);
    }
    out.push(']');
    out
}

/// Prefix every line after the first with `indent`, leaving blank lines bare.
pub(super) fn indent_continuation(body: &str, indent: &str) -> String {
    let mut out = String::new();
    for (index, line) in body.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
            if !line.is_empty() {
                out.push_str(indent);
            }
        }
        out.push_str(line);
    }
    out
}

/// Render one block opening at `opening`.
fn block(
    value: &Block,
    width: usize,
    wrap: WrapMode,
    style: TextStyle,
    opening: Opening,
) -> String {
    match value {
        Block::Plain(items) | Block::Para(items) => {
            fill_inlines(items, width, wrap, style, opening)
        }
        Block::Header(level, attr, items) => header(*level, attr, items, width, wrap, style),
        Block::CodeBlock(attr, text) => code_block(attr, text, style),
        Block::RawBlock(format, text) => raw_passthrough(format, text),
        Block::BlockQuote(items) => {
            format!(
                "#quote(block: true)[{}\n]",
                nested_lines(&blocks(items, width, wrap, style, Opening::Line), "")
            )
        }
        Block::BulletList(items) => bullet_list(items, width, wrap, style),
        Block::OrderedList(list_attrs, items) => {
            ordered_list(list_attrs, items, width, wrap, style)
        }
        Block::DefinitionList(items) => definition_list(items, width, wrap, style),
        Block::HorizontalRule => "#horizontalrule".to_owned(),
        Block::LineBlock(lines) => {
            fill_inlines(&lines.join(&Inline::LineBreak), width, wrap, style, opening)
        }
        Block::Table(table) => render_table(table, width, wrap, style),
        Block::Figure(attr, caption, items) => figure(attr, caption, items, width, wrap, style),
        Block::Div(attr, items) => div(attr, items, width, wrap, style),
    }
}

fn header(
    level: i64,
    attr: &Attr,
    items: &[Inline],
    width: usize,
    wrap: WrapMode,
    style: TextStyle,
) -> String {
    let content = |block_start| {
        let spacing = if block_start {
            Spacing::content_block(wrap)
        } else {
            Spacing::line_bound(wrap)
        };
        inline_run(items, width, wrap, style, spacing, block_start)
    };
    let heading = if attr.classes.iter().any(|class| class == "unnumbered") {
        let text = content(true);
        format!("#heading(level: {level}, numbering: none)[{text}]")
    } else if level > 32 {
        format!("#heading(depth: {level})[{}]", content(true))
    } else {
        let depth = usize::try_from(level.max(1)).unwrap_or(1);
        format!("{} {}", "=".repeat(depth), content(false))
    };
    match label(&attr.id) {
        Some(rendered) => format!("{heading}\n{rendered}"),
        None => heading,
    }
}

/// A trailing label for a node carrying an identifier.
pub(super) fn label(id: &str) -> Option<String> {
    if id.is_empty() {
        return None;
    }
    let target = label_target(id);
    if target.starts_with('<') {
        Some(target)
    } else {
        Some(format!("#{target}"))
    }
}

/// The label for `id`: the `<id>` literal when every character may appear in one (a Unicode
/// identifier character, `-`, `.` or `:`), a `label("..")` call otherwise.
fn label_target(id: &str) -> String {
    if id.is_empty() {
        String::new()
    } else if id
        .chars()
        .all(|ch| unicode_ident::is_xid_continue(ch) || "-.:".contains(ch))
    {
        format!("<{id}>")
    } else {
        format!("label(\"{}\")", escape_string(id))
    }
}

fn code_block(attr: &Attr, text: &str, style: TextStyle) -> String {
    let fence = backtick_fence(text);
    let trailing = if text.is_empty() || text.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    match attr.classes.first().filter(|_| !style.plain_code) {
        Some(language) => format!("{fence}{language}\n{text}{trailing}{fence}"),
        None => format!("{fence}\n{text}{trailing}{fence}"),
    }
}

/// A backtick fence at least one tick longer than the longest backtick run in the payload, so the
/// fence cannot be closed early by the content.
fn backtick_fence(text: &str) -> String {
    let mut longest = 0usize;
    let mut current = 0usize;
    for ch in text.chars() {
        if ch == '`' {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    "`".repeat(longest.max(2) + 1)
}

fn bullet_list(items: &[Vec<Block>], width: usize, wrap: WrapMode, style: TextStyle) -> String {
    let loose = !list_is_tight(items);
    let mut lines = Vec::new();
    for item in items {
        lines.push(list_item("- ", item, width, wrap, style));
    }
    lines.join(if loose { "\n\n" } else { "\n" })
}

fn ordered_list(
    attrs: &ListAttributes,
    items: &[Vec<Block>],
    width: usize,
    wrap: WrapMode,
    style: TextStyle,
) -> String {
    let loose = !list_is_tight(items);
    let mut lines = Vec::new();
    for item in items {
        lines.push(list_item("+ ", item, width, wrap, style));
    }
    let body = lines.join(if loose { "\n\n" } else { "\n" });
    if is_default_enum(attrs) {
        body
    } else {
        format!(
            "#block[\n#set enum(numbering: \"{}\", start: {})\n{body}\n]",
            enum_numbering(attrs),
            attrs.start,
        )
    }
}

/// Whether an ordered list uses Typst's implicit `+` numbering: decimal style, period delimiter, and
/// a start of one. Anything else is rendered through an explicit `#set enum` rule.
fn is_default_enum(attrs: &ListAttributes) -> bool {
    attrs.start == 1
        && matches!(
            attrs.style,
            ListNumberStyle::DefaultStyle | ListNumberStyle::Decimal
        )
        && matches!(
            attrs.delim,
            ListNumberDelim::DefaultDelim | ListNumberDelim::Period
        )
}

/// The `numbering` pattern string for an explicit enumeration: the style's sample numeral wrapped in
/// the delimiter (`1.`, `a)`, `(I)`, …).
fn enum_numbering(attrs: &ListAttributes) -> String {
    let numeral = match attrs.style {
        ListNumberStyle::LowerAlpha => "a",
        ListNumberStyle::UpperAlpha => "A",
        ListNumberStyle::LowerRoman => "i",
        ListNumberStyle::UpperRoman => "I",
        ListNumberStyle::DefaultStyle | ListNumberStyle::Decimal | ListNumberStyle::Example => "1",
    };
    match attrs.delim {
        ListNumberDelim::OneParen => format!("{numeral})"),
        ListNumberDelim::TwoParens => format!("({numeral})"),
        ListNumberDelim::Period | ListNumberDelim::DefaultDelim => format!("{numeral}."),
    }
}

/// Render one list item: the marker on its first line, with every continuation line indented to
/// align under the marker's text column.
fn list_item(
    marker: &str,
    item: &[Block],
    width: usize,
    wrap: WrapMode,
    style: TextStyle,
) -> String {
    let opening = Opening::Block {
        line_end: true,
        column: 0,
    };
    let body = blocks(
        item,
        width.saturating_sub(marker.len()),
        wrap,
        style,
        opening,
    );
    if body.is_empty() {
        return marker.trim_end().to_owned();
    }
    let indent = " ".repeat(marker.len());
    let mut out = String::new();
    for (index, line) in body.lines().enumerate() {
        if index > 0 {
            out.push('\n');
            if !line.is_empty() {
                out.push_str(&indent);
            }
        }
        out.push_str(line);
    }
    format!("{marker}{out}")
}

fn definition_list(
    items: &[(Vec<Inline>, Vec<Vec<Block>>)],
    width: usize,
    wrap: WrapMode,
    style: TextStyle,
) -> String {
    let mut lines = Vec::new();
    for (term, definitions) in items {
        let mut body = String::new();
        let mut opens_blank = false;
        for definition in definitions {
            let text = blocks(definition, width, wrap, style, Opening::Line);
            if text.is_empty() {
                // An empty paragraph before any content leaves a blank first line.
                opens_blank |= body.is_empty()
                    && definition.iter().any(|block| match block {
                        Block::Para(_) => true,
                        Block::Plain(inlines) => has_space(inlines),
                        _ => false,
                    });
                continue;
            }
            if !body.is_empty() {
                body.push_str("\n\n");
            }
            body.push_str(&text);
        }
        if opens_blank && !body.is_empty() {
            body.insert(0, '\n');
        }
        let term_style = TextStyle {
            term: true,
            ..style
        };
        lines.push(format!(
            "/ {}: #block[{}\n]",
            inline_run(
                term,
                width,
                wrap,
                term_style,
                Spacing::line_bound(wrap),
                false
            ),
            nested_lines(&body, "")
        ));
    }
    lines.join("\n\n")
}

fn div(attr: &Attr, items: &[Block], width: usize, wrap: WrapMode, style: TextStyle) -> String {
    let body = spaced_blocks(items, width, wrap, style, Opening::Line);
    let mut block = format!("#block[\n{body}");
    if !block.ends_with('\n') {
        block.push('\n');
    }
    block.push(']');
    match label(&attr.id) {
        Some(rendered) => format!("{block} {rendered}"),
        None => block,
    }
}

fn figure(
    attr: &Attr,
    caption: &Caption,
    items: &[Block],
    width: usize,
    wrap: WrapMode,
    style: TextStyle,
) -> String {
    let inner = figure_image(items).unwrap_or_else(|| {
        let mut body = spaced_blocks(
            items,
            width.saturating_sub(2),
            wrap,
            style,
            Opening::Block {
                line_end: false,
                column: "#figure([".len() - 2,
            },
        );
        keep_closing_space(&mut body, items, wrap);
        bracketed(&body, "  ")
    });
    let figure = format!(
        "#figure({inner},\n  caption: [{}\n  ]\n)",
        nested_lines(
            &blocks(
                &caption.long,
                width.saturating_sub(4),
                wrap,
                style,
                Opening::Line
            ),
            "    "
        )
    );
    match label(&attr.id) {
        Some(label) => format!("{figure}\n{label}"),
        None => figure,
    }
}

/// When a figure's body is a single image, the bare `image(..)` call carried directly as the
/// figure's content.
fn figure_image(items: &[Block]) -> Option<String> {
    match items {
        [Block::Plain(inlines) | Block::Para(inlines)] => match inlines.as_slice() {
            [Inline::Image(attr, alt, target)] => Some(image_call(attr, alt, target)),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests;
