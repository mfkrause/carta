//! Table rendering for the reStructuredText writer: simple and grid layouts.

use carta_ast::{Block, Caption, ColWidth, Row, Table};
use carta_core::budget;

use crate::common::{body_rows, caption_inlines, display_width, head_rows, indent_block};
use crate::grid;

use super::{DeferredState, State};

impl State {
    /// Render a table with an optional indented `.. table::` caption.
    ///
    /// Use simple tables only without spans or explicit widths and within the fill column.
    /// Charge nested padding against the output limit before and after rendering rows.
    pub(super) fn table(&mut self, table: &Table) -> String {
        if budget::exhausted() {
            return String::new();
        }
        let columns = table.col_specs.len();
        // A table nested in a cell being measured still lays out as it will print.
        let measuring = std::mem::take(&mut self.measuring);
        let body = if columns == 0 {
            String::new()
        } else {
            self.table_body(table, columns)
        };
        self.measuring = measuring;
        if budget::exhausted() {
            return String::new();
        }
        // An unindented caption line would cut the directive off from the table that follows it.
        let rendered = match self.table_caption(&table.caption, body.is_empty()) {
            Some(caption) if body.is_empty() => caption,
            Some(caption) => format!("{caption}\n\n{}", indent_block(&body, "   ", "   ")),
            None => body,
        };
        budget::charge(rendered.len());
        rendered
    }

    /// Whether the table can use the simple form if its measured width fits the fill column.
    fn permits_simple_table(table: &Table, columns: usize) -> bool {
        if columns <= 1 {
            return false;
        }
        let rows: Vec<&Row> = table
            .head
            .rows
            .iter()
            .chain(body_rows(table))
            .chain(table.foot.rows.iter())
            .collect();
        if rows.is_empty() {
            return false;
        }
        let has_rowspan = rows
            .iter()
            .any(|row| row.cells.iter().any(|cell| cell.row_span > 1));
        let has_explicit = table
            .col_specs
            .iter()
            .any(|spec| matches!(spec.width, ColWidth::ColWidth(fraction) if fraction > 0.0));
        !has_rowspan && !has_explicit
    }

    /// A simple table: `=` rules above and below, plus one under a non-empty header. Cells render at
    /// their natural width with no wrapping; a column-spanning cell occupies its merged field, and a
    /// row holding one is followed by a `-` underline. Not indented.
    fn simple_table(&mut self, table: &Table, widths: &[usize]) -> String {
        let columns = widths.len();
        let head: Vec<&Row> = head_rows(table).iter().collect();
        let data: Vec<&Row> = body_rows(table)
            .into_iter()
            .chain(table.foot.rows.iter())
            .collect();
        let has_header = !head.is_empty();
        let rule = equals_rule(widths);
        // Without a field wide enough to hold a rule, the rows stand alone.
        let push_rule = |lines: &mut Vec<String>| {
            if !rule.is_empty() {
                lines.push(rule.clone());
            }
        };

        let mut lines: Vec<String> = Vec::new();
        push_rule(&mut lines);
        for row in &head {
            let after_rule = lines.last() == Some(&rule);
            self.simple_row(row, widths, columns, after_rule, &mut lines);
        }
        if has_header {
            push_rule(&mut lines);
        }
        for row in &data {
            let after_rule = lines.last() == Some(&rule);
            self.simple_row(row, widths, columns, after_rule, &mut lines);
        }
        push_rule(&mut lines);
        lines.join("\n")
    }

    /// Append one simple-table row: each cell's lines stacked across the fields its cells reach, the
    /// last of them left unpadded so trailing space is dropped, then a `-` underline when the row
    /// carries a column span. A row without cells adds no line.
    fn simple_row(
        &mut self,
        row: &Row,
        widths: &[usize],
        columns: usize,
        after_rule: bool,
        lines: &mut Vec<String>,
    ) {
        let mut col_lines: Vec<Vec<String>> = vec![Vec::new(); columns];
        let mut placements: Vec<(usize, usize)> = Vec::new();
        let mut col = 0;
        for cell in &row.cells {
            if col >= columns {
                break;
            }
            let span = grid::span_count(cell.col_span).min(columns - col);
            if let Some(slot) = col_lines.get_mut(col) {
                *slot = self.cell_lines(&cell.content, SIMPLE_WIDTH);
            }
            placements.push((col, span));
            col += span;
        }
        if col == 0 {
            return;
        }
        // After a `=` rule, a blank first field would read as a continuation line.
        if after_rule
            && let Some(first) = col_lines.first_mut()
            && first.is_empty()
        {
            first.push(EMPTY_CELL_ESCAPE.to_owned());
        }
        let height = col_lines.iter().map(Vec::len).max().unwrap_or(0).max(1);
        for line in 0..height {
            lines.push(lay_simple_line(&col_lines, widths, col, line));
        }
        if placements.iter().any(|&(_, span)| span > 1) {
            lines.push(colspan_underline(&placements, widths));
        }
    }

    /// Measure cells once to select the simple or grid form and size its columns.
    fn table_body(&mut self, table: &Table, columns: usize) -> String {
        let head: Vec<&Row> = table.head.rows.iter().collect();
        let body = body_rows(table);
        let foot: Vec<&Row> = table.foot.rows.iter().collect();
        let head_layout = grid::place_columns(&head, columns);
        let body_layout = grid::place_columns(&body, columns);
        let foot_layout = grid::place_columns(&foot, columns);

        let permits_simple = Self::permits_simple_table(table, columns);
        let rows = || head.iter().chain(&body).chain(&foot);
        let escaped_rows = escaped_rows(table, [&head, &body, &foot]);
        if permits_simple && escaped_rows.iter().all(Option::is_none) {
            return String::new();
        }
        // A simple table widens to hold a row with more cells than there are column specs. Past the
        // fill column its separators alone overflow the line, so no wider layout is ever needed.
        let widened = rows().map(|row| row_width(row)).fold(columns, usize::max);
        let permits_simple = permits_simple && widened <= self.width.saturating_add(1);
        let simple_columns = if permits_simple { widened } else { columns };
        let simple_layouts =
            [&head, &body, &foot].map(|rows| grid::place_columns(rows, simple_columns));
        // Deferred note numbers affect the measured cell widths.
        let key = (std::ptr::from_ref(table) as usize, self.snapshot());
        let [natural, minword, simple] = if let Some(measured) = self.table_measurements.get(&key) {
            measured.clone()
        } else {
            let mut natural = vec![1usize; columns];
            let mut minword = vec![0usize; columns];
            let mut simple = vec![0usize; simple_columns];
            let snapshot = self.snapshot();
            budget::refunded(|| {
                for (((rows, layout), simple_layout), escaped_row) in [
                    (&head, &head_layout),
                    (&body, &body_layout),
                    (&foot, &foot_layout),
                ]
                .into_iter()
                .zip(&simple_layouts)
                .zip(escaped_rows)
                {
                    self.measure_columns(
                        rows,
                        [layout, simple_layout],
                        escaped_row,
                        [&mut natural, &mut minword, &mut simple],
                    );
                }
            });
            self.restore(snapshot);
            let measured = [natural, minword, simple];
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
        // A simple table cannot align a span over a column that has no field of its own.
        let aligns_spans = colspans.is_empty() || !simple.contains(&0);
        if permits_simple
            && aligns_spans
            && simple.iter().sum::<usize>() + simple.len().saturating_sub(1) <= self.width
        {
            return self.simple_table(table, &simple);
        }

        let content = grid::grid_content_widths(
            &table.col_specs,
            &natural,
            &minword,
            &colspans,
            columns,
            self.width,
            self.wrap,
        );
        let col_widths: Vec<usize> = content.iter().map(|width| width + 2).collect();
        let head_grid = self.grid_rows(&head, &head_layout, &content);
        let body_grid = self.grid_rows(&body, &body_layout, &content);
        let foot_grid = self.grid_rows(&foot, &foot_layout, &content);

        grid::render(&grid::GridTable {
            col_widths,
            aligns: None,
            head: head_grid,
            body: body_grid,
            foot: foot_grid,
        })
    }

    /// Accumulate simple and grid column widths from each cell's unconstrained rendering, placing
    /// cells by the grid layout and the simple layout respectively. In the simple layout, a blank
    /// first cell of `escaped_row` is measured as the escape it is written as.
    fn measure_columns(
        &mut self,
        rows: &[&Row],
        [layout, simple_layout]: [&[Vec<(usize, usize)>]; 2],
        escaped_row: Option<usize>,
        [natural, minword, simple]: [&mut [usize]; 3],
    ) {
        for (row_index, row) in rows.iter().enumerate() {
            for (cell_index, cell) in row.cells.iter().enumerate() {
                let placement = |layout: &[Vec<(usize, usize)>]| {
                    layout
                        .get(row_index)
                        .and_then(|placements| placements.get(cell_index))
                        .copied()
                };
                let grid_placement = placement(layout);
                let simple_placement = placement(simple_layout);
                if grid_placement.is_none() && simple_placement.is_none() {
                    continue;
                }
                let measuring = std::mem::replace(&mut self.measuring, true);
                let lines = self.cell_lines(&cell.content, SIMPLE_WIDTH);
                self.measuring = measuring;
                let (width, word) = measure_unbreakable(&lines);
                // Measured lines keep spaces that the printed cell drops.
                let escaped = escaped_row == Some(row_index)
                    && cell_index == 0
                    && lines.iter().all(|line| line.trim_matches(' ').is_empty())
                    && self.cell_lines(&cell.content, SIMPLE_WIDTH).is_empty();
                let simple_width = if escaped {
                    display_width(EMPTY_CELL_ESCAPE)
                } else {
                    width
                };
                if let Some(value) = simple_placement.and_then(|(start, _)| simple.get_mut(start)) {
                    *value = (*value).max(simple_width);
                }
                let Some((start, span)) = grid_placement else {
                    continue;
                };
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
        let was_in_cell = self.in_cell;
        let blank_tail = self.blank_tail;
        self.in_cell = true;
        let text = self.blocks_to_string(content, width, false);
        self.in_cell = was_in_cell;
        self.blank_tail = blank_tail;
        if text.is_empty() {
            Vec::new()
        } else {
            text.split('\n').map(str::to_owned).collect()
        }
    }

    /// The `.. table::` directive carrying the caption, or `None` when the caption is empty. A forced
    /// break in the flattened caption starts a new line only when `keep_breaks` is set; the table's
    /// own attributes are not emitted.
    fn table_caption(&mut self, caption: &Caption, keep_breaks: bool) -> Option<String> {
        let inlines = caption_inlines(&caption.long);
        if inlines.is_empty() {
            return None;
        }
        Some(format!(
            ".. table:: {}",
            self.caption_text(&inlines, keep_breaks)
        ))
    }

    fn snapshot(&self) -> DeferredState {
        (
            self.footnotes.len(),
            self.substitutions.len(),
            self.fallback_count,
            self.used_names.len(),
            self.targets.len(),
        )
    }

    fn restore(&mut self, snapshot: DeferredState) {
        self.footnotes.truncate(snapshot.0);
        self.substitutions.truncate(snapshot.1);
        self.fallback_count = snapshot.2;
        self.used_names.truncate(snapshot.3);
        self.targets.truncate(snapshot.4);
    }
}

/// Width used to render a simple-table cell: large enough that its content never wraps, so a
/// column's width is the natural extent of its widest cell.
const SIMPLE_WIDTH: usize = 100_000;

/// How a simple table writes a blank first cell in the row right after a `=` rule.
const EMPTY_CELL_ESCAPE: &str = "\\ ";

/// For the head, body, and foot rows, the index of the row that a simple table prints right after
/// a `=` rule: the first head row with cells (unless the head is left out), and the first body or
/// foot row with cells. A simple table without such a row prints nothing.
fn escaped_rows(table: &Table, [head, body, foot]: [&[&Row]; 3]) -> [Option<usize>; 3] {
    let first_with_cells = |rows: &[&Row]| rows.iter().position(|row| !row.cells.is_empty());
    let head_row = if head_rows(table).is_empty() {
        None
    } else {
        first_with_cells(head)
    };
    let body_row = first_with_cells(body);
    let foot_row = if body_row.is_none() {
        first_with_cells(foot)
    } else {
        None
    };
    [head_row, body_row, foot_row]
}

/// The number of columns a row's cells reach.
fn row_width(row: &Row) -> usize {
    row.cells
        .iter()
        .map(|cell| grid::span_count(cell.col_span))
        .fold(0, usize::saturating_add)
}

/// A simple table's `=` rule: a run of `=` per column with content, joined by single spaces.
fn equals_rule(widths: &[usize]) -> String {
    widths
        .iter()
        .filter(|width| **width > 0)
        .map(|width| "=".repeat(*width))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The widest line and widest token across rendered lines, where a space escaped by a preceding
/// backslash holds its token together (RST writes a non-breaking space as `\ `, which must not be
/// counted as a column-shrinking break point).
fn measure_unbreakable(lines: &[String]) -> (usize, usize) {
    let mut natural = 0usize;
    let mut minword = 0usize;
    for line in lines {
        // Reserve the empty class field in container directives.
        natural =
            natural.max(display_width(line) + usize::from(line.trim_end() == ".. container::"));
        // Target directives cannot split across lines.
        if line.trim_start().starts_with(".. _") {
            minword = minword.max(display_width(line));
            continue;
        }
        let mut token = String::new();
        let mut prev = '\0';
        for ch in line.chars() {
            if ch.is_whitespace() && prev != '\\' {
                minword = minword.max(display_width(&token));
                token.clear();
            } else {
                token.push(ch);
            }
            prev = ch;
        }
        minword = minword.max(display_width(&token));
    }
    (natural, minword)
}

/// Lay one line of a simple-table row across the column fields. Each column is padded to its width,
/// at least one, except the last, which is left bare; the columns are joined by single spaces. A
/// spanning cell's content occupies its first column and the columns it covers contribute empty
/// fields.
fn lay_simple_line(
    col_lines: &[Vec<String>],
    widths: &[usize],
    columns: usize,
    line: usize,
) -> String {
    let mut parts: Vec<String> = Vec::with_capacity(columns);
    for col in 0..columns {
        let text = col_lines
            .get(col)
            .and_then(|cell| cell.get(line))
            .map_or("", String::as_str);
        if col + 1 == columns {
            parts.push(text.to_owned());
        } else {
            let width = widths.get(col).copied().unwrap_or(0);
            parts.push(pad_right(text, width.max(1)));
        }
    }
    parts.join(" ")
}

/// The `-` underline placed beneath a simple-table row that carries a column span: a dash run per
/// cell sized to the merged field it occupies, joined by single spaces.
fn colspan_underline(placements: &[(usize, usize)], widths: &[usize]) -> String {
    placements
        .iter()
        .map(|&(start, span)| {
            let merged =
                widths.iter().skip(start).take(span).sum::<usize>() + span.saturating_sub(1);
            "-".repeat(merged)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Pad `text` on the right with spaces to `width` display columns, leaving content wider than the
/// field untouched.
fn pad_right(text: &str, width: usize) -> String {
    let pad = width.saturating_sub(display_width(text));
    format!("{text}{}", " ".repeat(pad))
}
