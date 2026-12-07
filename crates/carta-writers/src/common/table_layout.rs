//! Text-grid table layout for the plain and markdown-family writers: form selection, cell padding,
//! row assembly, and piece measurement. The whole module is gated to those writers at its `mod`
//! declaration, so within its feature family every item is referenced.

use super::{Piece, body_rows, continued_width, display_width, fill, fill_lines, head_rows};
use carta_ast::{Alignment, Block, Cell, ColWidth, Inline, Row, Table};
use carta_core::WrapMode;

/// Width used to render a grid cell when measuring its natural extent, before column widths are
/// fixed: large enough that no reflow occurs.
pub(crate) const MEASURE_WIDTH: usize = 100_000;

/// The layout a text-grid table takes: the compact space-aligned simple form, the reflowing
/// multiline form, or the bordered grid form.
#[derive(Clone, Copy)]
pub(crate) enum TableForm {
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
pub(crate) fn table_form(table: &Table) -> TableForm {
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
#[cfg_attr(not(any(feature = "gfm", feature = "markdown")), allow(dead_code))]
pub(crate) fn trimmed_cell_inlines(cell: &Cell) -> &[Inline] {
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
#[cfg_attr(not(any(feature = "gfm", feature = "markdown")), allow(dead_code))]
pub(crate) fn boundary_space_count(cell: &Cell) -> usize {
    cell_inlines(cell).len() - trimmed_cell_inlines(cell).len()
}

/// Whether a simple cell contains a forced line break, which forces the multiline form.
pub(crate) fn cell_has_break(cell: &Cell) -> bool {
    is_simple_cell(cell) && super::has_line_break_outside_images(cell_inlines(cell))
}

/// A row of column underlines: a run of dashes per column width, joined by single spaces.
pub(crate) fn dash_rule(field: &[usize]) -> String {
    field
        .iter()
        .map(|width| "-".repeat(*width))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Pad `text`, laid out from the start of its line, to `width`, placing the slack according to the
/// column's alignment.
pub(crate) fn pad_align(text: &str, width: usize, align: &Alignment) -> String {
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
pub(crate) fn lay_row(
    cells: &[Vec<String>],
    field: &[usize],
    aligns: &[&Alignment],
) -> Vec<String> {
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
pub(crate) fn filled_cells(row: &[Vec<Piece>], field: &[usize]) -> Vec<Vec<String>> {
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
pub(crate) fn extend_multiline_body(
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
pub(crate) fn indent_lines(lines: &[String], indent: usize) -> String {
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
pub(crate) fn measure_pieces(pieces: &[Piece]) -> (usize, usize) {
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
pub(crate) fn simple_cell_lines(pieces: &[Piece], preserve_softs: bool) -> (Vec<String>, usize) {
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
