//! Text-grid table layout for the plain and markdown-family writers: form selection, the simple,
//! multiline, and grid layouts over a writer's [`TableHost`] hooks, cell padding, row assembly, and
//! piece measurement. The whole module is gated to those writers at its `mod` declaration.

use std::collections::BTreeMap;

use super::{
    NotesHost, Piece, body_rows, caption_inlines, continued_width, display_width, fill, fill_lines,
    fill_offset, head_rows, indent_block,
};
use crate::grid;
use carta_ast::{Alignment, Attr, Block, Cell, ColWidth, Inline, Row, Table};
use carta_core::{WrapMode, budget};

/// Width used to render a grid cell when measuring its natural extent, before column widths are
/// fixed: large enough that no reflow occurs.
const MEASURE_WIDTH: usize = 100_000;

/// Grid column measurements, natural and longest-word widths, keyed by the table's address, the
/// note count, and [`TableHost::measurement_variant`].
pub(crate) type TableMeasurements = BTreeMap<(usize, usize, bool), [Vec<usize>; 2]>;

/// The writer-specific rendering that [`layout_table`] calls back into.
pub(crate) trait TableHost: NotesHost {
    /// Whether a simple-form cell drops one edge space at each end of its text while its column
    /// still reserves their width.
    const TRIMS_SIMPLE_CELL_EDGES: bool;

    /// The document's fill column.
    fn fill_width(&self) -> usize;

    /// The document's wrap mode.
    fn wrap_mode(&self) -> WrapMode;

    /// The pieces of a simple or multiline cell's inlines.
    fn cell_pieces(&mut self, inlines: &[Inline]) -> Vec<Piece>;

    /// The pieces of a caption's inlines.
    fn caption_pieces(&mut self, inlines: &[Inline]) -> Vec<Piece>;

    /// Render a grid cell's blocks to lines at `width`, no lines for empty output.
    fn cell_lines(&mut self, content: &[Block], width: usize) -> Vec<String>;

    /// A table's attributes as the caption's trailing `{#id .class key="value"}` suffix, or `None`
    /// when the table carries no attributes.
    fn attribute_suffix(&self, attr: &Attr) -> Option<String>;

    /// The cache of grid column measurements.
    fn measurements(&mut self) -> &mut TableMeasurements;

    /// Rendering state, besides the note count, that changes the measured cell widths.
    fn measurement_variant(&self) -> bool;
}

/// Lay out a table in the form [`table_form`] picks, followed by its caption.
///
/// Every form pads its cells out to their column width, so a table nested in a cell is paid for
/// once per line of the enclosing table. The rendering is charged against the write's output
/// ceiling and abandoned once that ceiling is passed, both before the rows are rendered and once
/// they are in hand.
pub(crate) fn layout_table<H: TableHost>(host: &mut H, table: &Table, width: usize) -> String {
    if budget::exhausted() {
        return String::new();
    }
    if table.col_specs.is_empty() {
        // With no columns only the blank line after the table, or its caption, remains.
        return table_caption(host, table, TableForm::Simple, width)
            .unwrap_or_else(|| "\n".to_owned());
    }
    let fill_width = host.fill_width();
    // Bound fractional widths by the fill column even during unconstrained measurement.
    let width = width.min(fill_width);
    let form = table_form(table);
    let body = match form {
        TableForm::Simple => simple_table(host, table),
        TableForm::Multiline => multiline_table(host, table, fill_width),
        TableForm::Grid => grid_table(host, table, fill_width),
    };
    if budget::exhausted() {
        return String::new();
    }
    let rendered = match table_caption(host, table, form, width) {
        Some(caption) if body.is_empty() => caption,
        Some(caption) => format!("{body}\n\n{caption}"),
        None => body,
    };
    budget::charge(rendered.len());
    rendered
}

/// A simple-form cell: its non-blank lines, with edge spaces dropped and inner runs collapsed, and
/// the width its column reserves, which still counts every space.
#[derive(Debug, Clone, Default)]
struct SimpleCell {
    lines: Vec<String>,
    width: usize,
}

/// A simple table: one line per cell, the column width sized to the widest cell plus two. A
/// non-empty header is underlined with a per-column dash rule; a headerless table is fenced by
/// dash rules above and below. Indented two columns.
fn simple_table<H: TableHost>(host: &mut H, table: &Table) -> String {
    let columns = table.col_specs.len();
    let aligns: Vec<&Alignment> = table.col_specs.iter().map(|spec| &spec.align).collect();
    let header: Vec<Vec<SimpleCell>> = head_rows(table)
        .iter()
        .map(|row| simple_row(host, row, columns))
        .collect();
    let body: Vec<Vec<SimpleCell>> = body_rows(table)
        .iter()
        .map(|row| simple_row(host, row, columns))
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

/// Render a row's cells, one per column, padding a short row with empty cells. A cell is one line,
/// or one line per source line when soft breaks are preserved.
fn simple_row<H: TableHost>(host: &mut H, row: &Row, columns: usize) -> Vec<SimpleCell> {
    let mut out = vec![SimpleCell::default(); columns];
    for (index, cell) in row.cells.iter().enumerate() {
        if let Some(slot) = out.get_mut(index) {
            let (inlines, reserved) = if H::TRIMS_SIMPLE_CELL_EDGES {
                (trimmed_cell_inlines(cell), boundary_space_count(cell))
            } else {
                (cell_inlines(cell), 0)
            };
            let pieces = host.cell_pieces(inlines);
            let (lines, width) = simple_cell_lines(&pieces, host.wrap_mode() == WrapMode::Preserve);
            *slot = SimpleCell {
                lines,
                width: width + reserved,
            };
        }
    }
    out
}

/// A multiline table: cells wrap within their column and rows are separated by blank lines.
/// Column widths come from explicit fractional specs (floored at the widest unbreakable word) or,
/// lacking those, from the natural content width. Indented two columns.
fn multiline_table<H: TableHost>(host: &mut H, table: &Table, width: usize) -> String {
    let columns = table.col_specs.len();
    let aligns: Vec<&Alignment> = table.col_specs.iter().map(|spec| &spec.align).collect();
    let header: Vec<Vec<Vec<Piece>>> = head_rows(table)
        .iter()
        .map(|row| row_pieces(host, row, columns))
        .collect();
    let body: Vec<Vec<Vec<Piece>>> = body_rows(table)
        .iter()
        .map(|row| row_pieces(host, row, columns))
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

/// Render a row's cells to inline pieces, one entry per column, padding a short row with empty
/// cells. Building the pieces once records any footnotes a single time.
fn row_pieces<H: TableHost>(host: &mut H, row: &Row, columns: usize) -> Vec<Vec<Piece>> {
    let mut out: Vec<Vec<Piece>> = (0..columns).map(|_| Vec::new()).collect();
    for (index, cell) in row.cells.iter().enumerate() {
        if let Some(slot) = out.get_mut(index) {
            *slot = host.cell_pieces(cell_inlines(cell));
        }
    }
    out
}

/// A grid table: bordered cells that carry spans, block-level content, or a footer. Column widths
/// come from explicit fractional specs or a content-proportional fit; the engine in [`grid`] draws
/// the borders. Not indented.
fn grid_table<H: TableHost>(host: &mut H, table: &Table, width: usize) -> String {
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
    let key = (
        std::ptr::from_ref(table) as usize,
        host.notes().len(),
        host.measurement_variant(),
    );
    let [natural, minword] = if let Some(measured) = host.measurements().get(&key) {
        measured.clone()
    } else {
        let mut natural = vec![0usize; columns];
        let mut minword = vec![0usize; columns];
        let snapshot = host.notes().len();
        budget::refunded(|| {
            for (rows, layout) in [
                (&head, &head_layout),
                (&body, &body_layout),
                (&foot, &foot_layout),
            ] {
                measure_grid(host, rows, layout, &mut natural, &mut minword);
            }
        });
        host.notes().truncate(snapshot);
        let measured = [natural, minword];
        host.measurements().insert(key, measured.clone());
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
        host.wrap_mode(),
    );
    let col_widths: Vec<usize> = content
        .iter()
        .map(|content_width| content_width + 2)
        .collect();
    let mut cell_lines = |content: &[Block], width| host.cell_lines(content, width);
    let head_grid = grid::section_rows(&head, &head_layout, &content, &mut cell_lines);
    let body_grid = grid::section_rows(&body, &body_layout, &content, &mut cell_lines);
    let foot_grid = grid::section_rows(&foot, &foot_layout, &content, &mut cell_lines);

    grid::render(&grid::GridTable {
        col_widths,
        aligns: Some(aligns.as_slice()),
        head: head_grid,
        body: body_grid,
        foot: foot_grid,
    })
}

/// Accumulate the natural and longest-word widths of every placed cell into the per-column maxima,
/// rendering each cell at an unconstrained width and sharing a spanning cell's widths among its
/// columns.
fn measure_grid<H: TableHost>(
    host: &mut H,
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
            let lines = host.cell_lines(&cell.content, MEASURE_WIDTH);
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

/// The caption block, prefixed `: ` and indented to match the table form (two columns for simple
/// and multiline tables, none for grids). A non-empty caption carries any table attributes as a
/// trailing `{#id .class key="value"}` suffix.
fn table_caption<H: TableHost>(
    host: &mut H,
    table: &Table,
    form: TableForm,
    width: usize,
) -> Option<String> {
    let base = if matches!(form, TableForm::Grid) {
        0
    } else {
        2
    };
    let inlines = caption_inlines(&table.caption.long);
    if inlines.is_empty() {
        return None;
    }
    let mut pieces = host.caption_pieces(&inlines);
    if let Some(suffix) = host.attribute_suffix(&table.attr) {
        push_caption_suffix(&mut pieces, suffix);
    }
    let body = fill_offset(&pieces, width.saturating_sub(base), 2, host.wrap_mode());
    let first = format!("{}: ", " ".repeat(base));
    let rest = " ".repeat(base);
    Some(indent_block(&body, &first, &rest))
}

/// The layout a text-grid table takes: the compact space-aligned simple form, the reflowing
/// multiline form, or the bordered grid form.
#[derive(Clone, Copy)]
enum TableForm {
    Simple,
    Multiline,
    Grid,
}

/// Lay out a table that opens a container's content (`opening`) against the container's prefix.
/// Its opening border goes directly after the prefix, or a table with a header row starts on the
/// line below it, even a simple table whose header lines are all empty.
#[cfg(any(feature = "plain", feature = "markdown", feature = "gfm"))]
pub(crate) fn offset_quoted_table(opening: Option<&Block>, body: String) -> String {
    let Some(Block::Table(table)) = opening else {
        return body;
    };
    let Some(unindented) = body.strip_prefix("  ") else {
        return body;
    };
    let headed_simple =
        matches!(table_form(table), TableForm::Simple) && !head_rows(table).is_empty();
    if !headed_simple
        && unindented
            .lines()
            .next()
            .is_some_and(|line| !line.is_empty() && line.chars().all(|ch| matches!(ch, '-' | ' ')))
    {
        unindented.to_owned()
    } else {
        format!("\n{body}")
    }
}

/// Choose the rendering form for a table. Spans, block-level cell content, or a footer demand a
/// grid; an explicit column width or a forced break within a cell demands the multiline form;
/// otherwise the compact simple form suffices.
fn table_form(table: &Table) -> TableForm {
    let rows: Vec<&Row> = table
        .head
        .rows
        .iter()
        .chain(body_rows(table))
        .chain(table.foot.rows.iter())
        .collect();
    let has_span = rows.iter().any(|row| {
        row.cells
            .iter()
            .any(|cell| cell.row_span > 1 || cell.col_span > 1)
    });
    let has_complex = rows
        .iter()
        .any(|row| row.cells.iter().any(|cell| !is_simple_cell(cell)));
    let has_foot = !table.foot.rows.is_empty();
    if has_span || has_complex || has_foot {
        return TableForm::Grid;
    }
    let has_explicit = table
        .col_specs
        .iter()
        .any(|spec| matches!(spec.width, ColWidth::ColWidth(fraction) if fraction > 0.0));
    let has_break = rows.iter().any(|row| row.cells.iter().any(cell_has_break));
    if !has_explicit && !has_break {
        return TableForm::Simple;
    }
    // Multiline cells are separated by blank lines, which a paragraph in a cell would be read as.
    let has_paragraph = rows
        .iter()
        .any(|row| row.cells.iter().any(cell_is_paragraph));
    if has_paragraph {
        TableForm::Grid
    } else {
        TableForm::Multiline
    }
}

/// Whether the cell holds a paragraph rather than the bare inline run the multiline form needs.
fn cell_is_paragraph(cell: &Cell) -> bool {
    matches!(cell.content.as_slice(), [Block::Para(_)])
}

/// A cell that holds at most one paragraph of inline content, the precondition for the simple and
/// multiline forms.
pub(crate) fn is_simple_cell(cell: &Cell) -> bool {
    matches!(
        cell.content.as_slice(),
        [] | [Block::Plain(_) | Block::Para(_)]
    )
}

/// The inline content of a simple cell, or an empty slice for anything richer.
pub(crate) fn cell_inlines(cell: &Cell) -> &[Inline] {
    match cell.content.first() {
        Some(Block::Plain(inlines) | Block::Para(inlines)) => inlines,
        _ => &[],
    }
}

/// A simple cell's inline content with a single leading and/or trailing `Inline::Space` removed,
/// the boundary spaces a table cell does not render. Interior spacing is untouched. Non-simple
/// cells yield an empty slice, as with [`cell_inlines`]. Width and layout math must keep using
/// [`cell_inlines`]; this variant is for render sites only.
fn trimmed_cell_inlines(cell: &Cell) -> &[Inline] {
    let mut inlines = cell_inlines(cell);
    if let [Inline::Space, rest @ ..] = inlines {
        inlines = rest;
    }
    if let [rest @ .., Inline::Space] = inlines {
        inlines = rest;
    }
    inlines
}

/// How many boundary spaces [`trimmed_cell_inlines`] removes from a cell: the width its column
/// still reserves for them even though they are not rendered.
fn boundary_space_count(cell: &Cell) -> usize {
    cell_inlines(cell).len() - trimmed_cell_inlines(cell).len()
}

/// Whether a simple cell contains a forced line break, which forces the multiline form.
fn cell_has_break(cell: &Cell) -> bool {
    is_simple_cell(cell) && super::has_line_break_outside_images(cell_inlines(cell))
}

/// A row of column underlines: a run of dashes per column width, joined by single spaces.
fn dash_rule(field: &[usize]) -> String {
    field
        .iter()
        .map(|width| "-".repeat(*width))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Pad `text`, laid out from the start of its line, to `width`, placing the slack according to the
/// column's alignment.
fn pad_align(text: &str, width: usize, align: &Alignment) -> String {
    pad_slack(text, width.saturating_sub(display_width(text)), align)
}

/// Pad `text`, laid out after content already on its line, to `width`.
#[cfg_attr(
    not(any(feature = "gfm", feature = "markdown")),
    allow(dead_code, reason = "used by the pipe-table writers")
)]
pub(crate) fn pad_align_continued(text: &str, width: usize, align: &Alignment) -> String {
    pad_slack(text, width.saturating_sub(continued_width(text)), align)
}

/// Spread `pad` columns of slack around `text` according to the column's alignment.
fn pad_slack(text: &str, pad: usize, align: &Alignment) -> String {
    match align {
        Alignment::AlignRight => format!("{}{text}", " ".repeat(pad)),
        Alignment::AlignCenter => {
            let left = pad / 2;
            format!("{}{text}{}", " ".repeat(left), " ".repeat(pad - left))
        }
        Alignment::AlignLeft | Alignment::AlignDefault => format!("{text}{}", " ".repeat(pad)),
    }
}

/// Lay a row of already-rendered cells across the column fields, stacking multi-line cells. The
/// last column takes no padding after its text, and none at all where its line is empty. A row
/// whose every line comes out empty (a lone empty cell) yields no lines at all, so it leaves no
/// blank line in the table.
fn lay_row(cells: &[Vec<String>], field: &[usize], aligns: &[&Alignment]) -> Vec<String> {
    let height = cells.iter().map(Vec::len).max().unwrap_or(1).max(1);
    let last = cells.len().saturating_sub(1);
    let lines: Vec<String> = (0..height)
        .map(|line| {
            let mut parts: Vec<String> = Vec::with_capacity(cells.len());
            for (index, cell) in cells.iter().enumerate() {
                let text = cell.get(line).map_or("", String::as_str);
                let width = field.get(index).copied().unwrap_or(0);
                let align = aligns
                    .get(index)
                    .copied()
                    .unwrap_or(&Alignment::AlignDefault);
                if index < last {
                    parts.push(pad_align(text, width, align));
                } else if !text.is_empty() {
                    let pad = width.saturating_sub(display_width(text));
                    let lead = match align {
                        Alignment::AlignRight => pad,
                        Alignment::AlignCenter => pad / 2,
                        Alignment::AlignLeft | Alignment::AlignDefault => 0,
                    };
                    parts.push(format!("{}{text}", " ".repeat(lead)));
                } else {
                    parts.push(String::new());
                }
            }
            parts.join(" ")
        })
        .collect();
    if lines.iter().all(String::is_empty) {
        Vec::new()
    } else {
        lines
    }
}

/// Reflow a row's inline pieces to fill each column, returning the wrapped lines per cell.
fn filled_cells(row: &[Vec<Piece>], field: &[usize]) -> Vec<Vec<String>> {
    row.iter()
        .enumerate()
        .map(|(index, pieces)| {
            let width = field.get(index).copied().unwrap_or(0);
            // Cell widths constrain layout regardless of the document wrap option.
            fill_lines(pieces, width)
        })
        .collect()
}

/// Append the body rows of a multiline table, separating rows with a blank line. A lone row, or
/// no row at all, still gets a trailing blank to keep the rules apart. A row that lays out to no
/// lines leaves only its separator, and adjacent separators merge into one blank line.
fn extend_multiline_body(
    lines: &mut Vec<String>,
    body: &[Vec<Vec<Piece>>],
    field: &[usize],
    aligns: &[&Alignment],
) {
    let count = body.len();
    if count == 0 {
        lines.push(String::new());
    }
    for (index, row) in body.iter().enumerate() {
        lines.extend(lay_row(&filled_cells(row, field), field, aligns));
        let last = index + 1 == count;
        if (!last || count == 1) && lines.last().is_none_or(|line| !line.is_empty()) {
            lines.push(String::new());
        }
    }
}

/// Indent every non-empty line by `indent` columns, leaving blank lines empty.
fn indent_lines(lines: &[String], indent: usize) -> String {
    let prefix = " ".repeat(indent);
    lines
        .iter()
        .map(|line| {
            if line.is_empty() {
                String::new()
            } else {
                format!("{prefix}{line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The natural (unwrapped) width and longest-word width of a sequence of inline pieces.
fn measure_pieces(pieces: &[Piece]) -> (usize, usize) {
    let mut natural = 0usize;
    let mut line = 0usize;
    let mut word = 0usize;
    let mut minword = 0usize;
    for piece in pieces {
        match piece {
            Piece::Text(text) => {
                let width = display_width(text);
                line += width;
                word += width;
            }
            Piece::Space | Piece::Soft => {
                line += 1;
                minword = minword.max(word);
                word = 0;
            }
            Piece::LineStart(_) => {}
            Piece::Hard => {
                natural = natural.max(line);
                minword = minword.max(word);
                line = 0;
                word = 0;
            }
        }
    }
    (natural.max(line), minword.max(word))
}

/// Lay out a simple-form cell: its non-blank lines (one, or one per soft break when
/// `preserve_softs`) with edge spaces dropped and inner space runs collapsed, and the width its
/// column reserves, which still counts every space.
fn simple_cell_lines(pieces: &[Piece], preserve_softs: bool) -> (Vec<String>, usize) {
    let mut lines = Vec::new();
    let mut width = 0;
    for line in pieces.split(|piece| preserve_softs && matches!(piece, Piece::Soft)) {
        width = width.max(measure_pieces(line).0);
        let text = fill(line, usize::MAX, WrapMode::None);
        if !text.is_empty() {
            lines.push(text);
        }
    }
    (lines, width)
}

/// Whether any piece carries non-empty text.
#[cfg_attr(not(any(feature = "gfm", feature = "markdown")), allow(dead_code))]
pub(crate) fn pieces_nonempty(pieces: &[Piece]) -> bool {
    pieces
        .iter()
        .any(|piece| matches!(piece, Piece::Text(text) if !text.is_empty()))
}

/// Append a table's attribute suffix to its caption pieces, set off by a space unless the caption
/// lays out as nothing at all (only empty texts), which leaves no word for the space to follow.
pub(crate) fn push_caption_suffix(pieces: &mut Vec<Piece>, suffix: String) {
    if pieces
        .iter()
        .any(|piece| !matches!(piece, Piece::Text(text) if text.is_empty()))
    {
        pieces.push(Piece::Space);
    }
    pieces.push(Piece::text(suffix));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caption_suffix_space_needs_content_that_lays_out() {
        let suffixed = |mut pieces: Vec<Piece>| {
            push_caption_suffix(&mut pieces, "{#a}".to_owned());
            pieces
                .iter()
                .filter(|piece| matches!(piece, Piece::Space))
                .count()
        };
        assert_eq!(suffixed(vec![Piece::text(""), Piece::text("")]), 0);
        assert_eq!(suffixed(vec![Piece::Space]), 2);
        assert_eq!(suffixed(vec![Piece::text("x")]), 1);
    }
}
