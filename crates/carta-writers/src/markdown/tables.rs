//! Table rendering for the markdown engine: pipe and HTML forms, and the hooks of the shared
//! simple, multiline, and grid layout.

use carta_ast::{Alignment, Attr, Block, Caption, Cell, Inline, Row, Table};
use carta_core::{Extension, WrapMode, budget};

use crate::common::{
    Piece, TableHost, TableMeasurements, body_rows, caption_inlines, cell_inlines, chomp_breaks,
    continued_width, display_width, fill, has_line_break_outside_images, is_simple_cell,
    layout_table, pad_align_continued, pieces_nonempty, push_caption_suffix,
};
use crate::markdown_common::attr_is_empty;

use super::inlines::{oneline, oneline_collapsed};
use super::{State, attr_braces};

/// A pipe-table cell: its text as written, the text a padded column lays out, with each run of
/// inter-word spaces as one space, and the width its column must reserve. Either text may hold line
/// breaks that embedded HTML wrapped.
#[derive(Debug, Default)]
struct PipeCell {
    text: String,
    laid: String,
    width: usize,
}

impl State {
    /// Render a table in the dialect's native table syntax when it has one, else as a pipe table,
    /// a raw HTML table, or a `[TABLE]` placeholder.
    pub(super) fn table(&mut self, table: &Table, width: usize) -> String {
        if self.native_tables() {
            return layout_table(self, table, width);
        }
        if budget::exhausted() {
            return String::new();
        }
        if self.config.has(Extension::PipeTables) {
            return self.github_table(table, width);
        }
        if self.config.has(Extension::RawHtml) {
            self.html_table(table)
        } else {
            "[TABLE]".to_owned()
        }
    }

    /// Whether the dialect has a table syntax of its own beyond pipe tables.
    pub(super) fn native_tables(&self) -> bool {
        self.config.has(Extension::SimpleTables)
            || self.config.has(Extension::MultilineTables)
            || self.config.has(Extension::GridTables)
    }

    /// Render a table as a raw HTML block, for a dialect whose extension set gives it no native
    /// table syntax. A raw HTML block in markdown is terminated by a blank line, so any blank line
    /// the table's HTML spans (an empty body, the gap between two row groups) is collapsed by
    /// [`encode_html_block_blank_lines`] so the whole table stays a single block.
    fn html_table(&self, table: &Table) -> String {
        let html = crate::html::render_fragment(
            &[Block::Table(Box::new(table.clone()))],
            self.wrap,
            self.width,
        );
        encode_html_block_blank_lines(&html)
    }

    /// A GitHub table: a pipe table when every cell is a single line and no cell spans, otherwise an
    /// HTML table. A column-aligned pipe table whose columns together exceed the fill column drops to
    /// a narrow form with single-space cell padding. The caption follows the table as its own block.
    fn github_table(&mut self, table: &Table, width: usize) -> String {
        if !pipe_representable(table) && self.config.has(Extension::RawHtml) {
            return self.html_table(table);
        }
        let columns = table.col_specs.len();
        if columns == 0 {
            return self.github_captioned("||\n||".to_owned(), table, width);
        }
        let aligns: Vec<Alignment> = table
            .col_specs
            .iter()
            .map(|spec| spec.align.clone())
            .collect();
        let head_rows: Vec<&Row> = table.head.rows.iter().collect();
        let data_rows: Vec<&Row> = body_rows(table)
            .into_iter()
            .chain(table.foot.rows.iter())
            .collect();
        let header = head_rows.first();
        let header_cells = self.pipe_cells(header.map(|row| row.cells.as_slice()), columns);
        let data: Vec<Vec<PipeCell>> = data_rows
            .iter()
            .map(|row| self.pipe_cells(Some(&row.cells), columns))
            .collect();
        let mut col_widths = vec![3usize; columns];
        for cells in std::iter::once(&header_cells).chain(data.iter()) {
            for (index, cell) in cells.iter().enumerate() {
                if let Some(slot) = col_widths.get_mut(index) {
                    *slot = (*slot).max(cell.width);
                }
            }
        }
        let narrow = col_widths.iter().sum::<usize>() > width;
        let (row_widths, sep_widths) = if narrow {
            (None, vec![2usize; columns])
        } else {
            (Some(col_widths.as_slice()), col_widths.clone())
        };
        let mut lines = vec![pipe_row(&header_cells, row_widths, &aligns)];
        lines.push(pipe_separator(&sep_widths, &aligns));
        for cells in &data {
            lines.push(pipe_row(cells, row_widths, &aligns));
        }
        self.github_captioned(lines.join("\n"), table, width)
    }

    /// Follow a GitHub table's text with its caption block, if it has one.
    fn github_captioned(&mut self, table_text: String, table: &Table, width: usize) -> String {
        match self.github_caption(&table.caption, &table.attr, width) {
            Some(caption) => format!("{table_text}\n\n{caption}"),
            None => table_text,
        }
    }

    /// The GitHub-table caption: the caption blocks reflowed and concatenated with a hard break
    /// between blocks, carrying any table attributes as a trailing `{#id .class key="value"}`
    /// suffix. `None` when the caption has no inlines or lays out as no text at all.
    fn github_caption(&mut self, caption: &Caption, attr: &Attr, width: usize) -> Option<String> {
        let inlines = caption_inlines(&caption.long);
        if inlines.is_empty() {
            return None;
        }
        let mut pieces = self.pieces(&inlines);
        if let Some(suffix) = attribute_suffix(attr) {
            push_caption_suffix(&mut pieces, suffix);
        }
        pieces_nonempty(&pieces).then(|| fill(&pieces, width, self.wrap))
    }

    /// Render the cells of one pipe-table row to single-line strings, padding the row out to the
    /// column count with empty cells.
    fn pipe_cells(&mut self, cells: Option<&[Cell]>, columns: usize) -> Vec<PipeCell> {
        let mut out = Vec::with_capacity(columns);
        let cells = cells.unwrap_or(&[]);
        for index in 0..columns {
            let text = cells
                .get(index)
                .map(|cell| self.cell_oneline(cell))
                .unwrap_or_default();
            out.push(text);
        }
        out
    }

    /// Render a cell's content to a single line for a pipe table, escaping the cell delimiter: every
    /// `|` when the reader splits cells first, else each one in text or a link target. A leading
    /// space stays in the text; closing spaces drop from it but still count toward the column width,
    /// which is that of the widest line as written.
    fn cell_oneline(&mut self, cell: &Cell) -> PipeCell {
        let inlines = cell_inlines(cell);
        let outer = std::mem::replace(&mut self.pipe_cell, true);
        let mut pieces = self.paragraph_pieces(inlines);
        self.pipe_cell = outer;
        let spaces = |pieces: &[Piece]| {
            pieces
                .iter()
                .filter(|piece| !matches!(piece, Piece::Text(_)))
                .count()
        };
        let all_spaces = spaces(&pieces);
        chomp_breaks(&mut pieces);
        let closing_spaces = all_spaces - spaces(&pieces);
        let escape = |text: String| {
            if self.config.cells_split_first() {
                text.replace('|', "\\|")
            } else {
                text
            }
        };
        let text = escape(oneline(&pieces));
        let laid = escape(oneline_collapsed(&pieces));
        let mut widths: Vec<usize> = text.split('\n').map(display_width).collect();
        if let Some(last) = widths.last_mut() {
            *last += closing_spaces;
        }
        let width = widths.into_iter().max().unwrap_or(0);
        PipeCell { text, laid, width }
    }
}

impl TableHost for State {
    const TRIMS_SIMPLE_CELL_EDGES: bool = true;

    fn fill_width(&self) -> usize {
        self.width
    }

    fn wrap_mode(&self) -> WrapMode {
        self.wrap
    }

    fn cell_pieces(&mut self, inlines: &[Inline]) -> Vec<Piece> {
        self.paragraph_pieces(inlines)
    }

    fn caption_pieces(&mut self, inlines: &[Inline]) -> Vec<Piece> {
        self.pieces(inlines)
    }

    fn cell_lines(&mut self, content: &[Block], width: usize) -> Vec<String> {
        let rendered = self.item_to_string(content, width.max(1), 0).text;
        if rendered.is_empty() {
            Vec::new()
        } else {
            rendered.split('\n').map(str::to_owned).collect()
        }
    }

    fn attribute_suffix(&self, attr: &Attr) -> Option<String> {
        attribute_suffix(attr)
    }

    fn measurements(&mut self) -> &mut TableMeasurements {
        &mut self.table_measurements
    }

    fn measurement_variant(&self) -> bool {
        self.small_caps
    }
}

/// Encode the blank lines of a raw HTML fragment so it survives as one raw HTML block in markdown.
/// A blank line ends a raw HTML block, so the newline that opens one (any newline directly
/// following another) is rewritten as the `&#10;` character reference, leaving single line breaks
/// untouched. This keeps an HTML table embedded in a markdown dialect with no native table syntax
/// intact as a single raw block.
fn encode_html_block_blank_lines(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut prev_newline = false;
    for ch in html.chars() {
        if ch == '\n' && prev_newline {
            out.push_str("&#10;");
        } else {
            out.push(ch);
        }
        prev_newline = ch == '\n';
    }
    out
}

/// Whether a table can render as a pipe table: every cell holds at most one paragraph of inline
/// content that fits on a single line (no forced break), and no cell spans more than one row or
/// column. A table failing this falls back to an HTML render.
fn pipe_representable(table: &Table) -> bool {
    let rows = table
        .head
        .rows
        .iter()
        .chain(body_rows(table))
        .chain(table.foot.rows.iter());
    rows.flat_map(|row| row.cells.iter()).all(|cell| {
        cell.row_span <= 1
            && cell.col_span <= 1
            && is_simple_cell(cell)
            && !has_line_break_outside_images(cell_inlines(cell))
    })
}

/// Render a table's attributes as a trailing `{#id .class key="value"}` suffix, or `None` when the
/// table carries no attributes.
fn attribute_suffix(attr: &Attr) -> Option<String> {
    if attr_is_empty(attr) {
        return None;
    }
    Some(attr_braces(attr))
}

/// One pipe-table row, each cell wrapped in `| … |`. With `widths` each cell is laid out as a
/// block padded to its column width, the padding side set by its alignment: a later line of the
/// cell starts below the cell's first, at the column where the cell began, and the row goes on
/// after the cell's last line. Without `widths` (a table too wide to pad) each cell's text is
/// written as it is.
fn pipe_row(cells: &[PipeCell], widths: Option<&[usize]>, aligns: &[Alignment]) -> String {
    let mut out = String::from("|");
    let Some(widths) = widths else {
        for cell in cells {
            out.push(' ');
            out.push_str(&cell.text);
            out.push_str(" |");
        }
        return out;
    };
    let mut column = 1;
    for (index, width) in widths.iter().enumerate() {
        let text = cells.get(index).map_or("", |cell| cell.laid.as_str());
        let align = aligns
            .get(index)
            .cloned()
            .unwrap_or(Alignment::AlignDefault);
        let start = column;
        let count = text.split('\n').count();
        for (position, line) in text.split('\n').enumerate() {
            let opening = if position == 0 { " " } else { "" };
            let closing = if position + 1 == count { " " } else { "" };
            let content = format!("{opening}{line}{closing}");
            if position > 0 {
                out.push('\n');
                out.push_str(&" ".repeat(start));
                column = start;
            }
            let laid = pad_align_continued(&content, width + 2, &align);
            column += continued_width(&laid);
            out.push_str(&laid);
        }
        out.push('|');
        column += 1;
    }
    out
}

/// The pipe-table alignment separator row: a dash run per column, with colons marking each column's
/// alignment, padded to the column width.
fn pipe_separator(widths: &[usize], aligns: &[Alignment]) -> String {
    let mut out = String::from("|");
    for (index, &width) in widths.iter().enumerate() {
        let align = aligns
            .get(index)
            .cloned()
            .unwrap_or(Alignment::AlignDefault);
        out.push_str(&pipe_dashes(width, &align));
        out.push('|');
    }
    out
}

/// One column's alignment-separator field: a dash run spanning the column's full interior width
/// (`width + 2`, matching a content field's surrounding spaces), with colons replacing the edge
/// dashes per alignment and no surrounding padding.
fn pipe_dashes(width: usize, align: &Alignment) -> String {
    let interior = width + 2;
    let mut field = String::with_capacity(interior);
    match align {
        Alignment::AlignLeft => {
            field.push(':');
            field.push_str(&"-".repeat(interior.saturating_sub(1)));
        }
        Alignment::AlignRight => {
            field.push_str(&"-".repeat(interior.saturating_sub(1)));
            field.push(':');
        }
        Alignment::AlignCenter => {
            field.push(':');
            field.push_str(&"-".repeat(interior.saturating_sub(2)));
            field.push(':');
        }
        Alignment::AlignDefault => field.push_str(&"-".repeat(interior)),
    }
    field
}
