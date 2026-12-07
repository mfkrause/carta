//! Render the document model as plain text.

use std::collections::BTreeMap;

use carta_ast::{
    Alignment, Attr, Block, ColWidth, Document, Format, Inline, ListAttributes, MathType,
    MetaValue, QuoteType, Row, Table, Text,
};
use carta_core::{
    Extension, Extensions, FLUSH_LINE, Result, WrapMode, Writer, WriterOptions, budget,
    meta_string_inlines,
};

use crate::common::{
    DEFAULT_TAB_STOP, FILL_COLUMN, MEASURE_WIDTH, NoteOrder, NotesHost, Piece, TableForm,
    append_notes_keeping_blanks, ascii_punctuation, body_rows, caption_inlines, cell_inlines,
    close_with_blank_lines, closing_newlines, dash_rule, extend_multiline_body, fill, fill_groups,
    fill_hang, fill_offset, fill_paragraph, filled_cells, head_rows, hold_block_markers,
    indent_block, indent_code, indent_lines, is_blank_lines, is_columnless_table, is_literate_code,
    is_loose, is_uri, item_separator, join_merging_blanks, label_matches_url, lay_row,
    literate_tracks, measure_pieces, offset_quoted_table, opens_with_text_lines, ordered_field,
    ordered_marker, pad_marker, push_caption_suffix, push_enclosed, push_merging_blanks,
    quote_block, quote_marks, simple_cell_lines, table_form,
};
use crate::grid;

/// Renders a document to plain text.
#[derive(Debug, Default, Clone, Copy)]
pub struct PlainWriter;

impl Writer for PlainWriter {
    fn render_document(&self, document: &Document, options: &WriterOptions) -> Result<String> {
        let width = options.columns.unwrap_or(FILL_COLUMN);
        let render = |note_order| {
            let mut state = State {
                wrap: options.wrap,
                width,
                tab_stop: options.tab_stop.unwrap_or(DEFAULT_TAB_STOP),
                extensions: options.extensions,
                note_order,
                ..State::default()
            };
            let joined = state.join_blocks(&document.blocks, width, false, 0);
            (state, joined)
        };
        let (mut state, mut joined) = render(NoteOrder::default());
        if let Some(plan) = state.note_order.plan(state.footnotes.len()) {
            (state, joined) = render(plan);
        }
        let mut body = joined.text;
        if matches!(joined.tail, Tail::Raw) || options.extensions.contains(Extension::Gutenberg) {
            body.truncate(body.trim_end_matches('\n').len());
        }
        let notes = state.note_order.arrange(state.footnotes);
        Ok(append_notes_keeping_blanks(body, &notes))
    }

    fn default_template(&self) -> Option<&'static str> {
        Some(include_str!("templates/default.plain"))
    }

    fn body_ends_with_newline(&self) -> bool {
        true
    }

    fn title_block(&self, document: &Document, options: &WriterOptions) -> Result<Option<String>> {
        let meta = &document.meta;
        if meta.is_empty() {
            return Ok(None);
        }
        let field = |key: &str| -> Result<String> {
            Ok(match meta.get(key) {
                Some(value) => self.title_text(value, options)?.unwrap_or_default(),
                None => String::new(),
            })
        };
        let authors = match meta.get("author") {
            Some(MetaValue::MetaList(items)) => items
                .iter()
                .map(|item| self.title_text(item, options))
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                // One author that is not text leaves the whole line empty.
                .collect::<Option<Vec<_>>>()
                .map(|names| names.join("; ")),
            Some(value) => self.title_text(value, options)?,
            None => None,
        };
        Ok(Some(title_lines(&[
            field("title")?,
            authors.unwrap_or_default(),
            field("date")?,
        ])))
    }
}

impl PlainWriter {
    /// A metadata value as title block text, block content closed by a blank line; `None` for a
    /// value that is not text (a list, map, or flag).
    fn title_text(self, value: &MetaValue, options: &WriterOptions) -> Result<Option<String>> {
        Ok(match value {
            MetaValue::MetaString(text) => {
                Some(self.render_meta_inlines(&meta_string_inlines(text), options)?)
            }
            MetaValue::MetaInlines(inlines) => Some(self.render_meta_inlines(inlines, options)?),
            MetaValue::MetaBlocks(blocks) if blocks.is_empty() => Some(String::new()),
            MetaValue::MetaBlocks(blocks) => {
                Some(self.render_meta_blocks(blocks, options)? + "\n\n")
            }
            MetaValue::MetaBool(_) | MetaValue::MetaList(_) | MetaValue::MetaMap(_) => None,
        })
    }
}

/// The title, authors, and date fields one per line, each field ending only a line that holds text.
/// A line end opening the block is marked so the template keeps it only after text on that line.
fn title_lines(fields: &[String; 3]) -> String {
    let mut block = String::new();
    for (index, field) in fields.iter().enumerate() {
        let holds_text = !block.is_empty() && !block.ends_with(FLUSH_LINE);
        if !field.is_empty() && field.trim_start_matches('\n').is_empty() {
            // Blocks that render nothing stand for one blank line, which shows only after text.
            if holds_text {
                close_with_blank_lines(&mut block, 2);
            } else {
                block.clone_from(field);
            }
            continue;
        }
        if index > 0 && !block.ends_with(['\n', FLUSH_LINE]) {
            block.push('\n');
            if !holds_text {
                block.push(FLUSH_LINE);
            }
        }
        block.push_str(field);
    }
    // A last line end of its own must not absorb the template's line ends after it.
    if block.ends_with('\n') && !block.ends_with("\n\n") {
        block.push(FLUSH_LINE);
    }
    block
}

/// Carries the footnote bodies accumulated while rendering, so notes can be collected inline and
/// emitted as a section at the end of the document, along with the configured fill width.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug)]
struct State {
    footnotes: Vec<String>,
    note_order: NoteOrder,
    wrap: WrapMode,
    width: usize,
    /// The spaces per tab stop that ordered-list fields, code, and note text are indented with.
    tab_stop: usize,
    extensions: Extensions,
    table_measurements: BTreeMap<(usize, usize), [Vec<usize>; 2]>,
    /// Whether a hard line break renders as a space: inside a heading, notes included.
    breaks_as_spaces: bool,
    /// Whether blocks are laid out inside a list item or definition, where text runs on.
    in_item: bool,
    /// Whether rendering is somewhere inside a list item or definition, table cells included,
    /// where a space before any ordered-list marker is held.
    in_list_content: bool,
    /// Whether the paragraph rendered last opens with the empty line left where its opening space
    /// broke.
    soft_opening: bool,
}

/// A rendered block sequence and how it meets the blocks around it.
#[derive(Debug, Default)]
struct Joined {
    text: String,
    /// Whether a blank line sets the sequence apart from what precedes it.
    apart: bool,
    /// How the sequence's last block runs on into the next one.
    tail: Tail,
    /// Whether the text opens with an empty line that any line above it absorbs (see
    /// [`fill_paragraph`]).
    soft_opening: bool,
}

/// How a rendered block runs on into the block after it.
#[derive(Debug, Default, Clone, Copy)]
enum Tail {
    /// A blank line follows.
    #[default]
    Blank,
    /// Paragraph text, which runs on inside a list item and into a raw block.
    Text,
    /// Raw output, which runs on into a paragraph or another raw block.
    Raw,
}

impl Default for State {
    fn default() -> Self {
        Self {
            footnotes: Vec::new(),
            note_order: NoteOrder::default(),
            wrap: WrapMode::default(),
            width: FILL_COLUMN,
            tab_stop: DEFAULT_TAB_STOP,
            extensions: Extensions::empty(),
            table_measurements: BTreeMap::new(),
            breaks_as_spaces: false,
            in_item: false,
            in_list_content: false,
            soft_opening: false,
        }
    }
}

impl State {
    /// Render a block sequence, dropping blocks that produce no output. See [`Self::join_blocks`]
    /// for the spacing. When `hang` is set the first non-empty block keeps a space that opens it, so
    /// content laid out under a list marker or block-quote indent keeps the gap the source put after
    /// that prefix.
    fn blocks_to_string(
        &mut self,
        blocks: &[Block],
        width: usize,
        hang: bool,
        initial: usize,
    ) -> String {
        self.join_blocks(blocks, width, hang, initial).text
    }

    /// Join rendered blocks. Blocks stand apart by a blank line, except that a [`Block::Plain`]
    /// runs on into the next block inside a list item (and, anywhere, into a raw block or across a
    /// dropped one), and a raw block runs on into a following paragraph or raw block. A horizontal
    /// rule or definition list always keeps a blank line above it, as does a block after a dropped
    /// block that still claims its blank line (an empty paragraph, code block, or div).
    fn join_blocks(
        &mut self,
        blocks: &[Block],
        width: usize,
        hang: bool,
        initial: usize,
    ) -> Joined {
        let mut joined = Joined::default();
        let mut printed = false;
        let mut skipped_raw = false;
        let mut skipped_blank = false;
        for block in blocks {
            let part = if printed {
                self.render_part(block, width, false, 0)
            } else {
                self.render_part(block, width, hang, initial)
            };
            // An empty plain block opening an item leaves the marker on a line of its own.
            let holds_line =
                self.in_item && !printed && !skipped_blank && matches!(block, Block::Plain(_));
            if part.text.is_empty() && !holds_line {
                match block {
                    Block::RawBlock(format, _) if !is_plain_format(format) => skipped_raw = true,
                    Block::Plain(_) => skipped_blank |= !self.in_item,
                    Block::Figure(..) => {}
                    _ => skipped_blank = true,
                }
                continue;
            }
            if is_blank_lines(&part.text) {
                if printed {
                    close_with_blank_lines(&mut joined.text, part.text.len());
                }
                skipped_blank = true;
                continue;
            }
            let mut text = part.text;
            if printed {
                if self.extensions.contains(Extension::Gutenberg) {
                    trim_overlapping_blank_lines(&mut text, &joined.text);
                }
                let runs_on = !skipped_blank
                    && !part.apart
                    && match joined.tail {
                        Tail::Text => {
                            self.in_item || skipped_raw || matches!(block, Block::RawBlock(..))
                        }
                        Tail::Raw => matches!(block, Block::Plain(_) | Block::RawBlock(..)),
                        Tail::Blank => false,
                    };
                // Leading empty lines merge into a blank line above, except after raw output.
                if part.soft_opening {
                    text = text.strip_prefix('\n').unwrap_or(&text).to_owned();
                } else if !runs_on
                    && !matches!(joined.tail, Tail::Raw)
                    && opens_with_text_lines(block)
                {
                    text = text.trim_start_matches('\n').to_owned();
                }
                let separator = if runs_on { "\n" } else { "\n\n" };
                if self.extensions.contains(Extension::Gutenberg) {
                    joined.text.push_str(separator);
                } else {
                    push_merging_blanks(&mut joined.text, separator, "");
                }
            } else {
                joined.apart = skipped_blank || part.apart;
                joined.soft_opening = part.soft_opening && !skipped_blank;
                if skipped_blank {
                    // The blank line the skipped block claims absorbs the text's own leading breaks.
                    text = text.trim_start_matches('\n').to_owned();
                }
            }
            joined.text.push_str(&text);
            joined.tail = part.tail;
            printed = true;
            skipped_raw = false;
            skipped_blank = false;
        }
        joined
    }

    /// Render one block of a sequence, with how it meets its neighbors. A div or figure takes its
    /// spacing from its content, though a div always stands apart from what follows it.
    fn render_part(&mut self, block: &Block, width: usize, hang: bool, initial: usize) -> Joined {
        match block {
            Block::Div(_, children) => Joined {
                tail: Tail::Blank,
                ..self.join_blocks(children, width, hang, initial)
            },
            Block::Figure(attr, caption, children) => {
                match self.simple_figure(attr, &caption.long, children) {
                    Some(text) => Joined {
                        text,
                        ..Joined::default()
                    },
                    None => self.join_blocks(children, width, hang, initial),
                }
            }
            _ => {
                let text = if initial > 0 {
                    self.block_with_offset(block, width, hang, initial)
                } else {
                    self.block(block, width, hang)
                };
                let soft_opening = initial == 0
                    && matches!(block, Block::Plain(_) | Block::Para(_))
                    && std::mem::take(&mut self.soft_opening);
                let tail = match block {
                    Block::Plain(_) => Tail::Text,
                    Block::RawBlock(..) => Tail::Raw,
                    _ => Tail::Blank,
                };
                Joined {
                    text,
                    apart: opens_apart(std::slice::from_ref(block)),
                    tail,
                    soft_opening,
                }
            }
        }
    }

    /// Render blocks laid out under a prefix (a list marker or quote indent). Content that stands
    /// apart from what precedes it leaves the prefix alone on an otherwise empty first line.
    fn prefixed_blocks(
        &mut self,
        blocks: &[Block],
        width: usize,
        hang: bool,
        initial: usize,
    ) -> Joined {
        let mut joined = self.join_blocks(blocks, width, hang, initial);
        if joined.apart {
            joined.text.insert_str(0, "\n\n");
        }
        joined
    }

    /// Render a list item's or definition's blocks, which run on as [`Self::join_blocks`]
    /// describes, together with everything nested inside them.
    fn item_blocks(&mut self, blocks: &[Block], width: usize, initial: usize) -> Joined {
        let outer = std::mem::replace(&mut self.in_item, true);
        let outer_content = std::mem::replace(&mut self.in_list_content, true);
        let mut joined = self.prefixed_blocks(blocks, width, true, initial);
        self.in_item = outer;
        self.in_list_content = outer_content;
        joined.text = offset_quoted_table(opening_block(blocks), joined.text);
        joined
    }

    fn block(&mut self, block: &Block, width: usize, hang: bool) -> String {
        match block {
            Block::Plain(inlines) | Block::Para(inlines) => {
                let pieces = self.pieces(inlines);
                let (text, soft_opening) = fill_paragraph(&pieces, width, hang, self.wrap);
                self.soft_opening = soft_opening;
                text
            }
            Block::Header(level, _, inlines) => {
                let outer = std::mem::replace(&mut self.breaks_as_spaces, true);
                let mut pieces = self.pieces(inlines);
                self.breaks_as_spaces = outer;
                if self.extensions.contains(Extension::Gutenberg) {
                    match level {
                        1 => {
                            uppercase_pieces(&mut pieces, 0);
                            let margin = if hang { "\n\n\n\n" } else { "\n\n" };
                            return format!("{margin}{}\n", header_text(&pieces));
                        }
                        2 => {
                            let margin = if hang { "\n\n\n" } else { "\n" };
                            return format!("{margin}{}", header_text(&pieces));
                        }
                        _ => {}
                    }
                }
                header_text(&pieces)
            }
            Block::CodeBlock(attr, text)
                if self.extensions.contains(Extension::LiterateHaskell)
                    && is_literate_code(attr) =>
            {
                literate_tracks(text)
            }
            Block::CodeBlock(_, text) => indent_code(text, self.tab_stop),
            Block::RawBlock(format, text) => {
                if is_plain_format(format) {
                    text.strip_suffix('\n').unwrap_or(text).to_owned()
                } else {
                    String::new()
                }
            }
            Block::BlockQuote(blocks) => self.block_quote(blocks, width, 0),
            Block::BulletList(items) => self.bullet_list(items, width),
            Block::OrderedList(attrs, items) => self.ordered_list(attrs, items, width),
            Block::DefinitionList(items) => self.definition_list(items, width),
            Block::HorizontalRule => "-".repeat(self.width),
            Block::Table(table) => self.table(table, width),
            Block::Figure(attr, caption, blocks) => {
                match self.simple_figure(attr, &caption.long, blocks) {
                    Some(rendered) => rendered,
                    None => self.blocks_to_string(blocks, width, false, 0),
                }
            }
            Block::Div(_, blocks) => self.blocks_to_string(blocks, width, false, 0),
            Block::LineBlock(lines) => self.line_block(lines, width, hang),
        }
    }

    fn block_with_offset(
        &mut self,
        block: &Block,
        width: usize,
        hang: bool,
        initial: usize,
    ) -> String {
        match block {
            Block::Plain(inlines) | Block::Para(inlines) => {
                let pieces = self.pieces(inlines);
                fill_groups(&pieces, &[], width, initial, hang, self.wrap)
            }
            Block::BlockQuote(children) => self.block_quote(children, width, initial),
            Block::Div(_, children) => self.blocks_to_string(children, width, hang, initial),
            _ => self.block(block, width, hang),
        }
    }

    fn block_quote(&mut self, blocks: &[Block], width: usize, initial: usize) -> String {
        let literate = self.extensions.contains(Extension::LiterateHaskell);
        let margin = if literate { 3 } else { 2 };
        let body = self
            .prefixed_blocks(blocks, width.saturating_sub(margin), true, initial)
            .text;
        let body = offset_quoted_table(opening_block(blocks), body);
        if literate {
            indent_block(&quote_block(&body), " ", " ")
        } else {
            indent_block(&body, "  ", "  ")
        }
    }

    /// A figure with no attributes whose body is a single bare image (a `Plain` holding one image
    /// that itself carries no identifier or classes) renders as that image with the caption text in
    /// place of its alternate text: `[caption]`. Any richer figure returns `None` so the caller
    /// renders the body blocks instead.
    fn simple_figure(
        &mut self,
        attr: &Attr,
        caption_long: &[Block],
        blocks: &[Block],
    ) -> Option<String> {
        if !attr.id.is_empty() || !attr.classes.is_empty() || !attr.attributes.is_empty() {
            return None;
        }
        let [Block::Plain(inlines)] = blocks else {
            return None;
        };
        let [Inline::Image(image_attr, _, target)] = inlines.as_slice() else {
            return None;
        };
        if !image_attr.id.is_empty()
            || !image_attr.classes.is_empty()
            || !image_attr.attributes.is_empty()
        {
            return None;
        }
        let caption_inlines = figure_caption_inlines(caption_long)?;
        let image = Inline::Image(image_attr.clone(), caption_inlines, target.clone());
        let mut out = Vec::new();
        self.inline(&image, &mut out);
        Some(pieces_to_string(&out))
    }

    fn line_block(&mut self, lines: &[Vec<Inline>], width: usize, hang: bool) -> String {
        let rendered: Vec<String> = lines
            .iter()
            .enumerate()
            .map(|(index, line)| {
                let pieces = self.pieces(line);
                if hang && index == 0 {
                    fill_hang(&pieces, width, self.wrap)
                } else {
                    fill(&pieces, width, self.wrap)
                }
            })
            .collect();
        rendered.join("\n")
    }

    fn bullet_list(&mut self, items: &[Vec<Block>], width: usize) -> String {
        let loose = is_loose(items);
        let (first, rest) = if self.extensions.contains(Extension::FourSpaceRule) {
            let field = self.four_space_field();
            (pad_marker("-", field), " ".repeat(field))
        } else {
            ("- ".to_owned(), "  ".to_owned())
        };
        let body_width = width.saturating_sub(rest.len());
        let rendered: Vec<String> = items
            .iter()
            .map(|item| {
                let body = self.item_blocks(item, body_width, 0).text;
                indent_block(&body, &first, &rest)
            })
            .collect();
        join_merging_blanks(&rendered, item_separator(loose))
    }

    /// The marker field and indent of a bullet item or definition under `four_space_rule`: one tab
    /// stop of at least two columns.
    fn four_space_field(&self) -> usize {
        self.tab_stop.max(2)
    }

    fn ordered_list(
        &mut self,
        attrs: &ListAttributes,
        items: &[Vec<Block>],
        width: usize,
    ) -> String {
        let loose = is_loose(items);
        let rendered: Vec<String> = items
            .iter()
            .enumerate()
            .map(|(offset, item)| {
                let marker = ordered_marker(attrs.start, offset, attrs.style, attrs.delim);
                let first_field = ordered_field(&marker, self.tab_stop);
                let field = if self.extensions.contains(Extension::FourSpaceRule) {
                    self.tab_stop
                } else {
                    first_field
                };
                let body = self
                    .item_blocks(item, width.saturating_sub(field), first_field - field)
                    .text;
                let first = pad_marker(&marker, first_field);
                let rest = " ".repeat(field);
                indent_block(&body, &first, &rest)
            })
            .collect();
        join_merging_blanks(&rendered, item_separator(loose))
    }

    fn definition_list(
        &mut self,
        items: &[(Vec<Inline>, Vec<Vec<Block>>)],
        width: usize,
    ) -> String {
        let groups: Vec<String> = items
            .iter()
            .map(|(term, definitions)| {
                let term_pieces = self.pieces(term);
                let mut group = self.term_line(&term_pieces);
                let mut previous: Option<Tail> = None;
                for definition in definitions {
                    let field = if self.extensions.contains(Extension::FourSpaceRule) {
                        self.four_space_field()
                    } else {
                        2
                    };
                    let rest = " ".repeat(field);
                    let body = self.item_blocks(definition, width.saturating_sub(field), 0);
                    let indented = indent_block(&body.text, &rest, &rest);
                    if !group.is_empty() {
                        let runs_on = match previous {
                            None => !is_loose_definition(definition),
                            Some(Tail::Text) => true,
                            Some(Tail::Raw) => matches!(
                                definition.first(),
                                Some(Block::Plain(_) | Block::RawBlock(..))
                            ),
                            Some(Tail::Blank) => false,
                        };
                        push_merging_blanks(&mut group, if runs_on { "\n" } else { "\n\n" }, "");
                    }
                    group.push_str(&indented);
                    previous = Some(body.tail);
                }
                group
            })
            .collect();
        join_merging_blanks(&groups, "\n\n")
    }

    /// Render a definition term without wrapping it. Spaces stay as written, and each line break
    /// (or soft break, when breaks are preserved) ends a line, with no line left empty.
    fn term_line(&self, pieces: &[Piece]) -> String {
        let soft = if self.wrap == WrapMode::Preserve {
            '\n'
        } else {
            ' '
        };
        let mut text = String::new();
        for piece in pieces {
            match piece {
                Piece::Text(part) => text.push_str(part),
                Piece::Space => text.push(' '),
                Piece::Soft => text.push(soft),
                Piece::Hard => text.push('\n'),
            }
        }
        let lines: Vec<&str> = text.split('\n').filter(|line| !line.is_empty()).collect();
        lines.join("\n")
    }

    /// Every layout pads its cells out to their column width, so a table nested in a cell is paid
    /// for once per row of the enclosing column; the rendering is charged against the write's
    /// output ceiling and abandoned once that ceiling is passed, both before the rows are rendered
    /// and once they are in hand.
    fn table(&mut self, table: &Table, width: usize) -> String {
        if budget::exhausted() {
            return String::new();
        }
        if table.col_specs.is_empty() {
            // With no columns only the blank line after the table, or its caption, remains.
            return self
                .table_caption(table, TableForm::Simple, width)
                .unwrap_or_else(|| "\n".to_owned());
        }
        // Bound fractional widths by the fill column even during unconstrained measurement.
        let width = width.min(self.width);
        let form = table_form(table);
        let body = match form {
            TableForm::Simple => self.simple_table(table),
            TableForm::Multiline => self.multiline_table(table, self.width),
            TableForm::Grid => self.grid_table(table, self.width),
        };
        if budget::exhausted() {
            return String::new();
        }
        let rendered = match self.table_caption(table, form, width) {
            Some(caption) if body.is_empty() => caption,
            Some(caption) => format!("{body}\n\n{caption}"),
            None => body,
        };
        budget::charge(rendered.len());
        rendered
    }

    /// A simple table: one line per cell, column width sized to the widest cell. A non-empty header
    /// is underlined with a per-column dash rule; a headerless table is fenced by dash rules above
    /// and below. Indented two columns.
    fn simple_table(&mut self, table: &Table) -> String {
        let columns = table.col_specs.len();
        let aligns: Vec<&Alignment> = table.col_specs.iter().map(|spec| &spec.align).collect();
        let header: Vec<Vec<SimpleCell>> = head_rows(table)
            .iter()
            .map(|row| self.simple_row(row, columns))
            .collect();
        let body: Vec<Vec<SimpleCell>> = body_rows(table)
            .iter()
            .map(|row| self.simple_row(row, columns))
            .collect();
        let has_header = !header.is_empty();

        let mut field = vec![2usize; columns];
        for row in header.iter().chain(body.iter()) {
            for (index, cell) in row.iter().enumerate() {
                if let Some(width) = field.get_mut(index) {
                    *width = (*width).max(cell.width + 2);
                }
            }
        }
        let rule = dash_rule(&field);

        let mut lines: Vec<String> = Vec::new();
        let lay = |row: &[SimpleCell]| {
            let cells: Vec<Vec<String>> = row.iter().map(|cell| cell.lines.clone()).collect();
            lay_row(&cells, &field, &aligns)
        };
        if has_header {
            for row in &header {
                lines.extend(lay(row));
            }
            lines.push(rule);
            for row in &body {
                lines.extend(lay(row));
            }
        } else {
            lines.push(rule.clone());
            for row in &body {
                lines.extend(lay(row));
            }
            lines.push(rule);
        }
        indent_lines(&lines, 2)
    }

    /// A multiline table: cells wrap within their column and rows are separated by blank lines.
    /// Column widths come from explicit fractional specs (floored at the widest unbreakable word)
    /// or, lacking those, from the natural content width. Indented two columns.
    fn multiline_table(&mut self, table: &Table, width: usize) -> String {
        let columns = table.col_specs.len();
        let aligns: Vec<&Alignment> = table.col_specs.iter().map(|spec| &spec.align).collect();
        let header: Vec<Vec<Vec<Piece>>> = head_rows(table)
            .iter()
            .map(|row| self.row_pieces(row, columns))
            .collect();
        let body: Vec<Vec<Vec<Piece>>> = body_rows(table)
            .iter()
            .map(|row| self.row_pieces(row, columns))
            .collect();
        let has_header = !header.is_empty();

        let mut natural = vec![0usize; columns];
        let mut minword = vec![0usize; columns];
        for row in header.iter().chain(body.iter()) {
            for (index, cell) in row.iter().enumerate() {
                let (cell_width, word) = measure_pieces(cell);
                if let Some(value) = natural.get_mut(index) {
                    *value = (*value).max(cell_width);
                }
                if let Some(value) = minword.get_mut(index) {
                    *value = (*value).max(word);
                }
            }
        }
        let field: Vec<usize> = (0..columns)
            .map(
                |index| match table.col_specs.get(index).map(|spec| &spec.width) {
                    Some(ColWidth::ColWidth(fraction)) if *fraction > 0.0 => {
                        // Clamp fractions to the line width before allocating rules.
                        #[allow(
                            clippy::cast_precision_loss,
                            clippy::cast_possible_truncation,
                            clippy::cast_sign_loss
                        )]
                        let scaled = (fraction * width.saturating_sub(1) as f64)
                            .floor()
                            .max(0.0)
                            .min(width as f64) as usize;
                        scaled.max(minword.get(index).copied().unwrap_or(0) + 2)
                    }
                    _ => natural.get(index).copied().unwrap_or(0) + 2,
                },
            )
            .collect();

        let contiguous = "-".repeat(field.iter().sum::<usize>() + columns.saturating_sub(1));
        let percolumn = dash_rule(&field);
        let mut lines: Vec<String> = Vec::new();
        if has_header {
            lines.push(contiguous.clone());
            for row in &header {
                lines.extend(lay_row(&filled_cells(row, &field), &field, &aligns));
            }
            lines.push(percolumn);
            extend_multiline_body(&mut lines, &body, &field, &aligns);
            lines.push(contiguous);
        } else {
            lines.push(percolumn.clone());
            extend_multiline_body(&mut lines, &body, &field, &aligns);
            lines.push(percolumn);
        }
        indent_lines(&lines, 2)
    }

    /// A grid table: bordered cells that carry spans, block-level content, or a footer. Column
    /// widths come from explicit fractional specs or a content-proportional fit; the engine in
    /// [`crate::grid`] draws the borders. Not indented.
    fn grid_table(&mut self, table: &Table, width: usize) -> String {
        let columns = table.col_specs.len();
        let aligns: Vec<Alignment> = table
            .col_specs
            .iter()
            .map(|spec| spec.align.clone())
            .collect();
        let head: Vec<&Row> = table.head.rows.iter().collect();
        let body = body_rows(table);
        let foot: Vec<&Row> = table.foot.rows.iter().collect();
        let head_layout = grid::place_columns(&head, columns);
        let body_layout = grid::place_columns(&body, columns);
        let foot_layout = grid::place_columns(&foot, columns);

        // Deferred note numbers affect the measured cell widths.
        let key = (std::ptr::from_ref(table) as usize, self.footnotes.len());
        let [natural, minword] = if let Some(measured) = self.table_measurements.get(&key) {
            measured.clone()
        } else {
            let mut natural = vec![0usize; columns];
            let mut minword = vec![0usize; columns];
            let snapshot = self.footnotes.len();
            budget::refunded(|| {
                for (rows, layout) in [
                    (&head, &head_layout),
                    (&body, &body_layout),
                    (&foot, &foot_layout),
                ] {
                    self.measure_grid(rows, layout, &mut natural, &mut minword);
                }
            });
            self.footnotes.truncate(snapshot);
            let measured = [natural, minword];
            self.table_measurements.insert(key, measured.clone());
            measured
        };

        let colspans: Vec<(usize, usize)> = [&head_layout, &body_layout, &foot_layout]
            .into_iter()
            .flatten()
            .flatten()
            .copied()
            .filter(|&(_, span)| span > 1)
            .collect();
        let content = grid::grid_content_widths(
            &table.col_specs,
            &natural,
            &minword,
            &colspans,
            columns,
            width,
            self.wrap,
        );
        let col_widths: Vec<usize> = content
            .iter()
            .map(|content_width| content_width + 2)
            .collect();
        let head_grid = self.grid_rows(&head, &head_layout, &content);
        let body_grid = self.grid_rows(&body, &body_layout, &content);
        let foot_grid = self.grid_rows(&foot, &foot_layout, &content);

        grid::render(&grid::GridTable {
            col_widths,
            aligns: Some(aligns.as_slice()),
            head: head_grid,
            body: body_grid,
            foot: foot_grid,
        })
    }

    /// Render a row's cells, one per column, padding a short row with empty cells. A cell is one
    /// line, or one line per source line when soft breaks are preserved.
    fn simple_row(&mut self, row: &Row, columns: usize) -> Vec<SimpleCell> {
        let mut out = vec![SimpleCell::default(); columns];
        for (index, cell) in row.cells.iter().enumerate() {
            if let Some(slot) = out.get_mut(index) {
                let pieces = self.pieces(cell_inlines(cell));
                let (lines, width) = simple_cell_lines(&pieces, self.wrap == WrapMode::Preserve);
                *slot = SimpleCell { lines, width };
            }
        }
        out
    }

    /// Render a row's cells to inline pieces, one entry per column, padding a short row with empty
    /// cells. Building the pieces once records any footnotes a single time.
    fn row_pieces(&mut self, row: &Row, columns: usize) -> Vec<Vec<Piece>> {
        let mut out: Vec<Vec<Piece>> = (0..columns).map(|_| Vec::new()).collect();
        for (index, cell) in row.cells.iter().enumerate() {
            if let Some(slot) = out.get_mut(index) {
                *slot = self.pieces(cell_inlines(cell));
            }
        }
        out
    }

    /// Accumulate the natural and longest-word widths of every single-column cell into the
    /// per-column maxima, rendering each cell at an unconstrained width.
    fn measure_grid(
        &mut self,
        rows: &[&Row],
        layout: &[Vec<(usize, usize)>],
        natural: &mut [usize],
        minword: &mut [usize],
    ) {
        for (row_index, row) in rows.iter().enumerate() {
            for (cell_index, cell) in row.cells.iter().enumerate() {
                let Some(&(start, span)) = layout
                    .get(row_index)
                    .and_then(|placements| placements.get(cell_index))
                else {
                    continue;
                };
                let lines = self.cell_lines(&cell.content, MEASURE_WIDTH);
                let (width, word) = grid::measure_lines(&lines);
                let share_natural = width.div_ceil(span.max(1));
                let share_word = word.div_ceil(span.max(1));
                for column in start..start + span {
                    if let Some(value) = natural.get_mut(column) {
                        *value = (*value).max(share_natural);
                    }
                    if let Some(value) = minword.get_mut(column) {
                        *value = (*value).max(share_word);
                    }
                }
            }
        }
    }

    /// Build the grid rows for one section, rendering each cell's content to lines at the width of
    /// the columns it spans.
    fn grid_rows(
        &mut self,
        rows: &[&Row],
        layout: &[Vec<(usize, usize)>],
        content: &[usize],
    ) -> Vec<grid::GridRow> {
        let mut result = Vec::with_capacity(rows.len());
        for (row_index, row) in rows.iter().enumerate() {
            let mut cells = Vec::with_capacity(row.cells.len());
            for (cell_index, cell) in row.cells.iter().enumerate() {
                let Some(&(start, span)) = layout
                    .get(row_index)
                    .and_then(|placements| placements.get(cell_index))
                else {
                    continue;
                };
                let width = grid::merged_width(content, start, span);
                let lines = self.cell_lines(&cell.content, width);
                cells.push(grid::GridCell {
                    lines,
                    row_span: grid::span_count(cell.row_span),
                    col_span: grid::span_count(cell.col_span),
                });
            }
            result.push(grid::GridRow { cells });
        }
        result
    }

    /// Render a cell's block content to lines at the given width.
    fn cell_lines(&mut self, content: &[Block], width: usize) -> Vec<String> {
        let outer = std::mem::replace(&mut self.in_item, false);
        let text = self.blocks_to_string(content, width, false, 0);
        self.in_item = outer;
        if text.is_empty() {
            Vec::new()
        } else {
            text.split('\n').map(str::to_owned).collect()
        }
    }

    /// The caption block, prefixed `: ` and indented to match the table form (two columns for
    /// simple and multiline tables, none for grids). A non-empty caption carries any table
    /// attributes as a trailing `{#id .class key="value"}` suffix.
    fn table_caption(&mut self, table: &Table, form: TableForm, width: usize) -> Option<String> {
        let base = if matches!(form, TableForm::Grid) {
            0
        } else {
            2
        };
        let inlines = caption_inlines(&table.caption.long);
        if inlines.is_empty() {
            return None;
        }
        let mut pieces = self.pieces(&inlines);
        if let Some(suffix) = attribute_suffix(&table.attr) {
            push_caption_suffix(&mut pieces, suffix);
        }
        let body = fill_offset(&pieces, width.saturating_sub(base), 2, self.wrap);
        let first = format!("{}: ", " ".repeat(base));
        let rest = " ".repeat(base);
        Some(indent_block(&body, &first, &rest))
    }

    fn pieces(&mut self, inlines: &[Inline]) -> Vec<Piece> {
        let mut out = Vec::new();
        self.extend_pieces(inlines, &mut out);
        hold_block_markers(
            &mut out,
            true,
            self.in_list_content,
            self.wrap == WrapMode::Preserve,
        );
        out
    }

    /// Append the inline sequence's pieces to `out`. A `Str` ending in `!` immediately before a link
    /// or span is escaped so it is not re-read as the image marker.
    fn extend_pieces(&mut self, inlines: &[Inline], out: &mut Vec<Piece>) {
        for (position, inline) in inlines.iter().enumerate() {
            if let Inline::Str(text) = inline
                && let Some(prefix) = text.strip_suffix('!')
                && matches!(
                    inlines.get(position + 1),
                    Some(Inline::Link(..) | Inline::Span(..))
                )
            {
                out.push(Piece::text(format!("{prefix}\\!")));
                continue;
            }
            self.inline(inline, out);
        }
    }

    fn inline(&mut self, inline: &Inline, out: &mut Vec<Piece>) {
        match inline {
            Inline::Str(text) => {
                out.push(Piece::text(if self.extensions.contains(Extension::Smart) {
                    unsmarten(text)
                } else {
                    text.clone()
                }));
            }
            Inline::Code(_, text) => out.push(Piece::text(text.clone())),
            Inline::Emph(inlines) if self.extensions.contains(Extension::Gutenberg) => {
                match inlines.as_slice() {
                    [Inline::Emph(inner)] => self.extend_pieces(inner, out),
                    _ => self.wrap_markup("_", inlines, out),
                }
            }
            Inline::Strong(inlines) if self.extensions.contains(Extension::Gutenberg) => {
                let start = out.len();
                self.extend_pieces(inlines, out);
                uppercase_pieces(out, start);
            }
            Inline::Emph(inlines)
            | Inline::Strong(inlines)
            | Inline::Underline(inlines)
            | Inline::Cite(_, inlines)
            | Inline::Span(_, inlines) => self.extend_pieces(inlines, out),
            Inline::Link(_, inlines, target) => {
                if let [Inline::Str(text)] = inlines.as_slice()
                    && is_uri(&target.url)
                    && label_matches_url(text, &target.url)
                {
                    out.push(Piece::text(target.url.to_string()));
                } else {
                    self.extend_pieces(inlines, out);
                }
            }
            Inline::Strikeout(inlines) => self.wrap_markup("~~", inlines, out),
            Inline::Superscript(inlines) => self.script(inlines, Script::Super, out),
            Inline::Subscript(inlines) => self.script(inlines, Script::Sub, out),
            Inline::SmallCaps(inlines) => {
                let start = out.len();
                self.extend_pieces(inlines, out);
                uppercase_pieces(out, start);
            }
            Inline::Quoted(kind, inlines) => {
                let (open, close) = if self.extensions.contains(Extension::Smart) {
                    match kind {
                        QuoteType::SingleQuote => ('\'', '\''),
                        QuoteType::DoubleQuote => ('"', '"'),
                    }
                } else {
                    quote_marks(kind)
                };
                out.push(Piece::text(open.to_string()));
                self.extend_pieces(inlines, out);
                out.push(Piece::text(close.to_string()));
            }
            Inline::Space => out.push(Piece::Space),
            Inline::SoftBreak => out.push(Piece::Soft),
            Inline::LineBreak if self.breaks_as_spaces => out.push(Piece::Space),
            Inline::LineBreak => out.push(Piece::Hard),
            Inline::Math(kind, tex) => self.math(kind, tex, out),
            Inline::RawInline(format, text) => {
                if is_plain_format(format) {
                    out.push(Piece::text(text.to_string()));
                }
            }
            Inline::Image(_, inlines, target) => {
                out.push(Piece::text("["));
                if carta_ast::to_plain_text(inlines) != target.url {
                    self.extend_pieces(inlines, out);
                }
                out.push(Piece::text("]"));
            }
            Inline::Note(blocks) => {
                let outer = std::mem::take(&mut self.in_list_content);
                let marker = self.record_note(blocks);
                self.in_list_content = outer;
                out.push(Piece::text(marker));
            }
        }
    }

    /// Wrap `inlines` in `marker`s. Spaces and breaks at either edge move outside the markers;
    /// content that is all space keeps empty markers after its spaces.
    fn wrap_markup(&mut self, marker: &str, inlines: &[Inline], out: &mut Vec<Piece>) {
        if inlines.is_empty() {
            return;
        }
        let body = self.pieces(inlines);
        push_enclosed(out, body, marker, marker);
    }

    /// Render super- or subscript content. Text that maps wholly to the script's glyphs keeps its
    /// spaces and breaks as layout pieces; otherwise the content is flattened to one trimmed line,
    /// mapped to superscript glyphs when every character has one, else parenthesized (`^(…)`,
    /// `_(…)`).
    fn script(&mut self, inlines: &[Inline], kind: Script, out: &mut Vec<Piece>) {
        let start = out.len();
        if map_script_pieces(inlines, kind, out) {
            return;
        }
        out.truncate(start);
        let mode = match self.wrap {
            WrapMode::Preserve => WrapMode::Preserve,
            WrapMode::Auto | WrapMode::None => WrapMode::None,
        };
        let pieces = self.pieces(inlines);
        let mut text = fill(&pieces, usize::MAX, mode);
        let preserve = matches!(mode, WrapMode::Preserve);
        // A break after the last word survives the flattening as one trailing newline.
        let ends_with_break = pieces
            .iter()
            .rev()
            .find(|piece| {
                !matches!(piece, Piece::Space) && (preserve || !matches!(piece, Piece::Soft))
            })
            .is_some_and(|piece| matches!(piece, Piece::Hard | Piece::Soft));
        if ends_with_break && !text.is_empty() {
            text.push('\n');
        }
        let rendered = map_script(&text, Script::Super).unwrap_or_else(|| match kind {
            Script::Super => format!("^({text})"),
            Script::Sub => format!("_({text})"),
        });
        out.push(Piece::text(rendered));
    }

    /// Render convertible math as text, or retain unsupported source with math delimiters.
    ///
    /// Inline fallback trims edge whitespace; display fallback preserves it.
    /// Display formulas occupy separate lines without surrounding blank lines.
    fn math(&mut self, kind: &MathType, tex: &str, out: &mut Vec<Piece>) {
        let display = matches!(kind, MathType::DisplayMath);
        if display {
            out.push(Piece::Hard);
        }
        if let Some(inlines) = crate::math::to_inlines(tex) {
            for inline in &inlines {
                self.inline(inline, out);
            }
        } else {
            let (delimiter, body) = match kind {
                MathType::InlineMath => ("$", tex.trim()),
                MathType::DisplayMath => ("$$", tex),
            };
            out.push(Piece::text(format!("{delimiter}{body}{delimiter}")));
        }
        if display {
            out.push(Piece::Hard);
        }
    }
}

impl NotesHost for State {
    fn notes(&mut self) -> &mut Vec<String> {
        &mut self.footnotes
    }

    fn note_order(&mut self) -> &mut NoteOrder {
        &mut self.note_order
    }

    fn render_block(&mut self, block: &Block, width: usize) -> String {
        let outer = std::mem::replace(&mut self.in_item, false);
        let text = self.block(block, width, false);
        self.in_item = outer;
        text
    }

    fn render_offset_paragraph(
        &mut self,
        inlines: &[Inline],
        width: usize,
        initial: usize,
    ) -> String {
        let pieces = self.pieces(inlines);
        fill_offset(&pieces, width, initial, self.wrap)
    }

    fn base_width(&self) -> usize {
        self.width
    }

    fn tab_stop(&self) -> usize {
        self.tab_stop
    }

    fn note_opens_apart(&self, blocks: &[Block]) -> bool {
        opens_apart(blocks)
    }
}

/// A simple-table cell: its non-blank lines, with edge spaces dropped and inner runs collapsed, and
/// the width its column reserves, which still counts every space.
#[derive(Debug, Clone, Default)]
struct SimpleCell {
    lines: Vec<String>,
    width: usize,
}

/// Whether blocks open with a horizontal rule, definition list, or table with no columns.
fn opens_apart(blocks: &[Block]) -> bool {
    opening_block(blocks).is_some_and(|block| {
        matches!(block, Block::HorizontalRule | Block::DefinitionList(_))
            || is_columnless_table(block)
    })
}

/// The block that opens a rendered sequence, looking into divs and past raw blocks for other
/// formats.
fn opening_block(blocks: &[Block]) -> Option<&Block> {
    let first = blocks
        .iter()
        .find(|block| !matches!(block, Block::RawBlock(format, _) if !is_plain_format(format)));
    match first {
        Some(Block::Div(_, children) | Block::Figure(_, _, children)) => opening_block(children),
        _ => first,
    }
}

/// Whether a raw node targets this writer and should pass its content through verbatim. Raw content
/// whose format matches `plain` (case-insensitively) is emitted; everything else is dropped.
fn is_plain_format(format: &Format) -> bool {
    format.0.eq_ignore_ascii_case("plain")
}

/// Collapse Unicode smart punctuation in a text run to its ASCII form for a `smart`-enabled render;
/// every other character passes through unchanged.
fn unsmarten(text: &str) -> Text {
    let mut out = Text::with_capacity(text.len());
    for ch in text.chars() {
        match ascii_punctuation(ch) {
            Some(ascii) => out.push_str(ascii),
            None => out.push(ch),
        }
    }
    out
}

/// Whether a single definition lays out with blank lines. A definition is rendered
/// compactly only when its first block is a [`Block::Plain`]; an empty definition or one that opens
/// with block-level content (a paragraph, list, quote, code block, …) gets blank-line spacing.
fn is_loose_definition(blocks: &[Block]) -> bool {
    !matches!(blocks.first(), Some(Block::Plain(_)))
}

/// Uppercase the text of every piece from `start` onward, in place (small-caps rendering).
fn uppercase_pieces(pieces: &mut [Piece], start: usize) {
    for piece in pieces.iter_mut().skip(start) {
        if let Piece::Text(text) = piece {
            *text = text.to_uppercase();
        }
    }
}

fn join_pieces(pieces: &[Piece], hard: char) -> String {
    let mut out = String::new();
    for piece in pieces {
        match piece {
            Piece::Text(text) => out.push_str(text),
            Piece::Space | Piece::Soft => out.push(' '),
            Piece::Hard => out.push(hard),
        }
    }
    out
}

// Adjacent blocks share the larger blank margin instead of adding both margins.
fn trim_overlapping_blank_lines(text: &mut String, previous: &str) {
    let leading = text.bytes().take_while(|&byte| byte == b'\n').count();
    text.drain(..leading.min(closing_newlines(previous)));
}

fn pieces_to_string(pieces: &[Piece]) -> String {
    join_pieces(pieces, '\n')
}

/// Flatten a figure caption's blocks into one inline sequence, joining successive paragraphs with a
/// line break. An empty caption yields an empty sequence; a caption holding anything other than
/// paragraphs yields `None`.
fn figure_caption_inlines(blocks: &[Block]) -> Option<Vec<Inline>> {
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

/// Flatten a header's inline pieces to a single line: a forced break renders as a space, keeping a
/// header on one line.
fn header_text(pieces: &[Piece]) -> String {
    join_pieces(pieces, ' ')
}

/// Render a table's attributes as a trailing `{#id .class key="value"}` suffix, or `None` when the
/// table carries no attributes.
fn attribute_suffix(attr: &Attr) -> Option<String> {
    if attr.id.is_empty() && attr.classes.is_empty() && attr.attributes.is_empty() {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    if !attr.id.is_empty() {
        parts.push(format!("#{}", attr.id));
    }
    for class in attr.classes.iter().filter(|class| !class.is_empty()) {
        parts.push(format!(".{class}"));
    }
    for (key, value) in &attr.attributes {
        parts.push(format!("{key}=\"{value}\""));
    }
    Some(format!("{{{}}}", parts.join(" ")))
}

#[derive(Debug, Clone, Copy)]
enum Script {
    Super,
    Sub,
}

/// Append the script's pieces to `out`: each `Str` mapped to the script's glyphs, spaces and breaks
/// kept as layout pieces, and spans entered. Returns `false` (leaving `out` partly extended) when a
/// character has no glyph or the content holds any other inline.
fn map_script_pieces(inlines: &[Inline], kind: Script, out: &mut Vec<Piece>) -> bool {
    for inline in inlines {
        match inline {
            Inline::Str(text) => match map_script(text, kind) {
                Some(mapped) => out.push(Piece::text(mapped)),
                None => return false,
            },
            Inline::Space => out.push(Piece::Space),
            Inline::SoftBreak => out.push(Piece::Soft),
            Inline::LineBreak => out.push(Piece::Hard),
            Inline::Span(_, children) => {
                if !map_script_pieces(children, kind, out) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

/// Map an entire run to a single script, or `None` if any character lacks a glyph in that script.
fn map_script(text: &str, kind: Script) -> Option<String> {
    text.chars().map(|ch| script_char(ch, kind)).collect()
}

/// Whether a character passes through the script mappers unchanged. Every space, meaning the ASCII
/// whitespace controls (`\t \n \v \f \r`), `' '`, and any Unicode space separator (category `Zs`,
/// such as the fixed-width math spaces), keeps a run convertible and renders as itself, while a
/// line/paragraph separator, a zero-width mark, or any other format character does not.
fn is_script_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\u{000b}' | '\u{000c}' | '\r')
        || matches!(
            ch,
            '\u{00a0}' | '\u{1680}' | '\u{2000}'
                ..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
        )
}

fn script_char(ch: char, kind: Script) -> Option<char> {
    if is_script_space(ch) {
        return Some(ch);
    }
    let mapped = match kind {
        Script::Super => match ch {
            '0' => '\u{2070}',
            '1' => '\u{00b9}',
            '2' => '\u{00b2}',
            '3' => '\u{00b3}',
            '4' => '\u{2074}',
            '5' => '\u{2075}',
            '6' => '\u{2076}',
            '7' => '\u{2077}',
            '8' => '\u{2078}',
            '9' => '\u{2079}',
            '+' => '\u{207a}',
            '-' | '\u{2212}' => '\u{207b}',
            '=' => '\u{207c}',
            '(' => '\u{207d}',
            ')' => '\u{207e}',
            _ => return None,
        },
        Script::Sub => match ch {
            '0' => '\u{2080}',
            '1' => '\u{2081}',
            '2' => '\u{2082}',
            '3' => '\u{2083}',
            '4' => '\u{2084}',
            '5' => '\u{2085}',
            '6' => '\u{2086}',
            '7' => '\u{2087}',
            '8' => '\u{2088}',
            '9' => '\u{2089}',
            '+' => '\u{208a}',
            '-' => '\u{208b}',
            '=' => '\u{208c}',
            '(' => '\u{208d}',
            ')' => '\u{208e}',
            _ => return None,
        },
    };
    Some(mapped)
}

#[cfg(test)]
mod tests;
