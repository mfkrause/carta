//! Table rendering for the Typst writer.

use std::fmt::Write as _;

use carta_ast::{Alignment, Block, Cell, ColWidth, Inline, Table};
use carta_core::WrapMode;

use crate::common::display_width;

use super::escape::{TextStyle, trim_percent};
use super::inline::{escape_block_head, fill_cell, fill_inlines, fragments};
use super::{
    Fragment, Opening, bracketed, indent_continuation, keep_closing_space, label, spaced_blocks,
};

pub(super) fn render_table(
    table: &Table,
    width: usize,
    wrap: WrapMode,
    style: TextStyle,
) -> String {
    let columns = table_columns(table);
    let aligns = table_aligns(table);
    let mut grid = String::new();
    let _ = writeln!(grid, "    columns: {columns},");
    let _ = writeln!(grid, "    align: {aligns},");

    let head_rows = collect_rows(&table.head.rows);
    if !head_rows.is_empty() {
        let cells: Vec<&Cell> = head_rows.into_iter().flatten().collect();
        let _ = writeln!(
            grid,
            "    table.header({},),",
            render_row(&cells, "    table.header(", ",),", 6, width, wrap, style)
        );
        grid.push_str("    table.hline(),\n");
    }

    for body in &table.bodies {
        let head = collect_rows(&body.head);
        emit_rows(&mut grid, &head, width, wrap, style);
        if !head.is_empty() {
            grid.push_str("    table.hline(),\n");
        }
        emit_rows(&mut grid, &collect_rows(&body.body), width, wrap, style);
    }

    let foot_rows = collect_rows(&table.foot.rows);
    if !foot_rows.is_empty() {
        grid.push_str("    table.hline(),\n");
        let cells: Vec<&Cell> = foot_rows.into_iter().flatten().collect();
        let _ = writeln!(
            grid,
            "    table.footer({},),",
            render_row(&cells, "    table.footer(", ",),", 6, width, wrap, style)
        );
    }

    let mut out = format!("#figure(\n  align(center)[#table(\n{grid}  )]\n");
    if !table.caption.long.is_empty() {
        let _ = writeln!(
            out,
            "  , caption: {}",
            table_caption(&table.caption.long, width, wrap, style)
        );
    }
    out.push_str("  , kind: table\n  )");
    match label(&table.attr.id) {
        Some(rendered) => format!("{out}\n{rendered}"),
        None => out,
    }
}

/// Wraps a table caption in a content block, nesting continuation lines by two columns. The first
/// line starts after the `  , caption: [` prefix.
fn table_caption(content: &[Block], width: usize, wrap: WrapMode, style: TextStyle) -> String {
    let width = width.saturating_sub(2);
    let opening = Opening::Block {
        line_end: false,
        column: "  , caption: [".len() - 2,
    };
    if let [Block::Plain(inlines)] = content {
        let mut text = fill_inlines(inlines, width, wrap, style, opening);
        keep_closing_space(&mut text, content, wrap);
        bracketed(&text, "  ")
    } else {
        let mut text = spaced_blocks(content, width, wrap, style, opening);
        keep_closing_space(&mut text, content, wrap);
        bracketed(&text, "  ")
    }
}

fn emit_rows(
    grid: &mut String,
    rows: &[Vec<&Cell>],
    width: usize,
    wrap: WrapMode,
    style: TextStyle,
) {
    for row in rows {
        let _ = writeln!(
            grid,
            "    {},",
            render_row(row, "    ", ",", 4, width, wrap, style)
        );
    }
}

/// A cell's content laid out once, ahead of the two passes that consume it: the glue measurement of
/// the preceding cells and the cell's own emission.
enum CellBody {
    Empty,
    Inline {
        fragments: Vec<Fragment>,
        trailing_space: bool,
        paragraph: bool,
    },
    Blocks(String),
}

fn cell_body(cell: &Cell, width: usize, wrap: WrapMode, style: TextStyle) -> CellBody {
    match cell.content.as_slice() {
        [] => CellBody::Empty,
        [block @ (Block::Plain(inlines) | Block::Para(inlines))] => {
            let paragraph = matches!(block, Block::Para(_));
            let mut fragments = fragments(inlines, width, wrap, style);
            escape_block_head(&mut fragments, paragraph);
            CellBody::Inline {
                fragments,
                trailing_space: matches!(inlines.last(), Some(Inline::Space)),
                paragraph,
            }
        }
        other => {
            let body = spaced_blocks(
                other,
                width,
                wrap,
                style,
                Opening::Block {
                    line_end: false,
                    column: 0,
                },
            );
            if body.is_empty() {
                CellBody::Empty
            } else {
                CellBody::Blocks(body)
            }
        }
    }
}

/// Render a row's cells as a `, `-joined sequence. Each cell's content is laid out from the column
/// where its opening bracket falls (so a long cell wraps against the fill column), which depends on
/// the `prefix` that opens the row line and the widths of the cells before it.
fn render_row(
    row: &[&Cell],
    prefix: &str,
    suffix: &str,
    indent: usize,
    width: usize,
    wrap: WrapMode,
    style: TextStyle,
) -> String {
    let cells: Vec<(String, CellBody)> = row
        .iter()
        .map(|cell| (cell_prefix(cell), cell_body(cell, width, wrap, style)))
        .collect();
    let glues = trailing_glue_widths(&cells, suffix);

    let mut out = String::new();
    let mut column = display_width(prefix);
    for (index, ((cell_prefix, body), glue)) in cells.iter().zip(&glues).enumerate() {
        if index > 0 {
            out.push_str(", ");
            column += 2;
        }
        let bracket_column = column + display_width(cell_prefix);
        let rendered = format!(
            "{cell_prefix}{}",
            render_cell_body(body, bracket_column, indent, width, wrap, *glue)
        );
        match rendered.rfind('\n') {
            Some(position) => column = display_width(&rendered[position + 1..]),
            None => column += display_width(&rendered),
        }
        out.push_str(&rendered);
    }
    out
}

/// The non-breaking text glued after each cell's inline content: the cell's closing bracket, then for
/// each following cell its separator, prefix, opening bracket, and leading run, until a content break
/// point (a space or line break) is reached. After the last cell the row's `suffix` closes the run. A
/// cell's last word and this run share a physical line, so the run's width enters that word's wrap
/// decision. Accumulated back to front, so each cell contributes to its predecessors' glue once.
fn trailing_glue_widths(cells: &[(String, CellBody)], suffix: &str) -> Vec<usize> {
    let mut widths = Vec::with_capacity(cells.len());
    let mut glue = 1 + display_width(suffix);
    for (prefix, body) in cells.iter().rev() {
        widths.push(glue);
        let (run, breaks) = leading_run(body);
        glue = 4 + display_width(prefix) + run + if breaks { 0 } else { glue };
    }
    widths.reverse();
    widths
}

/// A cell's leading content run: the width up to its first break point and whether one exists. Inline
/// content runs to its first space or line break; block content runs to the end of its first physical
/// line. When no break exists the run glues onward into the following cell.
fn leading_run(body: &CellBody) -> (usize, bool) {
    match body {
        CellBody::Empty => (0, false),
        CellBody::Inline {
            fragments,
            paragraph,
            ..
        } => {
            let mut run = 0;
            for fragment in fragments {
                match fragment {
                    Fragment::Marker(text) | Fragment::Atom(text) => run += display_width(text),
                    Fragment::Space | Fragment::Soft { .. } => return (run, true),
                }
            }
            (run, *paragraph)
        }
        CellBody::Blocks(body) => {
            let first_line = body.split('\n').next().unwrap_or("");
            (display_width(first_line), body.contains('\n'))
        }
    }
}

/// The `table.cell(..)` wrapper opening a cell with its own alignment or a span, or empty for a
/// plain one. The arguments run alignment, row span, column span.
fn cell_prefix(cell: &Cell) -> String {
    let mut arguments = Vec::new();
    if !matches!(cell.align, Alignment::AlignDefault) {
        arguments.push(format!("align: {}", alignment(&cell.align)));
    }
    if cell.row_span != 1 {
        arguments.push(format!("rowspan: {}", cell.row_span));
    }
    if cell.col_span != 1 {
        arguments.push(format!("colspan: {}", cell.col_span));
    }
    if arguments.is_empty() {
        String::new()
    } else {
        format!("table.cell({})", arguments.join(", "))
    }
}

fn collect_rows(rows: &[carta_ast::Row]) -> Vec<Vec<&Cell>> {
    rows.iter().map(|row| row.cells.iter().collect()).collect()
}

/// The `columns:` argument: a bare count when every column takes the default width, or a tuple of
/// percentages when any column carries an explicit fractional width.
fn table_columns(table: &Table) -> String {
    let has_explicit = table
        .col_specs
        .iter()
        .any(|spec| matches!(spec.width, ColWidth::ColWidth(_)));
    if has_explicit {
        let widths: Vec<String> = table
            .col_specs
            .iter()
            .map(|spec| match spec.width {
                ColWidth::ColWidth(fraction) => format!("{}%", trim_percent(fraction * 100.0)),
                ColWidth::ColWidthDefault => "auto".to_owned(),
            })
            .collect();
        format!("({})", widths.join(", "))
    } else {
        table.col_specs.len().to_string()
    }
}

fn table_aligns(table: &Table) -> String {
    let mut out = String::from("(");
    for spec in &table.col_specs {
        out.push_str(alignment(&spec.align));
        out.push(',');
    }
    out.push(')');
    out
}

fn alignment(value: &Alignment) -> &'static str {
    match value {
        Alignment::AlignLeft => "left",
        Alignment::AlignRight => "right",
        Alignment::AlignCenter => "center",
        Alignment::AlignDefault => "auto",
    }
}

/// Render a cell's content within `[..]`. A single block of inline content fills against the column
/// where its opening bracket sits; richer content is laid out as an indented block. Wrapped lines sit
/// `indent` columns in.
fn render_cell_body(
    body: &CellBody,
    bracket_column: usize,
    indent: usize,
    width: usize,
    wrap: WrapMode,
    glue: usize,
) -> String {
    let pad = " ".repeat(indent);
    match body {
        CellBody::Empty => "[]".to_owned(),
        CellBody::Inline {
            fragments,
            trailing_space,
            paragraph,
        } => {
            let glue = if *paragraph { 0 } else { glue };
            let filled = fill_cell(fragments, bracket_column + 1, indent, width, wrap, glue);
            let filled = indent_continuation(&filled, &pad);
            if *paragraph {
                return format!("[{filled}\n\n{pad}]");
            }
            let closing = if *trailing_space { " ]" } else { "]" };
            format!("[{filled}{closing}")
        }
        CellBody::Blocks(body) => bracketed(body, &pad),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paragraph_cells_keep_their_closing_break() {
        for (content, expected) in [
            (Block::Plain(vec![Inline::Str("cell".into())]), "[cell]"),
            (Block::Para(Vec::new()), "[\n\n    ]"),
            (
                Block::Para(vec![Inline::Str("cell".into())]),
                "[cell\n\n    ]",
            ),
        ] {
            let cell = Cell {
                attr: carta_ast::Attr::default(),
                align: Alignment::AlignDefault,
                row_span: 1,
                col_span: 1,
                content: vec![content],
            };
            let body = cell_body(&cell, 72, WrapMode::Auto, TextStyle::default());
            assert_eq!(
                render_cell_body(&body, 4, 4, 72, WrapMode::Auto, 0),
                expected
            );
        }
    }
}
