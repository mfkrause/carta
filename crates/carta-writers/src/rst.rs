//! Render the document model as reStructuredText.

use std::collections::BTreeMap;

use carta_ast::{Block, Document, Format, Inline, MetaValue, single_block_inlines};
use carta_core::{Extension, Result, TocStyle, WrapMode, Writer, WriterOptions};

use crate::common::{
    FILL_COLUMN, NoteOrder, display_width, fill, fill_cell, fill_hang, has_space, indent_block,
    is_literate_code, literate_tracks, spaced_lines,
};

use self::block::{
    code_block, fences_quote, join_break, leaves_gap, marker_stands_alone, raw_block,
};
use self::inline::{flatten, to_pieces};

mod block;
mod inline;
mod table;

/// Width of the transition emitted for a horizontal rule.
const RULE_WIDTH: usize = 14;

/// Renders a document to reStructuredText.
#[derive(Debug, Default, Clone, Copy)]
pub struct RstWriter;

impl Writer for RstWriter {
    fn render_document(&self, document: &Document, options: &WriterOptions) -> Result<String> {
        let width = options.columns.unwrap_or(FILL_COLUMN);
        let render = |note_order| {
            let mut state = State {
                wrap: options.wrap,
                width,
                smart: options.extensions.contains(Extension::Smart),
                literate_code: options.extensions.contains(Extension::LiterateHaskell),
                note_order,
                ..State::default()
            };
            let body = state.blocks_to_string(&document.blocks, width, true);
            (state, body)
        };
        let (mut state, mut body) = render(NoteOrder::default());
        if let Some(plan) = state.note_order.plan(state.footnotes.len()) {
            (state, body) = render(plan);
        }
        let mut sections = Vec::new();
        if !body.is_empty() {
            if state.blank_tail && state.footnotes.is_empty() && state.substitutions.is_empty() {
                body.push('\n');
            }
            sections.push(body);
        }
        let notes: Vec<String> = state
            .note_order
            .arrange(std::mem::take(&mut state.footnotes))
            .into_iter()
            .filter(|entry| !entry.is_empty())
            .collect();
        if !notes.is_empty() {
            sections.push(join_blank_separated(notes));
        }
        if !state.substitutions.is_empty() {
            sections.push(state.substitutions.join("\n"));
        }
        Ok(join_blank_separated(sections))
    }

    fn default_template(&self) -> Option<&'static str> {
        Some(include_str!("templates/default.rst"))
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

    fn title_block(&self, document: &Document, _options: &WriterOptions) -> Result<Option<String>> {
        let mut parts = Vec::new();
        if let Some(line) = title_line(document.meta.get("title")) {
            let bar = "=".repeat(display_width(&line));
            parts.push(format!("{bar}\n{line}\n{bar}"));
        }
        if let Some(line) = title_line(document.meta.get("subtitle")) {
            let bar = "-".repeat(display_width(&line));
            parts.push(format!("{bar}\n{line}\n{bar}"));
        }
        Ok((!parts.is_empty()).then(|| parts.join("\n")))
    }

    fn template_flags(&self, document: &Document) -> Vec<&'static str> {
        let in_meta = document.meta.values().any(meta_writes_raw_tex);
        if in_meta || blocks_write_raw_tex(&document.blocks) {
            vec!["rawtex"]
        } else {
            Vec::new()
        }
    }
}

/// Whether raw content in `format` is written as a `raw-latex` role.
fn is_tex(format: &Format) -> bool {
    format.0.eq_ignore_ascii_case("latex") || format.0.eq_ignore_ascii_case("tex")
}

/// Whether a metadata value renders a `raw-latex` role, which a standalone document must define.
fn meta_writes_raw_tex(value: &MetaValue) -> bool {
    match value {
        MetaValue::MetaMap(values) => values.values().any(meta_writes_raw_tex),
        MetaValue::MetaList(values) => values.iter().any(meta_writes_raw_tex),
        MetaValue::MetaBlocks(blocks) => blocks_write_raw_tex(blocks),
        MetaValue::MetaInlines(inlines) => inlines_write_raw_tex(inlines),
        MetaValue::MetaBool(_) | MetaValue::MetaString(_) => false,
    }
}

/// Whether blocks render a `raw-latex` role. Short captions are left out, as they are not written.
fn blocks_write_raw_tex(blocks: &[Block]) -> bool {
    blocks.iter().any(|block| match block {
        Block::Plain(inlines) | Block::Para(inlines) | Block::Header(_, _, inlines) => {
            inlines_write_raw_tex(inlines)
        }
        Block::LineBlock(lines) => lines.iter().any(|line| inlines_write_raw_tex(line)),
        Block::BlockQuote(inner) | Block::Div(_, inner) => blocks_write_raw_tex(inner),
        Block::OrderedList(_, items) | Block::BulletList(items) => {
            items.iter().any(|item| blocks_write_raw_tex(item))
        }
        Block::DefinitionList(items) => items.iter().any(|(term, definitions)| {
            inlines_write_raw_tex(term)
                || definitions
                    .iter()
                    .any(|blocks| blocks_write_raw_tex(blocks))
        }),
        Block::Figure(_, caption, inner) => {
            blocks_write_raw_tex(&caption.long) || blocks_write_raw_tex(inner)
        }
        Block::Table(table) => {
            let bodies = table
                .bodies
                .iter()
                .flat_map(|body| body.head.iter().chain(&body.body));
            let mut rows = table.head.rows.iter().chain(bodies).chain(&table.foot.rows);
            blocks_write_raw_tex(&table.caption.long)
                || rows.any(|row| {
                    row.cells
                        .iter()
                        .any(|cell| blocks_write_raw_tex(&cell.content))
                })
        }
        Block::CodeBlock(..) | Block::RawBlock(..) | Block::HorizontalRule => false,
    })
}

/// Whether inlines render a `raw-latex` role. Citation affixes are left out, as they are not
/// written.
fn inlines_write_raw_tex(inlines: &[Inline]) -> bool {
    inlines.iter().any(|inline| match inline {
        Inline::RawInline(format, _) => is_tex(format),
        Inline::Emph(children)
        | Inline::Underline(children)
        | Inline::Strong(children)
        | Inline::Strikeout(children)
        | Inline::Superscript(children)
        | Inline::Subscript(children)
        | Inline::SmallCaps(children)
        | Inline::Quoted(_, children)
        | Inline::Cite(_, children)
        | Inline::Span(_, children)
        | Inline::Link(_, children, _)
        | Inline::Image(_, children, _) => inlines_write_raw_tex(children),
        Inline::Note(blocks) => blocks_write_raw_tex(blocks),
        Inline::Str(_)
        | Inline::Code(..)
        | Inline::Space
        | Inline::SoftBreak
        | Inline::LineBreak
        | Inline::Math(..) => false,
    })
}

/// Render a metadata value to a single reStructuredText title line, or `None` when it carries no
/// text. The line feeds an over/underlined title, whose rule length matches its display width.
fn title_line(value: Option<&MetaValue>) -> Option<String> {
    let inlines = match value? {
        MetaValue::MetaInlines(inlines) => inlines.clone(),
        MetaValue::MetaString(text) => vec![Inline::Str(text.clone())],
        MetaValue::MetaBlocks(blocks) => single_block_inlines(blocks).to_vec(),
        _ => return None,
    };
    let mut state = State::default();
    let line = flatten(state.tokens(&inlines)).trim().to_owned();
    (!line.is_empty()).then_some(line)
}

type DeferredState = (usize, usize, usize, usize, usize);

/// A laid-out block sequence and the facts about its opening that an enclosing marker needs.
struct Laid<'a> {
    text: String,
    /// The first block that produced output.
    lead: Option<&'a Block>,
    /// Whether the content opens on a blank line below a hanging marker.
    apart: bool,
}

/// Collects the deferred constructs accumulated during rendering: footnote definitions and image
/// substitution definitions, both emitted as their own sections after the document body. The counter
/// names images that carry no alt text.
#[derive(Debug)]
#[allow(clippy::struct_excessive_bools)]
struct State {
    footnotes: Vec<String>,
    note_order: NoteOrder,
    substitutions: Vec<String>,
    targets: Vec<String>,
    caption_depth: usize,
    fallback_count: usize,
    /// Substitution names already assigned, in assignment order. A repeated label falls back to a
    /// generated `image`-plus-counter name so each reference resolves to its own definition.
    used_names: Vec<String>,
    wrap: WrapMode,
    /// The fill column the document body lays out to.
    width: usize,
    /// Set while laying out the content of a table cell, whose field reflows to its column width
    /// even when the document is not auto-wrapped.
    in_cell: bool,
    /// Whether `smart` punctuation is rendered: quotes become straight ASCII and Unicode dashes and
    /// the ellipsis collapse to their ASCII forms, rather than passing through as literal Unicode.
    smart: bool,
    literate_code: bool,
    table_measurements: BTreeMap<(usize, DeferredState), [Vec<usize>; 3]>,
    /// Whether the output so far closes on a block quote that renders nothing yet holds more than
    /// empty text, which leaves a blank line where the document ends.
    blank_tail: bool,
    /// Whether the block quote laid out last opens on a blank line, read right after laying it out.
    quote_apart: bool,
    /// Set while measuring a table cell's natural width, which counts every space the content holds.
    measuring: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            footnotes: Vec::new(),
            note_order: NoteOrder::default(),
            substitutions: Vec::new(),
            targets: Vec::new(),
            caption_depth: 0,
            fallback_count: 0,
            used_names: Vec::new(),
            wrap: WrapMode::default(),
            width: FILL_COLUMN,
            in_cell: false,
            smart: false,
            literate_code: false,
            table_measurements: BTreeMap::new(),
            blank_tail: false,
            quote_apart: false,
            measuring: false,
        }
    }
}

impl State {
    /// Render a block sequence into the document's default layout. Consecutive blocks are separated
    /// by a blank line, except that plain text or passthrough is followed by a single newline when
    /// the next block can sit directly beneath it (see [`join_break`]). Blocks that render empty are
    /// dropped, though an empty paragraph or container still leaves its blank line.
    fn blocks_to_string(&mut self, blocks: &[Block], width: usize, top: bool) -> String {
        self.blocks_laid(blocks, width, top, false)
    }

    /// Render a block sequence as [`Self::blocks_to_string`], but when `hang` is set the first
    /// non-empty block keeps a space that opens it, so a list item's text keeps the gap the source
    /// put after the marker rather than collapsing it against the marker.
    fn blocks_laid(&mut self, blocks: &[Block], width: usize, top: bool, hang: bool) -> String {
        self.blocks_led(blocks, width, top, hang).text
    }

    /// Render a block sequence as [`Self::blocks_laid`], also reporting what an enclosing marker or
    /// directive needs to shape its opening around what actually renders.
    fn blocks_led<'a>(
        &mut self,
        blocks: &'a [Block],
        width: usize,
        top: bool,
        hang: bool,
    ) -> Laid<'a> {
        let mut out = String::new();
        let mut previous: Option<&Block> = None;
        let mut lead: Option<&'a Block> = None;
        let mut apart: Option<bool> = None;
        let mut gap = false;
        let mut after_fence = false;
        let mut above: Option<&Block> = None;
        for block in blocks {
            let tail_before = std::mem::take(&mut self.blank_tail);
            let text = self.block_laid(block, width, top, hang && lead.is_none());
            let after_plain = matches!(above.replace(block), Some(Block::Plain(_)));
            if text.is_empty()
                && hang
                && previous.is_none()
                && matches!(block, Block::Plain(inlines) if has_space(inlines))
            {
                // Spaces after the marker still end its line.
                previous = Some(block);
                lead = Some(block);
                apart.get_or_insert(false);
                continue;
            }
            if text.is_empty() {
                // A plain run absorbs the blank line an empty quote right below it leaves.
                self.blank_tail = (self.blank_tail && !after_plain) || tail_before;
                // A quote fence still marks where an empty quote follows indented content.
                if let Some(prev) = previous
                    && fences_quote(prev, block, after_fence)
                {
                    join_break(&mut out, prev, block, gap, "");
                    out.push_str("..");
                    after_fence = true;
                    previous = Some(block);
                }
                if leaves_gap(block) {
                    gap = true;
                    apart.get_or_insert(true);
                }
                continue;
            }
            let opens_apart = if matches!(block, Block::BlockQuote(_)) {
                self.quote_apart
            } else {
                marker_stands_alone(block)
            };
            apart.get_or_insert(opens_apart);
            let mut rest = text.as_str();
            if let Some(prev) = previous {
                let fence = fences_quote(prev, block, after_fence);
                rest = join_break(&mut out, prev, block, gap, rest);
                if fence {
                    out.push_str("..\n\n");
                }
                after_fence = fence;
            }
            out.push_str(rest);
            previous = Some(block);
            gap = false;
            lead.get_or_insert(block);
        }
        Laid {
            text: out,
            lead,
            apart: apart.unwrap_or(false),
        }
    }

    /// Fill inline content to `width` under the active wrap mode. Inside a table cell the field
    /// reflows to its column width even when the document is not auto-wrapped. With `hang`, a space
    /// that opens the content is kept rather than dropped.
    fn lay(&mut self, inlines: &[Inline], width: usize, hang: bool) -> String {
        let pieces = to_pieces(self.tokens(inlines));
        if self.measuring {
            spaced_lines(&pieces, self.wrap)
        } else if self.in_cell {
            fill_cell(&pieces, width, self.wrap)
        } else if hang {
            fill_hang(&pieces, width, self.wrap)
        } else {
            fill(&pieces, width, self.wrap)
        }
    }

    fn block_laid(&mut self, block: &Block, width: usize, top: bool, hang: bool) -> String {
        let target_start = self.targets.len();
        let body = match block {
            Block::Plain(inlines) => self.plain(inlines, width, hang),
            Block::Para(inlines) => self.para(inlines, width, hang),
            Block::Header(level, attr, inlines) => self.header(*level, attr, inlines, width, top),
            Block::CodeBlock(attr, text) if self.literate_code && is_literate_code(attr) => {
                let body = literate_tracks(text);
                if attr.id.is_empty() {
                    body
                } else {
                    format!(".. _{}:\n\n{body}", attr.id)
                }
            }
            Block::CodeBlock(attr, text) => code_block(attr, text),
            Block::RawBlock(format, text) => raw_block(format, text),
            Block::BlockQuote(blocks) => {
                let laid = self.blocks_led(blocks, width.saturating_sub(3), false, false);
                self.quote_apart = laid.apart;
                let body = laid.text;
                if body.is_empty() {
                    self.blank_tail |= blocks.iter().any(leaves_blank_line);
                    String::new()
                } else {
                    indent_block(&body, "   ", "   ")
                }
            }
            Block::BulletList(items) => self.bullet_list(items, width),
            Block::OrderedList(attrs, items) => self.ordered_list(attrs, items, width),
            Block::DefinitionList(items) => self.definition_list(items, width),
            Block::HorizontalRule => "-".repeat(RULE_WIDTH),
            Block::Table(table) => self.table(table),
            Block::Figure(attr, caption, blocks) => self.figure(attr, caption, blocks, width),
            Block::Div(attr, blocks) => self.div(attr, blocks, width),
            Block::LineBlock(lines) => {
                let rendered: Vec<String> = lines
                    .iter()
                    .map(|line| self.render_line(line, width))
                    .collect();
                rendered.join("\n")
            }
        };
        if self.caption_depth > 0 || self.targets.len() == target_start {
            return body;
        }
        let start = target_start.min(self.targets.len());
        let mut output = String::new();
        for target in self.targets.drain(start..) {
            output.push_str(".. _");
            output.push_str(&target);
            output.push_str(":\n\n");
        }
        output.push_str(&body);
        output.trim_end_matches('\n').to_owned()
    }
}

/// Whether a block inside a block quote that renders nothing still leaves a blank line: anything but
/// plain text made only of empty strings and empty reStructuredText passthrough.
fn leaves_blank_line(block: &Block) -> bool {
    match block {
        Block::Plain(inlines) => !inlines
            .iter()
            .all(|inline| matches!(inline, Inline::Str(text) if text.is_empty())),
        Block::RawBlock(format, text) => !(text.is_empty() && format.0.eq_ignore_ascii_case("rst")),
        _ => true,
    }
}

/// Join document parts across a blank line that merges with blank lines already closing a part.
fn join_blank_separated(parts: Vec<String>) -> String {
    let mut out = String::new();
    for part in parts {
        if !out.is_empty() {
            out.push('\n');
            if !out.ends_with("\n\n") {
                out.push('\n');
            }
        }
        out.push_str(&part);
    }
    out
}

#[cfg(test)]
mod tests;
