//! Render the document model as Org markup.

use std::borrow::Cow;

use carta_ast::{
    Attr, Block, Caption, Cell, Citation, CitationMode, Document, Format, Inline, ListAttributes,
    ListNumberDelim, MathType, QuoteType, Row, Table, Target, Text, to_plain_text,
};
use carta_core::{Extension, Result, WrapMode, Writer, WriterOptions, budget};

use crate::common::normalized_table;
use crate::common::{
    FILL_COLUMN, NoteOrder, Piece, append_notes, attribute_value, display_width,
    drop_closing_soft_breaks, fill, fill_groups, fill_hang, indent_block, label_escapes_to,
    offset_as_i64, per_character_width, quote_marks, simple_table_rows, spaced_lines,
};

/// A list item's marker.
struct Marker<'a> {
    /// The marker text without its closing space; an ordered marker's start cookie may sit on a
    /// line of its own.
    head: &'a str,
    /// Whether the space closing the marker breaks when nothing more fits on its line, as an ordered
    /// marker's does, rather than always staying, as a bullet's does.
    breakable: bool,
    /// The indent of the item's continuation lines.
    rest: &'a str,
}

/// What a run of inlines lays out to, from least to most.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Extent {
    /// No characters at all.
    Empty,
    /// Only spaces, which vanish at the start of a line but still end a line that holds text.
    Spaces,
    /// Visible text.
    Text,
}

/// Number of dashes emitted for a horizontal rule.
const RULE_WIDTH: usize = 14;

/// Layout width for a table cell's content. Org table cells are never reflowed, so cell blocks are
/// rendered wide enough that filling never introduces a line break; the column is then sized to the
/// content's natural width.
const CELL_WIDTH: usize = 1_000_000;

/// Zero-width space used to keep a line's leading character from being read as Org syntax.
const ZERO_WIDTH_SPACE: char = '\u{200b}';

/// Renders a document to Org text.
#[derive(Debug, Default, Clone, Copy)]
pub struct OrgWriter;

impl Writer for OrgWriter {
    fn render_document(&self, document: &Document, options: &WriterOptions) -> Result<String> {
        budget::scope(document, || {
            let slot = options.slot;
            // The template indents each continuation line by the slot's indent.
            let width = options
                .columns
                .unwrap_or(FILL_COLUMN)
                .saturating_sub(slot.indent);
            let opening = slot.column.saturating_sub(slot.indent);
            let render = |note_order| {
                let mut state = State {
                    wrap: options.wrap,
                    width,
                    smart: options.extensions.contains(Extension::Smart),
                    task_lists: options.extensions.contains(Extension::TaskLists),
                    citations: options.extensions.contains(Extension::Citations),
                    notes: Vec::new(),
                    note_order,
                    cell_notes: None,
                    sizing: None,
                    lead: None,
                };
                let body = state.blocks(&document.blocks, width, false, opening);
                (state, body)
            };
            let (mut state, mut body) = render(NoteOrder::default());
            if let Some(plan) = state.note_order.plan(state.notes.len()) {
                (state, body) = render(plan);
            }
            Ok(append_notes(body, &state.note_order.arrange(state.notes)))
        })
    }

    fn default_template(&self) -> Option<&'static str> {
        Some(include_str!("templates/default.org"))
    }

    fn body_ends_with_newline(&self) -> bool {
        true
    }
}

/// Rendering state: the fill mode and column, whether smart punctuation and task-list checkboxes and
/// citation syntax are honored, and the footnote definitions gathered for the trailing section.
struct State {
    wrap: WrapMode,
    /// The document's fill column, used both for body layout and for footnote-definition bodies.
    width: usize,
    /// Whether quotation marks render as straight ASCII rather than curly glyphs.
    smart: bool,
    /// Whether a leading checkbox character becomes an Org `[ ]`/`[X]` marker.
    task_lists: bool,
    /// Whether a citation renders as Org `[cite:…]` syntax rather than its fallback inlines.
    citations: bool,
    /// Footnote bodies by slot, emitted after the body.
    notes: Vec<String>,
    note_order: NoteOrder,
    /// The footnote markers given out while laying out the current table cell, for its sizing pass
    /// to replay; `None` outside a cell.
    cell_notes: Option<Vec<String>>,
    /// Set while sizing a table cell: the footnote markers still to replay. Content then lays out
    /// with every space it holds, each one a column the cell must reserve.
    sizing: Option<std::vec::IntoIter<String>>,
    /// Pieces that open the next paragraph or plain block laid out: a definition's term.
    lead: Option<Run>,
}

impl State {
    /// Render a sequence of blocks, separating each from the previous by a blank line, except that a
    /// heading or plain block is followed by a single newline. When `hang_first` is set the first
    /// visible block is laid out for a hanging marker (its leading space is kept and it is not
    /// protected with a zero-width space), and an empty opening paragraph stays as an empty first
    /// line.
    fn blocks(
        &mut self,
        blocks: &[Block],
        width: usize,
        hang_first: bool,
        initial_column: usize,
    ) -> String {
        let mut out = String::new();
        self.blocks_into(&mut out, blocks, width, hang_first, initial_column, 0);
        out
    }

    /// Render the body of a fenced block, with whether it stands apart from its opening fence by a
    /// blank line: it opens with a block that does, or with an empty paragraph before other output.
    fn fenced_body(&mut self, blocks: &[Block], width: usize) -> (String, bool) {
        let mut out = String::new();
        let opened_empty = self.blocks_into(&mut out, blocks, width, false, 0, 0);
        let apart = opened_empty || opens_apart(blocks);
        (out, apart)
    }

    /// Append a block sequence as [`State::blocks`] renders it, each line after the first `indent`
    /// columns in, and return whether it opened with an empty paragraph before other output. A list
    /// lays out in place at that depth, so deep nesting copies no enclosing text.
    fn blocks_into(
        &mut self,
        out: &mut String,
        blocks: &[Block],
        width: usize,
        hang_first: bool,
        initial_column: usize,
        indent: usize,
    ) -> bool {
        let mut sequence = Vec::with_capacity(blocks.len());
        push_sequence(blocks, &mut sequence);
        let entry = out.len();
        let mut opens_empty = false;
        // A skipped empty block that stands apart still leaves its blank line before the next block.
        let mut skipped_para = false;
        let mut previous: Option<&Block> = None;
        for (block, cell_source) in sequence {
            let first = previous.is_none();
            let initial = if first { initial_column } else { 0 };
            let mark = out.len();
            if let Some(prev) = previous {
                out.push_str(if skipped_para {
                    "\n\n"
                } else {
                    block_separator(prev, block)
                });
            }
            let emitted = match block {
                Block::BulletList(_) | Block::OrderedList(..) => {
                    if !first {
                        pad(out, indent);
                    }
                    let start = out.len();
                    self.list_into(out, block, width, initial, indent);
                    out.len() > start
                }
                _ => {
                    let mut text = match block {
                        Block::CodeBlock(attr, text) if cell_source => {
                            code_block(attr, text, "jupyter-")
                        }
                        _ => self.block(block, width, hang_first && first, initial),
                    };
                    if !text.is_empty() {
                        if first && hang_first && leading_blank(block) {
                            text.insert_str(0, "\n\n");
                        }
                        push_indented(out, &text, indent, !first);
                    }
                    !text.is_empty()
                }
            };
            if !emitted {
                out.truncate(mark);
                match block {
                    Block::Para(_)
                    | Block::Table(_)
                    | Block::Figure(..)
                    | Block::BulletList(_)
                    | Block::OrderedList(..)
                    | Block::DefinitionList(_) => {
                        skipped_para |= !first;
                        if first && !opens_empty {
                            opens_empty = true;
                            if hang_first {
                                previous = Some(block);
                            }
                        }
                    }
                    // Spaces after a marker or other text still end that line.
                    Block::Plain(inlines)
                        if first
                            && (hang_first || initial > 0)
                            && self.extent(inlines) == Extent::Spaces =>
                    {
                        previous = Some(block);
                    }
                    Block::Plain(_) | Block::RawBlock(..) => {}
                    // An empty block that is set off from its neighbours keeps its blank line.
                    _ if trailing_blank(block) || leading_blank(block) => {
                        skipped_para |= !first;
                        if first && hang_first {
                            previous = Some(block);
                        }
                    }
                    _ => {}
                }
                continue;
            }
            skipped_para = false;
            previous = Some(block);
        }
        opens_empty && out.len() > entry
    }

    fn block(&mut self, block: &Block, width: usize, hang: bool, initial_column: usize) -> String {
        match block {
            Block::Plain(inlines) | Block::Para(inlines) => {
                self.leaf(inlines, width, hang, initial_column)
            }
            Block::LineBlock(lines) => self.line_block(lines),
            Block::CodeBlock(attr, text) => code_block(attr, text, ""),
            Block::RawBlock(format, text) => raw_block(format, text),
            Block::BlockQuote(blocks) => {
                let (mut body, apart) = self.fenced_body(blocks, width);
                self.chomp(&mut body, 0, blocks);
                fence("#+begin_quote", &set_off(apart, body), "#+end_quote")
            }
            Block::OrderedList(..) | Block::BulletList(_) => {
                let mut out = String::new();
                self.list_into(&mut out, block, width, initial_column, 0);
                out
            }
            Block::DefinitionList(items) => self.definition_list(items, width),
            Block::Header(level, attr, inlines) => self.header(*level, attr, inlines),
            Block::HorizontalRule => "-".repeat(RULE_WIDTH),
            Block::Table(table) => self.table(table, width),
            Block::Figure(attr, caption, blocks) => self.figure(attr, caption, blocks, width),
            Block::Div(attr, blocks) => self.div(attr, blocks, width),
        }
    }

    /// Render a paragraph or plain block: fill its inlines to `width`, guarding each line that opens
    /// with literal `*`, `#`, or `|` (see [`Run`]). The first line opens a line of its own unless it
    /// follows a hanging marker or starts `initial_column` columns in.
    fn leaf(
        &mut self,
        inlines: &[Inline],
        width: usize,
        hang: bool,
        initial_column: usize,
    ) -> String {
        let mut run = self.lead.take().unwrap_or_default();
        self.pieces(inlines, &mut run);
        if self.sizing.is_some() {
            return spaced_lines(&run.pieces, self.wrap);
        }
        let flags = run.guard_flags();
        let pieces = separate_characters(run.pieces);
        let filled = if initial_column > 0 {
            fill_groups(&pieces, &[], width, initial_column, hang, self.wrap)
        } else if hang {
            fill_hang(&pieces, width, self.wrap)
        } else {
            fill(&pieces, width, self.wrap)
        };
        settle_guards(filled, &flags, !hang && initial_column == 0)
    }

    fn line_block(&mut self, lines: &[Vec<Inline>]) -> String {
        let rendered: Vec<String> = lines
            .iter()
            .map(|line| {
                let text = flatten_run(self.run(line), true);
                if text.is_empty() {
                    String::new()
                } else {
                    format!("  {text}")
                }
            })
            .collect();
        fence("#+begin_verse", &rendered.join("\n"), "#+end_verse")
    }

    fn header(&mut self, level: i64, attr: &Attr, inlines: &[Inline]) -> String {
        let level = usize::try_from(level.max(1)).unwrap_or(usize::MAX);
        budget::charge(level);
        if budget::exhausted() {
            return String::new();
        }
        let stars = "*".repeat(level);
        let (title, tags) = heading_tags(inlines);
        let end = title
            .iter()
            .rposition(|inline| !matches!(inline, Inline::Space))
            .map_or(0, |index| index + 1);
        let mut run = self.run(title.get(..end).unwrap_or_default());
        // The headline ends its own line, so closing line breaks need no newline of their own.
        if self.wrap == WrapMode::Preserve {
            drop_closing_soft_breaks(&mut run.pieces);
        }
        if matches!(run.pieces.last(), Some(Piece::Hard)) {
            run.pieces.pop();
        }
        let text = flatten_run(run, false);
        let mut heading = format!("{stars} {text}");
        if !tags.is_empty() {
            let tags = format!(":{}:", tags.join(":"));
            heading.truncate(heading.trim_end().len());
            let used = display_width(&heading) + display_width(&tags);
            heading.push_str(&" ".repeat(self.width.saturating_sub(used).max(1)));
            heading.push_str(&tags);
        }
        let props = properties(attr);
        if props.is_empty() {
            heading
        } else {
            format!("{heading}\n{props}")
        }
    }

    /// Append a bullet or ordered list whose first line starts `initial_column` columns in and whose
    /// other lines sit `indent` columns in. A loose list, or an item whose content ends in a block
    /// that wants trailing space, sets a blank line after the item.
    fn list_into(
        &mut self,
        out: &mut String,
        list: &Block,
        width: usize,
        initial_column: usize,
        indent: usize,
    ) {
        let (attrs, items) = match list {
            Block::BulletList(items) => (None, items),
            Block::OrderedList(attrs, items) => (Some(attrs), items),
            _ => return,
        };
        let loose = !list_is_tight(items);
        let mut previous_spaced = None;
        for (index, item) in items.iter().enumerate() {
            if let Some(spaced) = previous_spaced {
                out.push_str(if spaced { "\n\n" } else { "\n" });
                pad(out, indent);
            }
            let initial = if index == 0 { initial_column } else { 0 };
            let item = if let Some(attrs) = attrs {
                let (head, rest) = ordered_marker(attrs, index, width, initial);
                let marker = Marker {
                    head: &head,
                    breakable: true,
                    rest: &rest,
                };
                self.list_item_into(out, item, width, &marker, initial, indent);
                Cow::Borrowed(item.as_slice())
            } else {
                let item = self.checkbox_item(item);
                let marker = Marker {
                    head: "-",
                    breakable: false,
                    rest: "  ",
                };
                self.list_item_into(out, &item, width, &marker, initial, indent);
                item
            };
            previous_spaced = Some(loose || ends_blank(&item));
        }
    }

    /// Replace a leading Org-ballot checkbox character in a task-list item with an Org checkbox
    /// marker, returning the item unchanged when task lists are off or the item does not open with a
    /// checkbox.
    fn checkbox_item<'a>(&self, item: &'a [Block]) -> Cow<'a, [Block]> {
        if !self.task_lists {
            return Cow::Borrowed(item);
        }
        let replacement = match item.first() {
            Some(Block::Plain(inlines) | Block::Para(inlines)) => match inlines.first() {
                Some(Inline::Str(text)) => match text.chars().next() {
                    Some('\u{2610}') => Some("[ ]"),
                    Some('\u{2612}') => Some("[X]"),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        };
        let Some(marker) = replacement else {
            return Cow::Borrowed(item);
        };
        let mut blocks = item.to_vec();
        if let Some(Block::Plain(inlines) | Block::Para(inlines)) = blocks.first_mut()
            && let Some(Inline::Str(text)) = inlines.first_mut()
        {
            let rest: String = text.chars().skip(1).collect();
            *text = format!("{marker}{rest}").into();
        }
        Cow::Owned(blocks)
    }

    /// Append a list item of `width` columns under its marker, which starts `initial_column` columns
    /// into its line, with the item's other lines `indent` columns in. Running text that opens the
    /// item continues the marker line; any other opening block, or an empty paragraph, starts below
    /// the marker.
    fn list_item_into(
        &mut self,
        out: &mut String,
        item: &[Block],
        width: usize,
        marker: &Marker,
        initial_column: usize,
        indent: usize,
    ) {
        let field = marker.rest.len();
        let content_width = width.saturating_sub(field);
        let inner = indent + field;
        let column = match marker.head.rsplit_once('\n') {
            Some((_, last)) => display_width(last),
            None => initial_column + display_width(marker.head),
        };
        let spaced = !marker.breakable || column < width;
        let empty_para = matches!(item.first(), Some(Block::Para(inlines)) if inlines.is_empty());
        let leaf_first =
            matches!(item.first(), Some(Block::Plain(_) | Block::Para(_))) && !empty_para;
        push_indented(out, marker.head, indent, false);
        let head_end = out.len();
        if spaced {
            out.push(' ');
        }
        // An ordered marker drops its space when running text opens the item but shows nothing.
        let bare =
            if marker.breakable && matches!(item.first(), Some(Block::Plain(_) | Block::Para(_))) {
                head_end
            } else {
                out.len()
            };
        if leaf_first && spaced {
            let start = out.len();
            let initial = (column + 1).saturating_sub(field);
            self.blocks_into(out, item, content_width, true, initial, inner);
            self.chomp(out, start, item);
            if out.len() == start {
                out.truncate(bare);
            }
            return;
        }
        let breaks = match item.first() {
            Some(block) if !leaf_first && (empty_para || leading_blank(block)) => "\n\n",
            _ => "\n",
        };
        out.push_str(breaks);
        pad(out, inner);
        let start = out.len();
        self.blocks_into(out, item, content_width, false, 0, inner);
        self.chomp(out, start, item);
        if out.len() == start {
            out.truncate(bare);
        }
    }

    fn definition_list(
        &mut self,
        items: &[(Vec<Inline>, Vec<Vec<Block>>)],
        width: usize,
    ) -> String {
        let mut units = Vec::new();
        for (term, definitions) in items {
            let loose = !list_is_tight(definitions);
            units.push((self.definition_item(term, definitions, width), loose));
        }
        join_items(units)
    }

    fn definition_item(
        &mut self,
        term: &[Inline],
        definitions: &[Vec<Block>],
        width: usize,
    ) -> String {
        let body_width = width.saturating_sub(2);
        let mut term = term.to_vec();
        // The term and its `::` share one line, so a preserved soft break would split them.
        join_soft_breaks(&mut term);
        let blocks: Vec<Block> = definitions.iter().flatten().cloned().collect();
        let fuses = match blocks.first() {
            Some(Block::Para(inlines)) => !inlines.is_empty(),
            Some(Block::Plain(inlines)) => self.extent(inlines) != Extent::Empty,
            _ => false,
        };
        let mut lead = self.term_run(&term);
        if fuses {
            // The separator's spaces never break; edge spaces of term and definition stay.
            lead.push(Piece::text(" :: "));
            self.lead = Some(lead);
            let body = self.blocks(&blocks, body_width, true, 0);
            return indent_block(&body, "- ", "  ");
        }
        lead.push(Piece::text(" ::"));
        self.lead = Some(lead);
        let lead = self.leaf(&[], body_width, true, 0);
        let first = blocks.iter().find(|block| !self.is_empty_leaf(block));
        let opens_empty =
            matches!(blocks.first(), Some(Block::Para(inlines)) if inlines.is_empty());
        let shared = !opens_empty && first.is_none_or(shares_term_line);
        let column = if shared {
            lead.rsplit('\n').next().map_or(0, display_width) + 1
        } else {
            0
        };
        let body = self.blocks(&blocks, body_width, false, column);
        let text = if shared || body.is_empty() {
            format!("{lead} {body}")
        } else if opens_empty || first.is_some_and(leading_blank) {
            format!("{lead} \n\n{body}")
        } else {
            format!("{lead}\n{body}")
        };
        indent_block(&text, "- ", "  ")
    }

    /// Render a table as Org table lines followed by its caption keyword. A table with no lines to
    /// show, for want of columns or rows, renders its caption's blocks as running content instead,
    /// since Org drops a caption keyword that labels no table.
    fn table(&mut self, table: &Table, width: usize) -> String {
        let table = &*normalized_table(table);
        let columns = table.col_specs.len();
        let mut rows = Vec::new();
        let mut head_count = 0;
        if columns > 0 {
            for (row, header) in simple_table_rows(table) {
                rows.push(row);
                head_count += usize::from(header);
            }
        }
        if rows.is_empty() {
            return self.blocks(&table.caption.long, width, false, 0);
        }
        let caption = self.caption_line(&table.caption);
        // The layout pass measured a nested table's rows; only its caption has spaces to count.
        if self.sizing.is_some() {
            return caption.map_or_else(String::new, |caption| format!("#+caption: {caption}"));
        }

        let grid = self.lay_grid(&rows, columns);
        let widths = column_widths(&grid, columns);

        let mut lines: Vec<String> = Vec::new();
        for (index, row) in grid.iter().enumerate() {
            let height = row
                .iter()
                .filter_map(|slot| slot.as_ref().map(|cell| cell.lines.len()))
                .max()
                .unwrap_or(1)
                .max(1);
            for line in 0..height {
                let fields: Vec<String> = row
                    .iter()
                    .map(|slot| {
                        slot.as_ref()
                            .and_then(|cell| cell.lines.get(line))
                            .map_or_else(String::new, String::clone)
                    })
                    .collect();
                lines.push(render_row(&fields, &widths));
            }
            if head_count > 0 && index + 1 == head_count {
                lines.push(render_rule(&widths));
            }
        }

        let table_text = lines.join("\n");
        match caption {
            Some(caption) => format!("{table_text}\n#+caption: {caption}"),
            None => table_text,
        }
    }

    /// Place each row's cells into a fixed-width grid, honoring row and column spans: a spanning cell's
    /// content sits in its top-left slot and the slots it covers below and to the right are left empty.
    /// Each occupied slot holds the cell's content as already-rendered lines.
    fn lay_grid(&mut self, rows: &[&Row], columns: usize) -> CellGrid {
        let mut grid: CellGrid = (0..rows.len())
            .map(|_| (0..columns).map(|_| None).collect())
            .collect();
        let mut occupied = vec![vec![false; columns]; rows.len()];

        for (index, row) in rows.iter().enumerate() {
            let mut column = 0usize;
            for cell in &row.cells {
                while column < columns
                    && matches!(
                        occupied.get(index).and_then(|line| line.get(column)),
                        Some(true)
                    )
                {
                    column += 1;
                }
                if column >= columns {
                    break;
                }
                // Clamp spans to real slots to avoid iterating over absent cells.
                let row_span = usize::try_from(cell.row_span.max(1))
                    .unwrap_or(1)
                    .min(rows.len() - index);
                let col_span = usize::try_from(cell.col_span.max(1))
                    .unwrap_or(1)
                    .min(columns - column);
                let rendered = self.render_cell(cell);
                if let Some(slot) = grid.get_mut(index).and_then(|line| line.get_mut(column)) {
                    *slot = Some(rendered);
                }
                for down in 0..row_span {
                    for across in 0..col_span {
                        if let Some(flag) = occupied
                            .get_mut(index + down)
                            .and_then(|line| line.get_mut(column + across))
                        {
                            *flag = true;
                        }
                    }
                }
                column += col_span;
            }
        }
        grid
    }

    /// Render a cell's blocks to lines. Cells are never reflowed, so a paragraph stays on one line and
    /// a nested list or several blocks expand the cell across several table lines. The sizing width
    /// counts every space of the content, also those the layout collapses or drops, except where a
    /// list item, quote, or special block ends. A cell that shows nothing but holds a block other
    /// than a plain or raw block renders as one space that its column does not reserve.
    fn render_cell(&mut self, cell: &Cell) -> RenderedCell {
        let outer_notes = self.cell_notes.replace(Vec::new());
        let text = self.blocks(&cell.content, CELL_WIDTH, false, 0);
        let markers = std::mem::replace(&mut self.cell_notes, outer_notes).unwrap_or_default();
        let outer_sizing = self.sizing.replace(markers.into_iter());
        let spaced = self.blocks(&cell.content, CELL_WIDTH, false, 0);
        self.sizing = outer_sizing;
        let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
        let widest = lines
            .iter()
            .map(|line| per_character_width(line))
            .max()
            .unwrap_or(0);
        let sizing_width = spaced
            .split('\n')
            .map(per_character_width)
            .fold(widest, usize::max);
        // A block that closes with a blank line leaves a space even when it shows nothing.
        if widest == 0
            && cell
                .content
                .iter()
                .any(|block| !matches!(block, Block::Plain(_) | Block::RawBlock(..)))
        {
            lines = vec![" ".to_owned()];
        }
        RenderedCell {
            lines,
            sizing_width,
        }
    }

    fn figure(&mut self, attr: &Attr, caption: &Caption, blocks: &[Block], width: usize) -> String {
        let (body, apart) = self.fenced_body(blocks, width);
        let caption = self.caption_line(caption);
        let mut lines = Vec::new();
        if let Some(caption) = caption {
            lines.push(format!("#+caption: {caption}"));
        }
        if !attr.id.is_empty() {
            lines.push(format!("<<{}>>", attr.id));
        }
        if lines.is_empty() {
            return body;
        }
        if !body.is_empty() {
            lines.push(set_off(apart, body));
        }
        lines.join("\n")
    }

    /// The caption's text, unwrapped, or `None` when it has no inlines. Its spaces lay out as in
    /// running text that continues a line: a run of them is one space, and none opens or closes a
    /// line, except that one may open the caption.
    fn caption_line(&mut self, caption: &Caption) -> Option<String> {
        let inlines = crate::common::caption_inlines(&caption.long);
        if inlines.is_empty() {
            return None;
        }
        let run = self.run(&inlines);
        if self.sizing.is_some() {
            return Some(spaced_lines(&run.pieces, WrapMode::None));
        }
        let flags = run.guard_flags();
        let text = fill_hang(&run.pieces, usize::MAX, WrapMode::None);
        Some(settle_guards(text, &flags, false))
    }

    /// Drop what closes a container's content `blocks`, laid out after `start` in `text`: in a
    /// sizing pass every trailing space and line break, which claim no column, and otherwise the
    /// space after the marker of an empty ordered item that ends the content.
    fn chomp(&self, text: &mut String, start: usize, blocks: &[Block]) {
        if self.sizing.is_some() {
            text.truncate(text.trim_end_matches([' ', '\n']).len().max(start));
        } else if text.len() > start && text.ends_with(' ') && ends_in_empty_ordered_item(blocks) {
            text.pop();
        }
    }

    fn div(&mut self, attr: &Attr, blocks: &[Block], width: usize) -> String {
        if let Some(result) = cell_result(attr, blocks) {
            let mut lines = vec!["#+RESULTS:".to_owned()];
            lines.extend(
                result
                    .lines()
                    .filter(|line| !line.is_empty())
                    .map(|line| format!(": {line}")),
            );
            return lines.join("\n");
        }
        let (body, apart) = self.fenced_body(blocks, width);
        if let Some(name) = drawer_name(&attr.classes) {
            let mut lines = vec![format!(":{name}:"), String::new()];
            if !body.is_empty() {
                lines.push(body);
                lines.push(String::new());
            }
            lines.push(":END:".to_owned());
            return lines.join("\n");
        }
        match special_div(&attr.classes) {
            Some(index) => {
                let name = attr.classes.get(index).map_or("", |class| class.as_str());
                let extra: Vec<&str> = attr
                    .classes
                    .iter()
                    .enumerate()
                    .filter(|(position, _)| *position != index)
                    .map(|(_, class)| class.as_str())
                    .collect();
                let mut lines: Vec<String> = Vec::new();
                if !attr.id.is_empty() {
                    lines.push(format!("#+name: {}", attr.id));
                }
                if let Some(line) = attr_html_line(&extra, &attr.attributes) {
                    lines.push(line);
                }
                lines.push(format!("#+begin_{name}"));
                let mut body = body;
                self.chomp(&mut body, 0, blocks);
                if !body.is_empty() {
                    lines.push(set_off(apart, body));
                }
                lines.push(format!("#+end_{name}"));
                lines.join("\n")
            }
            None => {
                if attr.id.is_empty() {
                    body
                } else if body.is_empty() {
                    format!("<<{}>>", attr.id)
                } else {
                    format!("<<{}>>\n{}", attr.id, set_off(apart, body))
                }
            }
        }
    }

    /// Reserve a footnote slot, render the body offset under the `[fn:N]` marker, and return the
    /// inline marker.
    fn record_note(&mut self, blocks: &[Block]) -> String {
        let index = self.notes.len();
        self.notes.push(String::new());
        let marker = format!("[fn:{}]", self.note_order.reserve(index));
        let field = marker.chars().count() + 1;
        let outer_notes = self.cell_notes.take();
        let outer = self.note_order.enter(index);
        let body = self.blocks(blocks, self.width.saturating_sub(field), true, 0);
        self.note_order.leave(outer);
        self.cell_notes = outer_notes;
        if let Some(markers) = &mut self.cell_notes {
            markers.push(marker.clone());
        }
        let definition = if body.is_empty() {
            format!("{marker} ")
        } else {
            indent_block(&body, &format!("{marker} "), &" ".repeat(field))
        };
        if let Some(slot) = self.notes.get_mut(index) {
            *slot = definition;
        }
        marker
    }

    /// The pieces of a definition-list term, which holds one line: each run of spaces between its
    /// words becomes one space that never breaks, and only the spaces at its edges stay breakable.
    fn term_run(&mut self, term: &[Inline]) -> Run {
        let rendered = self.run(term);
        if self.sizing.is_some() {
            return rendered;
        }
        let is_space = |piece: &Piece| matches!(piece, Piece::Space | Piece::Soft);
        let first = rendered.pieces.iter().position(|piece| !is_space(piece));
        let last = rendered.pieces.iter().rposition(|piece| !is_space(piece));
        let mut run = Run::default();
        let mut bound = false;
        // Spaces that open a line after a hard break still vanish there.
        let mut line_start = false;
        for (index, piece) in rendered.pieces.into_iter().enumerate() {
            // The term never opens a line, so it needs no guards.
            if rendered.guards.binary_search(&index).is_ok() {
                continue;
            }
            let interior =
                first.is_some_and(|first| index > first) && last.is_some_and(|last| index < last);
            if interior && !line_start && is_space(&piece) {
                if !bound {
                    run.push(Piece::text(" "));
                }
                bound = true;
            } else {
                line_start = match piece {
                    Piece::Hard => true,
                    Piece::Text(_) => false,
                    Piece::Space | Piece::Soft => line_start,
                };
                run.push(piece);
                bound = false;
            }
        }
        run
    }

    /// Whether a block is a paragraph without content or a plain block that lays out to nothing.
    fn is_empty_leaf(&self, block: &Block) -> bool {
        match block {
            Block::Para(inlines) => inlines.is_empty(),
            Block::Plain(inlines) => self.extent(inlines) == Extent::Empty,
            _ => false,
        }
    }

    /// What `inlines` lay out to: nothing, spaces alone, or visible text.
    fn extent(&self, inlines: &[Inline]) -> Extent {
        let mut extent = Extent::Empty;
        for inline in inlines {
            let inner = match inline {
                Inline::Str(text) if text.is_empty() => Extent::Empty,
                Inline::Space | Inline::SoftBreak => Extent::Spaces,
                Inline::RawInline(format, text) if !is_raw_org(format) || text.is_empty() => {
                    Extent::Empty
                }
                Inline::Span(attr, content)
                    if !content.is_empty()
                        || !attr.classes.is_empty()
                        || !attr.attributes.is_empty() =>
                {
                    self.extent(content)
                }
                Inline::SmallCaps(content) => self.extent(content),
                Inline::Cite(_, fallback) if !self.citations => self.extent(fallback),
                _ => Extent::Text,
            };
            extent = extent.max(inner);
            if extent == Extent::Text {
                break;
            }
        }
        extent
    }

    fn citation(&mut self, citations: &[Citation]) -> String {
        let variant = match citations {
            [first, ..] if matches!(first.mode, CitationMode::AuthorInText) => "/t",
            [only] if matches!(only.mode, CitationMode::SuppressAuthor) => "/na",
            _ => "",
        };
        let items: Vec<String> = citations
            .iter()
            .map(|citation| self.citation_item(citation))
            .collect();
        format!("[cite{variant}:{}]", items.join("; "))
    }

    fn citation_item(&mut self, citation: &Citation) -> String {
        let prefix = self.flat(&citation.prefix);
        let prefix = prefix.trim_end();
        let mut item = String::new();
        if !prefix.is_empty() {
            item.push_str(prefix);
            item.push(' ');
        }
        item.push('@');
        item.push_str(&citation.id);
        item.push_str(&self.citation_suffix(&citation.suffix));
        item
    }

    /// Render a citation's suffix after its key. A suffix that opens with a locator follows the key
    /// as plain text; any other suffix is set off by a comma unless it brings its own punctuation.
    fn citation_suffix(&mut self, suffix: &[Inline]) -> String {
        if let Some(locator) = split_locator(suffix) {
            let rest = self.flat(locator.rest);
            let gap = if locator.trailing.is_empty() { "" } else { " " };
            return format!(" {}{gap}{}{rest}", locator.text, locator.trailing);
        }
        let text = self.flat(suffix);
        match suffix.first() {
            None => String::new(),
            Some(Inline::Space) => format!(" {}", text.trim_start()),
            Some(Inline::Str(word)) if word.starts_with(|ch: char| ch.is_ascii_punctuation()) => {
                format!(" {text}")
            }
            Some(_) => format!(" , {}", text.trim_start()),
        }
    }

    /// Keep span and quote delimiters with their outer words while the interior wraps.
    fn run(&mut self, inlines: &[Inline]) -> Run {
        let mut out = Run::default();
        self.pieces(inlines, &mut out);
        out
    }

    /// Append the pieces of `inlines`. A space before a word Org reads as a list marker, or before
    /// a footnote reference, stays literal, so a wrapped line never opens with either.
    fn pieces(&mut self, inlines: &[Inline], out: &mut Run) {
        for (index, inline) in inlines.iter().enumerate() {
            if matches!(inline, Inline::Space | Inline::SoftBreak)
                && match inlines.get(index + 1) {
                    Some(Inline::Str(word)) => is_list_marker(word),
                    Some(Inline::Note(_)) => true,
                    _ => false,
                }
            {
                out.push(Piece::text(" "));
            } else {
                self.piece(inline, out);
            }
        }
    }

    fn piece(&mut self, inline: &Inline, out: &mut Run) {
        match inline {
            Inline::Str(text) => out.push_literal(special_strings(text)),
            Inline::Space => out.push(Piece::Space),
            Inline::SoftBreak => out.push(Piece::Soft),
            Inline::LineBreak => {
                out.push(Piece::text("\\\\"));
                out.push(Piece::Hard);
            }
            Inline::Emph(content) => self.wrap_inlines(content, "/", "/", out),
            Inline::Strong(content) => self.wrap_inlines(content, "*", "*", out),
            Inline::Underline(content) => self.wrap_inlines(content, "_", "_", out),
            Inline::Strikeout(content) => self.wrap_inlines(content, "+", "+", out),
            Inline::Superscript(content) => self.wrap_inlines(content, "^{", "}", out),
            Inline::Subscript(content) => self.wrap_inlines(content, "_{", "}", out),
            Inline::Span(attr, content)
                if content.is_empty() && attr.classes.is_empty() && attr.attributes.is_empty() =>
            {
                out.push(Piece::text(format!("<<{}>>", attr.id)));
            }
            Inline::SmallCaps(content) | Inline::Span(_, content) => self.pieces(content, out),
            Inline::Quoted(kind, content) => {
                let (open, close) = self.quote_glyphs(kind);
                out.push(Piece::text(open.to_string()));
                self.pieces(content, out);
                out.push(Piece::text(close.to_string()));
            }
            Inline::Code(_, text) => out.push(Piece::text(format!("={text}="))),
            Inline::Math(MathType::InlineMath, text) => {
                out.push(Piece::text(format!("\\({text}\\)")));
            }
            Inline::Math(MathType::DisplayMath, text) => {
                out.push(Piece::text(format!("\\[{text}\\]")));
            }
            Inline::RawInline(format, text) => {
                if is_raw_org(format) {
                    out.push(Piece::text(text.to_string()));
                }
            }
            Inline::Link(_, label, target) => out.push(Piece::text(self.link(label, target))),
            Inline::Image(_, _, target) => out.push(Piece::text(image(target))),
            Inline::Cite(citations, fallback) => {
                if self.citations {
                    out.push(Piece::text(self.citation(citations)));
                } else {
                    self.pieces(fallback, out);
                }
            }
            Inline::Note(blocks) => {
                let marker = match &mut self.sizing {
                    Some(markers) => markers.next().unwrap_or_default(),
                    None => self.record_note(blocks),
                };
                out.push(Piece::text(marker));
            }
        }
    }

    fn wrap_inlines(&mut self, content: &[Inline], open: &str, close: &str, out: &mut Run) {
        out.push(Piece::text(open));
        self.pieces(content, out);
        out.push(Piece::text(close));
    }

    /// Render inlines to a flat, single-block string: the fill pieces joined with spaces for breaks.
    /// Used where inline content may not reflow: headings, list terms, captions, and table cells.
    fn flat(&mut self, inlines: &[Inline]) -> String {
        flatten_run(self.run(inlines), false)
    }

    fn link(&mut self, label: &[Inline], target: &Target) -> String {
        if let [Inline::Image(_, _, inner)] = label {
            return format!("[[{}][{}]]", org_path(&target.url), image(inner));
        }
        match label {
            [Inline::Str(text)] if label_escapes_to(text, &target.url) => {
                format!("[[{}]]", org_path(text))
            }
            _ => format!("[[{}][{}]]", org_path(&target.url), self.flat(label)),
        }
    }

    fn quote_glyphs(&self, kind: &QuoteType) -> (char, char) {
        if self.smart {
            match kind {
                QuoteType::SingleQuote => ('\'', '\''),
                QuoteType::DoubleQuote => ('"', '"'),
            }
        } else {
            quote_marks(kind)
        }
    }
}

/// Labels that open a citation locator, in lower case.
const LOCATOR_LABELS: [&str; 52] = [
    "bk.",
    "bks.",
    "book",
    "chap.",
    "chaps.",
    "chapter",
    "col.",
    "cols.",
    "column",
    "fig.",
    "figs.",
    "figure",
    "fol.",
    "fols.",
    "folio",
    "l.",
    "ll.",
    "line",
    "n.",
    "nn.",
    "no.",
    "nos.",
    "note",
    "number",
    "op.",
    "opp.",
    "opus",
    "p.",
    "pp.",
    "page",
    "para.",
    "paras.",
    "paragraph",
    "pt.",
    "pts.",
    "part",
    "s.v.",
    "s.vv.",
    "sec.",
    "secs.",
    "section",
    "sub verbo",
    "v.",
    "vv.",
    "verse",
    "vol.",
    "vols.",
    "volume",
    "\u{a7}",
    "\u{a7}\u{a7}",
    "\u{b6}",
    "\u{b6}\u{b6}",
];

/// A locator that opens a citation suffix.
struct Locator<'a> {
    /// The locator as plain text: its label, if any, and its value.
    text: String,
    /// Punctuation that closed the value and belongs to what follows.
    trailing: String,
    /// The suffix inlines after the locator.
    rest: &'a [Inline],
}

/// Split a locator off the front of a citation suffix, after an optional comma: a label and its
/// value, or a bare value that holds a digit, with any further values that hold a digit.
fn split_locator(suffix: &[Inline]) -> Option<Locator<'_>> {
    let has_digit = |word: &str| word.chars().any(|ch| ch.is_ascii_digit());
    let mut words: Vec<(usize, String)> = Vec::new();
    let mut open = false;
    for (index, inline) in suffix.iter().enumerate() {
        if matches!(inline, Inline::Space | Inline::SoftBreak) {
            open = false;
            continue;
        }
        let text = to_plain_text(std::slice::from_ref(inline)).replace('\u{a0}', " ");
        match words.last_mut() {
            Some((end, word)) if open => {
                word.push_str(&text);
                *end = index + 1;
            }
            _ => words.push((index + 1, text)),
        }
        open = true;
    }
    if let Some((_, first)) = words.first_mut()
        && let Some(stripped) = first.strip_prefix(',')
    {
        *first = stripped.to_owned();
        if first.is_empty() {
            words.remove(0);
        }
    }
    let lowered: Vec<String> = words
        .iter()
        .take(2)
        .map(|(_, word)| word.to_lowercase())
        .collect();
    let label_words = match lowered.as_slice() {
        [first, second] if LOCATOR_LABELS.contains(&format!("{first} {second}").as_str()) => 2,
        [first, ..] if LOCATOR_LABELS.contains(&first.as_str()) => 1,
        _ => 0,
    };
    let (_, value) = words.get(label_words)?;
    if label_words == 0 && !has_digit(value) {
        return None;
    }
    let mut count = label_words + 1;
    while words.get(count).is_some_and(|(_, word)| has_digit(word)) {
        count += 1;
    }
    let mut text = words
        .iter()
        .take(count)
        .map(|(_, word)| word.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let mut trailing = String::new();
    let core = value.trim_end_matches([',', ';', '.', '!', '?', ')']);
    if count == label_words + 1 && !core.is_empty() {
        trailing = text.split_off(text.len() - (value.len() - core.len()));
    }
    let end = words.get(count - 1).map_or(suffix.len(), |(end, _)| *end);
    Some(Locator {
        text,
        trailing,
        rest: suffix.get(end..).unwrap_or_default(),
    })
}

/// The separator between two consecutive blocks: a blank line or a single newline.
/// A blank line goes when the earlier block wants trailing space or the later block wants leading
/// space. A plain block, heading, or raw block Org keeps verbatim attaches tightly to what follows;
/// a block quote, div, verse, rule, or raw HTML block is set off from what precedes it. A drawer
/// opening a heading's section attaches to the headline like the section's other leading content.
fn block_separator(previous: &Block, next: &Block) -> &'static str {
    if matches!(previous, Block::Header(..)) && is_drawer(next) {
        return "\n";
    }
    if trailing_blank(previous) || leading_blank(next) {
        "\n\n"
    } else {
        "\n"
    }
}

/// Whether a block is a drawer: a div carrying the `drawer` marker class and a name.
fn is_drawer(block: &Block) -> bool {
    matches!(block, Block::Div(attr, _) if drawer_name(&attr.classes).is_some())
}

/// Whether a block is followed by a blank line: everything except a plain block, a heading, and a raw
/// block Org keeps verbatim, which attach to what follows.
fn trailing_blank(block: &Block) -> bool {
    !matches!(block, Block::Plain(_) | Block::Header(..))
        && !is_raw_org_block(block)
        && !is_cell_result(block)
}

/// Whether a block is preceded by a blank line: the block-level constructs that stand apart from what
/// comes before them.
fn leading_blank(block: &Block) -> bool {
    match block {
        Block::Div(..) => !is_cell_result(block) && cell_blocks(block).is_none(),
        Block::BlockQuote(_) | Block::LineBlock(_) | Block::HorizontalRule => true,
        Block::RawBlock(format, _) => format.0.eq_ignore_ascii_case("html"),
        _ => false,
    }
}

/// The blocks of a notebook code cell: a div classed `cell code` that opens with its source block.
fn cell_blocks(block: &Block) -> Option<(&Block, &[Block])> {
    match block {
        Block::Div(attr, blocks) if attr.classes.iter().map(Text::as_str).eq(["cell", "code"]) => {
            match blocks.split_first() {
                Some((source @ Block::CodeBlock(..), rest)) => Some((source, rest)),
                _ => None,
            }
        }
        _ => None,
    }
}

/// List `blocks` in layout order, each with whether it is the source block of a notebook code cell.
/// A code cell lays out as the blocks it holds, so it adds no spacing of its own.
fn push_sequence<'a>(blocks: &'a [Block], out: &mut Vec<(&'a Block, bool)>) {
    for block in blocks {
        match cell_blocks(block) {
            Some((source, rest)) => {
                out.push((source, true));
                push_sequence(rest, out);
            }
            None => out.push((block, false)),
        }
    }
}

/// The text of a notebook cell's result: a div classed `output execute_result` holding one code block.
fn cell_result<'a>(attr: &Attr, blocks: &'a [Block]) -> Option<&'a str> {
    match blocks {
        [Block::CodeBlock(_, text)]
            if attr
                .classes
                .iter()
                .map(Text::as_str)
                .eq(["output", "execute_result"]) =>
        {
            Some(text)
        }
        _ => None,
    }
}

fn is_cell_result(block: &Block) -> bool {
    matches!(block, Block::Div(attr, blocks) if cell_result(attr, blocks).is_some())
}

fn is_raw_org_block(block: &Block) -> bool {
    matches!(block, Block::RawBlock(format, _) if is_raw_org(format))
}

/// Whether a list is tight: every item is empty, opens with a plain block, or holds only a nested
/// tight list. A loose list sets a blank line after each item.
fn list_is_tight(items: &[Vec<Block>]) -> bool {
    items.iter().all(|item| match item.as_slice() {
        [] | [Block::Plain(_), ..] => true,
        [Block::BulletList(nested) | Block::OrderedList(_, nested)] => list_is_tight(nested),
        _ => false,
    })
}

/// Whether an item of a tight list is followed by a blank line: its last block wants trailing
/// space, where a nested list counts when it has no items or its own last item is empty or ends
/// that way.
fn ends_blank(mut item: &[Block]) -> bool {
    loop {
        match item.last() {
            None => return false,
            Some(Block::BulletList(nested) | Block::OrderedList(_, nested)) => {
                match nested.last().filter(|last| !last.is_empty()) {
                    Some(last) => item = last,
                    None => return true,
                }
            }
            Some(block) => return trailing_blank(block),
        }
    }
}

/// Whether the marker of an empty last ordered-list item closes the laid-out `blocks`.
/// A div that adds no lines of its own after its content passes the question on to its blocks.
fn ends_in_empty_ordered_item(mut blocks: &[Block]) -> bool {
    loop {
        match blocks.last() {
            Some(Block::OrderedList(_, items)) => return items.last().is_some_and(Vec::is_empty),
            Some(block @ Block::Div(attr, inner))
                if drawer_name(&attr.classes).is_none()
                    && special_div(&attr.classes).is_none()
                    && !is_cell_result(block) =>
            {
                blocks = inner;
            }
            _ => return false,
        }
    }
}

/// Turn every soft break of `inlines`, at any depth outside notes, into a space.
fn join_soft_breaks(inlines: &mut [Inline]) {
    for inline in inlines {
        match inline {
            Inline::SoftBreak => *inline = Inline::Space,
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
            | Inline::Span(_, children) => join_soft_breaks(children),
            _ => {}
        }
    }
}

/// Whether a definition's opening block continues the term line: running text does, while a block
/// that Org recognizes only at the start of a line, such as a nested list, opens its own line.
fn shares_term_line(block: &Block) -> bool {
    match block {
        Block::Plain(_) | Block::Para(_) => true,
        Block::Figure(attr, caption, blocks) => {
            attr.id.is_empty()
                && caption.long.is_empty()
                && blocks.first().is_none_or(shares_term_line)
        }
        _ => false,
    }
}

/// Whether a container's body opens apart from what precedes it: its first block stands apart.
fn opens_apart(blocks: &[Block]) -> bool {
    blocks.first().is_some_and(leading_blank)
}

/// Open a container's body with a blank line when it opens `apart`.
fn set_off(apart: bool, body: String) -> String {
    if apart && !body.is_empty() {
        format!("\n{body}")
    } else {
        body
    }
}

/// Wrap body content in an Org block, collapsing to adjacent delimiters when the body is empty.
fn fence(begin: &str, body: &str, end: &str) -> String {
    if body.is_empty() {
        format!("{begin}\n{end}")
    } else {
        format!("{begin}\n{body}\n{end}")
    }
}

/// An ordered list item's marker: its number and delimiter, preceded on the first item by the start
/// cookie after a space that breaks when the cookie would overflow; and its continuation indent.
fn ordered_marker(
    attrs: &ListAttributes,
    index: usize,
    width: usize,
    initial_column: usize,
) -> (String, String) {
    let delim = match attrs.delim {
        ListNumberDelim::OneParen | ListNumberDelim::TwoParens => ")",
        ListNumberDelim::Period | ListNumberDelim::DefaultDelim => ".",
    };
    let number = attrs.start.saturating_add(offset_as_i64(index));
    let mut head = format!("{number}{delim}");
    let rest = " ".repeat(head.len() + 1);
    if index == 0 && attrs.start != 1 {
        let cookie = format!("[@{}]", attrs.start);
        let overflows = initial_column + head.len() + 1 + cookie.len() > width;
        head.push(if overflows { '\n' } else { ' ' });
        head.push_str(&cookie);
    }
    (head, rest)
}

/// Append `count` spaces.
fn pad(out: &mut String, count: usize) {
    out.extend(std::iter::repeat_n(' ', count));
}

/// Append `text` with each non-empty line after the first `indent` columns in, and the first line
/// too when `pad_first` is set.
fn push_indented(out: &mut String, text: &str, indent: usize, pad_first: bool) {
    if indent == 0 {
        out.push_str(text);
        return;
    }
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        if !line.is_empty() && (index > 0 || pad_first) {
            pad(out, indent);
        }
        out.push_str(line);
    }
}

/// Join rendered list items, dropping any that produced no output. An item whose flag is set is
/// followed by a blank line.
fn join_items(units: Vec<(String, bool)>) -> String {
    let mut out = String::new();
    let mut blank = false;
    for (unit, spaced) in units {
        if unit.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank { "\n\n" } else { "\n" });
        }
        out.push_str(&unit);
        blank = spaced;
    }
    out
}

/// Split every text run that reaches beyond ASCII into one piece per character. Org sets a line one
/// character at a time, so each character claims its columns alone: a cluster spread over several
/// characters is not drawn as one glyph, and a combining mark keeps a column of its own.
fn separate_characters(pieces: Vec<Piece>) -> Vec<Piece> {
    if pieces.iter().all(|piece| match piece {
        Piece::Text(text) => text.is_ascii(),
        _ => true,
    }) {
        return pieces;
    }
    let mut out = Vec::with_capacity(pieces.len());
    for piece in pieces {
        match piece {
            Piece::Text(text) if !text.is_ascii() => {
                let mut buffer = [0u8; 4];
                out.extend(
                    text.chars()
                        .map(|ch| Piece::text(&*ch.encode_utf8(&mut buffer))),
                );
            }
            other => out.push(other),
        }
    }
    out
}

/// Inline content as fill pieces. A literal word that opens with `*`, `#`, or `|` would read as a
/// heading, keyword, or table row at the start of a line, so a zero-width-space guard piece precedes
/// it; layout keeps the guard only where the word does open a line (see [`settle_guards`]). Markup
/// delimiters such as the `*` of a bold span are unambiguous and stay unguarded.
#[derive(Default)]
struct Run {
    pieces: Vec<Piece>,
    /// Indices of the guard pieces, ascending.
    guards: Vec<usize>,
    /// Whether text has been pushed since the last space or break.
    in_word: bool,
}

impl Run {
    fn push(&mut self, piece: Piece) {
        match &piece {
            Piece::Text(text) => self.in_word |= !text.is_empty(),
            Piece::Space | Piece::Soft | Piece::Hard => self.in_word = false,
        }
        self.pieces.push(piece);
    }

    /// Push literal text, guarding it when it opens a word with a character Org reads as syntax.
    fn push_literal(&mut self, text: String) {
        if !self.in_word && text.starts_with(['*', '#', '|']) {
            self.guards.push(self.pieces.len());
            let mut buffer = [0u8; 4];
            self.push(Piece::text(&*ZERO_WIDTH_SPACE.encode_utf8(&mut buffer)));
        }
        self.push(Piece::text(text));
    }

    /// For each zero-width space in the pieces, in order, whether it is a guard rather than text.
    fn guard_flags(&self) -> Vec<bool> {
        let mut flags = Vec::new();
        if self.guards.is_empty() {
            return flags;
        }
        let mut guards = self.guards.iter().peekable();
        for (index, piece) in self.pieces.iter().enumerate() {
            if let Piece::Text(text) = piece {
                let guard = guards.next_if_eq(&&index).is_some();
                let count = text.matches(ZERO_WIDTH_SPACE).count();
                flags.extend(std::iter::repeat_n(guard, count));
            }
        }
        flags
    }
}

/// Keep each guard that opens a line of laid-out `text` and drop the others. `flags` marks, for each
/// zero-width space of `text` in order, whether it is a guard; `opens_line` says whether `text`
/// itself begins a line rather than continuing one.
fn settle_guards(text: String, flags: &[bool], opens_line: bool) -> String {
    if !flags.contains(&true) {
        return text;
    }
    let mut out = String::with_capacity(text.len());
    let mut flags = flags.iter();
    let mut line_start = opens_line;
    for ch in text.chars() {
        if ch == ZERO_WIDTH_SPACE && flags.next() == Some(&true) && !line_start {
            continue;
        }
        out.push(ch);
        line_start = ch == '\n';
    }
    out
}

/// Join a run's pieces on one line per hard break, each space printing as one space, and settle its
/// guards.
fn flatten_run(run: Run, opens_line: bool) -> String {
    let flags = run.guard_flags();
    let mut out = String::new();
    for piece in run.pieces {
        match piece {
            Piece::Text(text) => out.push_str(&text),
            Piece::Space | Piece::Soft => out.push(' '),
            Piece::Hard => out.push('\n'),
        }
    }
    settle_guards(out, &flags, opens_line)
}

/// Whether `word` reads as a list marker at the start of an Org line: `-`, or any run of digits,
/// even none, closed by `.` or `)`.
fn is_list_marker(word: &str) -> bool {
    word == "-"
        || word
            .strip_suffix(['.', ')'])
            .is_some_and(|digits| digits.bytes().all(|byte| byte.is_ascii_digit()))
}

/// Split a heading at its first tag span: the title before it, and the name of every tag from there
/// on. Tags close a headline, so the title ends where they begin.
fn heading_tags(inlines: &[Inline]) -> (&[Inline], Vec<&str>) {
    fn tag_name(inline: &Inline) -> Option<&str> {
        match inline {
            Inline::Span(attr, _) => attribute_value(attr, "tag-name"),
            _ => None,
        }
    }
    let start = inlines
        .iter()
        .position(|inline| tag_name(inline).is_some())
        .unwrap_or(inlines.len());
    let (title, rest) = inlines.split_at(start);
    (title, rest.iter().filter_map(tag_name).collect())
}

/// The property drawer for a heading's attributes, or an empty string when it carries none.
fn properties(attr: &Attr) -> String {
    if attr.id.is_empty() && attr.classes.is_empty() && attr.attributes.is_empty() {
        return String::new();
    }
    let mut lines = vec![":PROPERTIES:".to_string()];
    if !attr.id.is_empty() {
        lines.push(format!(":CUSTOM_ID: {}", attr.id));
    }
    if !attr.classes.is_empty() {
        lines.push(format!(":CLASS: {}", attr.classes.join(" ")));
    }
    for (key, value) in &attr.attributes {
        lines.push(format!(":{key}: {value}"));
    }
    lines.push(":END:".to_string());
    lines.join("\n")
}

/// Render an Org code block: a plain `example` block when it carries no class, otherwise a `src` block
/// tagged with its language (after `language_prefix`), its line-numbering switch, and its key/value
/// attributes as header arguments. A leading identifier becomes a `#+name:` line.
fn code_block(attr: &Attr, text: &str, language_prefix: &str) -> String {
    let content = escape_code(text);
    let block = if let Some(class) = attr.classes.first() {
        let language = translate_language(class);
        let numbered = attr.classes.iter().any(|class| {
            matches!(
                class.as_str(),
                "numberLines" | "number-lines" | "numberlines"
            )
        });
        let mut begin = format!("#+begin_src {language_prefix}{language}");
        if numbered {
            match attribute_value(attr, "startFrom") {
                Some(start) => {
                    begin.push_str(" -n ");
                    begin.push_str(start);
                }
                None => begin.push_str(" -n"),
            }
        }
        for (key, value) in &attr.attributes {
            if key != "startFrom" {
                begin.push_str(" :");
                begin.push_str(key);
                begin.push(' ');
                begin.push_str(value);
            }
        }
        code_fence(&begin, text, &content, "#+end_src")
    } else {
        code_fence("#+begin_example", text, &content, "#+end_example")
    };
    if attr.id.is_empty() {
        block
    } else {
        format!("#+name: {}\n{block}", attr.id)
    }
}

/// Wrap code lines in a block. Only empty code text leaves the block without lines: a lone newline
/// is one empty line.
fn code_fence(begin: &str, text: &str, content: &str, end: &str) -> String {
    if text.is_empty() {
        format!("{begin}\n{end}")
    } else {
        format!("{begin}\n{content}\n{end}")
    }
}

/// Guard each code line that would open Org syntax: after any leading whitespace, a `*` or `#+` is
/// prefixed with a comma so Org treats it as literal content rather than markup.
fn escape_code(text: &str) -> String {
    let mut lines = Vec::new();
    for line in text.strip_suffix('\n').unwrap_or(text).split('\n') {
        let indent: String = line
            .chars()
            .take_while(|ch| matches!(ch, ' ' | '\t'))
            .collect();
        let rest = line.strip_prefix(indent.as_str()).unwrap_or(line);
        if rest.starts_with('*') || rest.starts_with("#+") {
            lines.push(format!("{indent},{rest}"));
        } else {
            lines.push(line.to_string());
        }
    }
    lines.join("\n")
}

/// Map a language class to the name Org's source blocks use for it, passing others through.
fn translate_language(language: &str) -> &str {
    match language {
        "c" => "C",
        "bash" => "sh",
        "r" => "R",
        "commonlisp" => "lisp",
        other => other,
    }
}

/// Render a raw block: Org, LaTeX, and TeX pass through verbatim; HTML is wrapped in an export block;
/// other formats are dropped.
fn raw_block(format: &Format, text: &str) -> String {
    let name = format.0.to_ascii_lowercase();
    match name.as_str() {
        "org" | "latex" | "tex" => text.trim_end_matches('\n').to_string(),
        "html" => {
            // At most two closing newlines go; any more stay as blank lines inside the block.
            let text = text.strip_suffix('\n').unwrap_or(text);
            let text = text.strip_suffix('\n').unwrap_or(text);
            let body: Vec<String> = text
                .split('\n')
                .map(|line| {
                    if line.is_empty() {
                        String::new()
                    } else {
                        format!("  {line}")
                    }
                })
                .collect();
            fence("#+begin_html", &body.join("\n"), "#+end_html")
        }
        _ => String::new(),
    }
}

/// Whether a raw-passthrough format is one Org emits verbatim inline.
fn is_raw_org(format: &Format) -> bool {
    matches!(
        format.0.to_ascii_lowercase().as_str(),
        "org" | "latex" | "tex"
    )
}

/// The drawer name of a `Div` marked as a drawer: the first class other than the `drawer` marker,
/// or `None` when the div is not a drawer or carries no name.
fn drawer_name(classes: &[Text]) -> Option<&str> {
    if !classes.iter().any(|class| class == "drawer") {
        return None;
    }
    classes
        .iter()
        .map(Text::as_str)
        .find(|&class| class != "drawer")
}

fn special_div(classes: &[Text]) -> Option<usize> {
    const SPECIAL: [&str; 7] = [
        "center",
        "quote",
        "note",
        "warning",
        "tip",
        "important",
        "caution",
    ];
    classes.iter().position(|class| {
        let lowered = class.to_ascii_lowercase();
        SPECIAL.contains(&lowered.as_str())
    })
}

/// The `#+attr_html:` line for a special block's remaining classes and key/value attributes, or
/// `None` when it carries neither.
fn attr_html_line(extra: &[&str], attributes: &[(Text, Text)]) -> Option<String> {
    if extra.is_empty() && attributes.is_empty() {
        return None;
    }
    let mut line = String::from("#+attr_html:");
    if !extra.is_empty() {
        line.push_str(" :class ");
        line.push_str(&extra.join(" "));
    }
    for (key, value) in attributes {
        line.push_str(" :");
        line.push_str(key);
        line.push(' ');
        line.push_str(value);
    }
    Some(line)
}

/// The `[[…]]` body for an image: its destination as an Org path. Alt text and title are dropped.
fn image(target: &Target) -> String {
    format!("[[{}]]", org_path(&target.url))
}

/// Map a link or image destination to an Org path: fragments and absolute or relative filesystem
/// paths and full URLs pass through; a bare filename is prefixed with `file:`.
fn org_path(url: &str) -> String {
    if url.is_empty() {
        return String::new();
    }
    if url.starts_with('#')
        || url.starts_with('/')
        || url.starts_with("./")
        || url.starts_with("../")
        || has_scheme(url)
    {
        return url.to_string();
    }
    format!("file:{url}")
}

/// Whether a URL opens with a `scheme:` prefix: a non-empty run of scheme characters before a colon.
fn has_scheme(url: &str) -> bool {
    match url.split_once(':') {
        Some((scheme, _)) => {
            !scheme.is_empty()
                && scheme
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '+'))
        }
        None => false,
    }
}

/// Collapse Unicode dashes, the ellipsis, and the typographic apostrophe to their ASCII forms so
/// the text reads plainly in Org.
fn special_strings(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\u{2014}' => out.push_str("---"),
            '\u{2013}' => out.push_str("--"),
            '\u{2026}' => out.push_str("..."),
            '\u{2019}' => out.push('\''),
            _ => out.push(ch),
        }
    }
    out
}

/// A rendered table cell: its lines, and the width its column must reserve (at least the widest
/// line, more where the layout collapses or drops spaces).
struct RenderedCell {
    lines: Vec<String>,
    sizing_width: usize,
}

/// A table laid out as rows of column slots. An occupied slot holds a rendered cell; a slot left
/// empty by a span or a short row is `None`.
type CellGrid = Vec<Vec<Option<RenderedCell>>>;

/// The display width of each column: the widest sizing width among cells that begin in that column.
/// A cell that spans several columns contributes only to the leftmost.
fn column_widths(grid: &CellGrid, columns: usize) -> Vec<usize> {
    let mut widths = vec![0usize; columns];
    for row in grid {
        for (column, slot) in row.iter().enumerate() {
            if let Some(cell) = slot
                && let Some(current) = widths.get_mut(column)
            {
                *current = (*current).max(cell.sizing_width);
            }
        }
    }
    widths
}

fn render_row(cells: &[String], widths: &[usize]) -> String {
    let mut fields = Vec::with_capacity(widths.len());
    for (column, width) in widths.iter().enumerate() {
        let text = cells.get(column).map_or("", String::as_str);
        let padding = width.saturating_sub(display_width(text));
        fields.push(format!(" {text}{} ", " ".repeat(padding)));
    }
    format!("|{}|", fields.join("|"))
}

/// Render the rule separating a table's header from its body.
fn render_rule(widths: &[usize]) -> String {
    let parts: Vec<String> = widths.iter().map(|width| "-".repeat(width + 2)).collect();
    format!("|{}|", parts.join("+"))
}

#[cfg(test)]
mod tests;
