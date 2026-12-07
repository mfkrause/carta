//! Render the document model as Djot markup.

mod attributes;
mod blocks;
mod escaping;
mod inlines;
mod layout;
mod sections;
mod tables;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use carta_ast::{Block, Document};
use carta_core::{BodyEnding, BodyOpening, Result, WrapMode, Writer, WriterOptions, budget};

use crate::common::{FILL_COLUMN, offset_as_i64};

/// Renders a document as Djot markup.
#[derive(Debug, Default, Clone, Copy)]
pub struct DjotWriter;

impl Writer for DjotWriter {
    fn render_document(&self, document: &Document, options: &WriterOptions) -> Result<String> {
        self.write_body(document, options).map(|(body, _)| body)
    }

    fn write_body(
        &self,
        document: &Document,
        options: &WriterOptions,
    ) -> Result<(String, BodyOpening)> {
        budget::scope(document, || {
            Ok(render_sections(document, options, Level::Body))
        })
    }

    fn default_template(&self) -> Option<&'static str> {
        Some(include_str!("templates/default.djot"))
    }

    fn body_ends_with_newline(&self) -> bool {
        true
    }

    fn write_meta_blocks(
        &self,
        blocks: &[Block],
        options: &WriterOptions,
    ) -> Result<Option<(String, BodyOpening)>> {
        let line_ended = BodyOpening {
            ending: BodyEnding::Line,
            ..BodyOpening::default()
        };
        // No blocks still make a set value: a line end that shows only after text.
        if blocks.is_empty() {
            return Ok(Some((String::new(), line_ended)));
        }
        let document = Document {
            blocks: blocks.to_vec(),
            ..Document::default()
        };
        let (text, opening) = budget::scope(&document, || {
            Ok(render_sections(&document, options, Level::Metadata))
        })?;
        // Notes end the value with their own line end; any other ending merges as a blank line.
        let layout = match opening.ending {
            BodyEnding::Line => line_ended,
            _ => BodyOpening::default(),
        };
        Ok(Some((text.trim_end_matches('\n').to_owned(), layout)))
    }
}

/// Where the blocks being rendered stand in the document.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    /// The document body, whose headings open sections.
    Body,
    /// A metadata value, whose blocks render as inside a container.
    Metadata,
}

/// Renders `document` at `level`. A heading met before the section heading that implies its
/// identifier needs a second pass, which then knows every implied identifier from the start.
fn render_sections(
    document: &Document,
    options: &WriterOptions,
    level: Level,
) -> (String, BodyOpening) {
    let (body, implied) = budget::refunded(|| render(document, options, level, BTreeSet::new()));
    match implied {
        Some(implied) => render(document, options, level, implied).0,
        None => body,
    }
}

/// Joins the body's rendered `lines` and fits `opening` to how they end.
fn body_text(blocks: &[Block], lines: &[String], opening: &mut BodyOpening) -> String {
    if lines.is_empty() {
        blank_body(blocks, opening);
        // The fragment's own final line end shows the last of them.
        return "\n".repeat(opening.hard_lines.saturating_sub(1));
    }
    if lines.last().is_some_and(String::is_empty) {
        opening.ending = BodyEnding::Soft;
    }
    lines.join("\n")
}

/// Fits `opening` to a body whose blocks render no line: a raw block of newlines opening it shows
/// all but one of them, a lone newline stands for an empty line, and no blocks or content-less
/// wrappers alone only end a line.
fn blank_body(blocks: &[Block], opening: &mut BodyOpening) {
    if blocks::is_hollow(blocks) {
        opening.ending = BodyEnding::Break;
        return;
    }
    let Some(Block::RawBlock(format, text)) = blocks::first_unwrapped(blocks) else {
        return;
    };
    if format.0 != "djot" || !text.bytes().all(|byte| byte == b'\n') {
        return;
    }
    if text.len() > 1 {
        *opening = BodyOpening {
            hard_lines: text.len().saturating_sub(1),
            ..BodyOpening::default()
        };
    } else if !text.is_empty() && opening.empty_lines == 0 {
        *opening = BodyOpening {
            empty_lines: 1,
            ..BodyOpening::default()
        };
    }
}

/// Renders `document` and the blank lines it opens with, given the implied section identifiers.
/// Also returns every implied identifier when a heading kept one of those in `implied_ids`, so the
/// caller renders again.
fn render(
    document: &Document,
    options: &WriterOptions,
    level: Level,
    implied_ids: BTreeSet<String>,
) -> ((String, BodyOpening), Option<BTreeSet<String>>) {
    let slot = options.slot;
    let mut state = State::new(options, level, implied_ids);
    let (mut lines, gap, soft, _) = state.blocks_with_gap(&document.blocks, state.width);
    let mut opening = std::mem::take(&mut state.body_opening);
    if !gap {
        // Template text before the first line stands in for the prefixes of quotes opening it.
        if slot.column > 0
            && soft.is_none()
            && let Some(first) = lines.first_mut()
        {
            *first = blocks::strip_quote_prefixes(first, &document.blocks).to_owned();
        }
        opening.marked_line = soft;
    }
    let mut out = body_text(&document.blocks, &lines, &mut opening);
    let mut soft_end = state.flow.soft_end;
    let mut notes = BTreeMap::new();
    let mut order = Vec::new();
    let mut position = 0;
    state.scope.in_note = true;
    loop {
        // Notes met so far follow the queue: those never referenced (from heading identifiers)
        // first, by label text, then the referenced ones in the order met.
        let referenced: BTreeSet<usize> = state.referenced.iter().copied().collect();
        let mut met: Vec<usize> = state
            .notes
            .keys()
            .filter(|label| !referenced.contains(label))
            .copied()
            .collect();
        met.sort_by_cached_key(ToString::to_string);
        met.append(&mut state.referenced);
        order.append(&mut met);
        notes.append(&mut state.notes);
        let Some(&label) = order.get(position) else {
            break;
        };
        position += 1;
        let Some(blocks) = notes.remove(&label) else {
            continue;
        };
        let mut definition = format!("[^{label}]: ");
        let width = state.width.map(|width| width.saturating_sub(4));
        let room = state
            .width
            .map(|width| offset_as_i64(width) - offset_as_i64(definition.len()));
        // An empty note, or a label wider than the line, ends the label line.
        let alone = blocks::is_hollow(&blocks) || room.is_some_and(|room| room < 0);
        let lines = if alone {
            definition.truncate(definition.trim_end().len());
            let mut lines = state.blocks_below_marker(&blocks, width, false);
            lines.insert(0, String::new());
            lines
        } else {
            state.flow.room = room;
            state.flow.overhang = definition.len().saturating_sub(4);
            state.marked_blocks(&blocks, width)
        };
        let note_soft_end = std::mem::take(&mut state.flow.soft_end);
        for (index, line) in lines.iter().enumerate() {
            if index == 0 {
                definition.push_str(blocks::strip_quote_prefixes(line, &blocks));
            } else if line.is_empty() {
                definition.push('\n');
            } else {
                definition.push_str("\n    ");
                definition.push_str(line);
            }
        }
        // A body or note ending in a blank line shares it.
        out.push_str(if out.ends_with('\n') || soft_end {
            "\n"
        } else {
            "\n\n"
        });
        soft_end = note_soft_end;
        out.push_str(&definition);
        opening.ending = BodyEnding::Line;
    }
    let rerender = !state.kept_ids.is_disjoint(&state.implied_ids);
    ((out, opening), rerender.then_some(state.implied_ids))
}

/// Rendering state shared across the document.
struct State {
    wrap: WrapMode,
    /// The fill width, or `None` when lines never wrap.
    width: Option<usize>,
    /// Columns the template's own text takes on the first line, before the first block.
    opening: usize,
    /// Whether the next bullet list uses `+` instead of `-`.
    bullet_flag: bool,
    /// Whether the block just rendered was a table written as a bullet list.
    listed_table: bool,
    /// Whether every item of the list rendered last keeps it tight.
    list_tight: bool,
    /// Delimited inline kinds currently open, innermost last.
    open_delimiters: Vec<inlines::Delimited>,
    /// Where in the document rendering currently is.
    scope: Scope,
    /// Line-start state shared between a container and its first block.
    flow: Flow,
    note_counter: usize,
    /// Labels of rendered note references, in rendering order.
    referenced: Vec<usize>,
    /// Note bodies by label.
    notes: BTreeMap<usize, Vec<Block>>,
    /// Implied autolink classes of the links inside the outermost link rendering, by text address.
    link_classes: Option<BTreeMap<usize, Option<&'static str>>>,
    /// The attributed text group pushed last, which an adjacent equal group extends.
    attributed: Option<inlines::Attributed>,
    /// Section identifiers equal to the identifier their heading's text implies; every heading
    /// omits these.
    implied_ids: BTreeSet<String>,
    /// Identifiers headings rendered with.
    kept_ids: BTreeSet<String>,
    /// How many block sequences enclose the block rendering.
    depth: usize,
    /// The blank lines the top-level blocks rendering nothing open the document with.
    body_opening: BodyOpening,
}

/// Where in the document the block being rendered sits.
#[derive(Default)]
struct Scope {
    /// Whether rendering is inside a container (quote, list item, note) or a metadata value, not
    /// the top level of the body.
    nested: bool,
    /// The identifier of the section the heading about to render opens, if it opens one.
    section_id: Option<String>,
    /// Whether a note definition is rendering, where the identifier pass takes no labels.
    in_note: bool,
    /// Whether content sits right of the first column (behind a quote prefix or a marker indent).
    indented: bool,
}

impl Scope {
    /// Enters a container's content, returning the scope to restore on leaving.
    fn enter_container(&mut self) -> (bool, bool) {
        (
            std::mem::replace(&mut self.nested, true),
            std::mem::replace(&mut self.indented, true),
        )
    }

    /// Restores the scope `enter_container` returned.
    fn leave_container(&mut self, (nested, indented): (bool, bool)) {
        self.nested = nested;
        self.indented = indented;
    }
}

/// How the block being rendered meets the line it starts on.
#[derive(Default)]
#[allow(clippy::struct_excessive_bools)]
struct Flow {
    /// Whether the next block starts on a line that already holds a marker.
    after_marker: bool,
    /// Whether blocks rendering nothing opened the current block sequence.
    leading_gap: bool,
    /// Whether the next block follows other blocks of its sequence, whose blank line separator
    /// swallows the line ends opening its text.
    after_blank: bool,
    /// Whether a blank line comes before the block sequence about to render, as before a
    /// definition; its first block takes it like a separator.
    blank_before: bool,
    /// The visible prefix of a blank line that the block just rendered opens with; it shows only
    /// after a fence or a marker.
    soft: Option<String>,
    /// The soft blank line opening the current block sequence.
    leading_soft: Option<String>,
    /// Columns left on the marker line when they differ from the width (a note label overhangs).
    room: Option<i64>,
    /// Columns the content opening the marker line sits right of the container's later lines (a
    /// note label is wider than its hang); a table row of several lines keeps them in line.
    overhang: usize,
    /// Whether the last line rendered so far ends with the space after a bare marker, which a
    /// tight item drops.
    marker_space: bool,
    /// Whether the block sequence just rendered holds only blank lines (quotes of empty content).
    blank_only: bool,
    /// How many quotes of empty content follow other blocks rendering nothing in a block sequence
    /// that renders nothing so far; any leaves a blank line at its end.
    trailing_softs: usize,
    /// Whether the lines rendered last end with a blank line behind a quote prefix, which
    /// separates like any blank line.
    soft_end: bool,
    /// How many quotes of empty content in a row (blocks rendering nothing aside) end the lines
    /// rendered last; a tight container keeps their blank line only for two or more.
    soft_run: usize,
}

impl State {
    /// The state for rendering at `level` in the slot of `options`, knowing `implied_ids` up front.
    fn new(options: &WriterOptions, level: Level, implied_ids: BTreeSet<String>) -> Self {
        let slot = options.slot;
        Self {
            wrap: options.wrap,
            // The template indents each continuation line by the slot's indent.
            width: match options.wrap {
                WrapMode::Auto => Some(
                    options
                        .columns
                        .unwrap_or(FILL_COLUMN)
                        .saturating_sub(slot.indent),
                ),
                _ => None,
            },
            opening: slot.column.saturating_sub(slot.indent),
            bullet_flag: false,
            listed_table: false,
            list_tight: true,
            open_delimiters: Vec::new(),
            scope: Scope {
                nested: level == Level::Metadata,
                ..Scope::default()
            },
            flow: Flow::default(),
            note_counter: 0,
            referenced: Vec::new(),
            notes: BTreeMap::new(),
            link_classes: None,
            attributed: None,
            implied_ids,
            kept_ids: BTreeSet::new(),
            depth: 0,
            body_opening: BodyOpening::default(),
        }
    }

    /// Whether filled lines begin at the page's first column.
    fn flush(&self) -> bool {
        !self.scope.indented
    }

    /// Columns of container prefixes and indentation around content filled at `width`, which
    /// are not yet laid down when the content opens a line.
    fn hang(&self, width: Option<usize>) -> usize {
        self.width
            .zip(width)
            .map_or(0, |(page, inner)| page.saturating_sub(inner))
    }

    /// Assigns the next note label to `blocks`, records them, and returns the label.
    fn note(&mut self, blocks: &[Block]) -> usize {
        let label = self.note_counter.saturating_add(1);
        self.note_counter = label;
        self.notes.insert(label, blocks.to_vec());
        label
    }
}
