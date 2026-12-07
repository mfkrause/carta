//! The row-span grid model and cell/row accessors shared by the table-rendering writers. The grid
//! model and the row accessors serve two disjoint sets of writers.

use std::borrow::Cow;

use carta_ast::{Alignment, Attr, Block, Cell, Inline, Row, Table};

/// The table with each row group laid out to exactly the column count: a cell's column span is
/// clipped to the free columns it starts on and its row span to the rows left in its group (both
/// raised to at least one), cells that find no free column are dropped, and a row that runs short
/// is filled out with empty cells. A group is the head, a body's head rows, a body's rows, or the
/// foot. A table that already fits is borrowed.
#[cfg_attr(
    not(any(
        feature = "docx",
        feature = "dokuwiki",
        feature = "html",
        feature = "jira",
        feature = "latex",
        feature = "man",
        feature = "mediawiki",
        feature = "odt",
        feature = "org",
        feature = "rtf"
    )),
    allow(dead_code)
)]
pub(crate) fn normalized_table(table: &Table) -> Cow<'_, Table> {
    let columns = table.col_specs.len();
    let groups = std::iter::once(table.head.rows.as_slice())
        .chain(
            table
                .bodies
                .iter()
                .flat_map(|body| [body.head.as_slice(), body.body.as_slice()]),
        )
        .chain(std::iter::once(table.foot.rows.as_slice()));
    let mut changed = false;
    for rows in groups {
        changed |= laid_out_rows(rows, columns).is_some();
    }
    if !changed {
        return Cow::Borrowed(table);
    }
    let mut table = table.clone();
    let groups = std::iter::once(&mut table.head.rows)
        .chain(
            table
                .bodies
                .iter_mut()
                .flat_map(|body| [&mut body.head, &mut body.body]),
        )
        .chain(std::iter::once(&mut table.foot.rows));
    for rows in groups {
        if let Some(laid_out) = laid_out_rows(rows, columns) {
            *rows = laid_out;
        }
    }
    Cow::Owned(table)
}

/// One row group laid out as [`normalized_table`] describes, or `None` when it already fits.
fn laid_out_rows(rows: &[Row], columns: usize) -> Option<Vec<Row>> {
    let mut pending = vec![0_i64; columns];
    let mut laid_out = Vec::with_capacity(rows.len());
    let mut changed = false;
    for (index, row) in rows.iter().enumerate() {
        let rows_left = i64::try_from(rows.len() - index).unwrap_or(i64::MAX);
        let mut cells = row.cells.iter();
        let mut placed = Vec::with_capacity(row.cells.len());
        let mut column = 0;
        while column < columns {
            if pending.get(column).is_some_and(|rows| *rows > 0) {
                column += 1;
                continue;
            }
            let free = pending
                .get(column..)
                .unwrap_or_default()
                .iter()
                .take_while(|rows| **rows == 0)
                .count();
            let free = i64::try_from(free).unwrap_or(i64::MAX);
            let (cell, row_span, col_span) = if let Some(cell) = cells.next() {
                let row_span = cell.row_span.clamp(1, rows_left);
                let col_span = cell.col_span.clamp(1, free);
                changed |= row_span != cell.row_span || col_span != cell.col_span;
                (Some(cell), row_span, col_span)
            } else {
                changed = true;
                (None, 1, 1)
            };
            let width = usize::try_from(col_span).unwrap_or(1);
            for rows in pending.iter_mut().skip(column).take(width) {
                *rows = row_span;
            }
            column += width;
            placed.push((cell, row_span, col_span));
        }
        changed |= cells.next().is_some();
        for rows in &mut pending {
            *rows = rows.saturating_sub(1).max(0);
        }
        laid_out.push((row, placed));
    }
    changed.then(|| {
        laid_out
            .into_iter()
            .map(|(row, placed)| Row {
                attr: row.attr.clone(),
                cells: placed
                    .into_iter()
                    .map(|(cell, row_span, col_span)| match cell {
                        Some(cell) => Cell {
                            row_span,
                            col_span,
                            ..cell.clone()
                        },
                        None => Cell {
                            attr: Attr::default(),
                            align: Alignment::AlignDefault,
                            row_span: 1,
                            col_span: 1,
                            content: Vec::new(),
                        },
                    })
                    .collect(),
            })
            .collect()
    })
}

/// One column slot of a laid-out row: the start of a cell, or a column covered by a column or row
/// span (or a column the row's cells never reached). A consumer renders a covered slot as its own
/// filler placeholder.
#[cfg_attr(
    not(any(
        feature = "asciidoc",
        feature = "commonmark",
        feature = "dokuwiki",
        feature = "gfm",
        feature = "html",
        feature = "jira",
        feature = "man",
        feature = "markdown",
        feature = "mediawiki",
        feature = "rtf"
    )),
    allow(dead_code)
)]
pub(crate) enum GridSlot<'cell> {
    Cell(usize, &'cell carta_ast::Cell),
    Covered,
}

/// Resolves each table cell's true starting column within one row group, accounting for cells from
/// earlier rows that still cover columns through their row span. Create one tracker per group of
/// rows a span can extend over (a table head, a body's own head rows, a body's rows, a foot).
#[cfg_attr(
    not(any(
        feature = "asciidoc",
        feature = "commonmark",
        feature = "dokuwiki",
        feature = "gfm",
        feature = "html",
        feature = "jira",
        feature = "man",
        feature = "markdown",
        feature = "mediawiki",
        feature = "rtf"
    )),
    allow(dead_code)
)]
#[derive(Debug)]
pub(crate) struct RowSpanGrid {
    /// The table's declared column count; a cell's column span cannot cover columns past it.
    columns: usize,
    /// Per column, how many upcoming rows a span opened in an earlier row still covers.
    pending: Vec<i64>,
}

#[cfg_attr(
    not(any(
        feature = "asciidoc",
        feature = "commonmark",
        feature = "dokuwiki",
        feature = "gfm",
        feature = "html",
        feature = "jira",
        feature = "man",
        feature = "markdown",
        feature = "mediawiki",
        feature = "rtf"
    )),
    allow(dead_code)
)]
impl RowSpanGrid {
    pub(crate) fn new(columns: usize) -> Self {
        Self {
            columns,
            pending: vec![0; columns],
        }
    }

    /// Place one row's cells: each cell lands on the first column not covered from above and
    /// occupies its column span, and its row span is recorded for the rows that follow. Returns
    /// each cell paired with its starting column.
    #[cfg_attr(
        not(any(
            feature = "asciidoc",
            feature = "commonmark",
            feature = "gfm",
            feature = "html",
            feature = "markdown",
            feature = "mediawiki"
        )),
        allow(dead_code)
    )]
    pub(crate) fn place<'cells>(
        &mut self,
        cells: &'cells [carta_ast::Cell],
    ) -> Vec<(usize, &'cells carta_ast::Cell)> {
        self.place_slots(cells)
            .into_iter()
            .filter_map(|slot| match slot {
                GridSlot::Cell(column, cell) => Some((column, cell)),
                GridSlot::Covered => None,
            })
            .collect()
    }

    /// Place one row's cells, surfacing every column slot in order: a cell at its starting column,
    /// or a covered placeholder for a column held by a column span, a row span opened above, or the
    /// trailing columns a row span still holds past the row's own cells. Columns the row never
    /// reached (no span covers them) are not emitted; a consumer that lays out a fixed column count
    /// pads those itself.
    pub(crate) fn place_slots<'cells>(
        &mut self,
        cells: &'cells [carta_ast::Cell],
    ) -> Vec<GridSlot<'cells>> {
        let covered: Vec<usize> = self
            .pending
            .iter()
            .enumerate()
            .filter(|(_, rows)| **rows > 0)
            .map(|(column, _)| column)
            .collect();
        let mut slots: Vec<GridSlot<'cells>> = Vec::with_capacity(cells.len());
        let mut column = 0_usize;
        for cell in cells {
            while self.pending.get(column).copied().unwrap_or(0) > 0 {
                slots.push(GridSlot::Covered);
                column = column.saturating_add(1);
            }
            slots.push(GridSlot::Cell(column, cell));
            // Clamp spans to real columns to bound covered-slot allocation and tracking.
            let remaining = self.columns.saturating_sub(column).max(1);
            let col_span = usize::try_from(cell.col_span)
                .unwrap_or(1)
                .clamp(1, remaining);
            let end = column.saturating_add(col_span);
            for _ in 1..col_span {
                slots.push(GridSlot::Covered);
            }
            if self.pending.len() < end {
                self.pending.resize(end, 0);
            }
            for slot in self.pending.iter_mut().take(end).skip(column) {
                *slot = cell.row_span.saturating_sub(1).max(0);
            }
            column = end;
        }
        while self.pending.get(column).copied().unwrap_or(0) > 0 {
            slots.push(GridSlot::Covered);
            column = column.saturating_add(1);
        }
        for column in covered {
            if let Some(rows) = self.pending.get_mut(column) {
                *rows -= 1;
            }
        }
        slots
    }
}

/// A caption's blocks flattened to one inline sequence: a hard break between blocks, list items and
/// definition entries run together, a table gives its rows (cells run together) and a rule gives
/// nothing. Where two pieces meet, adjacent spaces and breaks merge into the strongest of them,
/// except that two hard breaks both stay, and adjacent text joins into one string.
#[cfg_attr(
    not(any(
        feature = "asciidoc",
        feature = "djot",
        feature = "dokuwiki",
        feature = "gfm",
        feature = "latex",
        feature = "man",
        feature = "markdown",
        feature = "org",
        feature = "plain",
        feature = "rst",
        feature = "rtf"
    )),
    allow(dead_code)
)]
pub(crate) fn caption_inlines(blocks: &[Block]) -> Vec<Inline> {
    let mut out = Vec::new();
    for (index, block) in blocks.iter().enumerate() {
        if index > 0 {
            append_merged(&mut out, [Inline::LineBreak]);
        }
        append_merged(&mut out, caption_block_inlines(block));
    }
    out
}

/// Whether a block is a table with no columns: only its caption renders, set apart by a blank line
/// from a container's opening line as a rule is.
#[cfg_attr(not(any(feature = "markdown", feature = "plain")), allow(dead_code))]
pub(crate) fn is_columnless_table(block: &Block) -> bool {
    matches!(block, Block::Table(table) if table.col_specs.is_empty())
}

fn caption_block_inlines(block: &Block) -> Vec<Inline> {
    carta_core::with_stack(|| match block {
        Block::Plain(inlines) | Block::Para(inlines) | Block::Header(_, _, inlines) => {
            inlines.clone()
        }
        Block::LineBlock(lines) => {
            let mut out = Vec::new();
            for (index, line) in lines.iter().enumerate() {
                if index > 0 {
                    out.push(Inline::LineBreak);
                }
                out.extend(line.iter().cloned());
            }
            out
        }
        Block::CodeBlock(attr, text) => vec![Inline::Code(attr.clone(), text.clone())],
        Block::RawBlock(format, text) => vec![Inline::RawInline(format.clone(), text.clone())],
        Block::BlockQuote(blocks) | Block::Div(_, blocks) | Block::Figure(_, _, blocks) => {
            caption_inlines(blocks)
        }
        Block::BulletList(items) | Block::OrderedList(_, items) => {
            let mut out = Vec::new();
            for item in items {
                append_merged(&mut out, caption_inlines(item));
            }
            out
        }
        Block::DefinitionList(entries) => {
            let mut out = Vec::new();
            for (term, definitions) in entries {
                append_merged(&mut out, term.iter().cloned());
                append_merged(&mut out, [Inline::Str(":".into()), Inline::Space]);
                for definition in definitions {
                    append_merged(&mut out, caption_inlines(definition));
                }
            }
            out
        }
        Block::Table(table) => {
            let rows = table
                .head
                .rows
                .iter()
                .chain(
                    table
                        .bodies
                        .iter()
                        .flat_map(|body| body.head.iter().chain(&body.body)),
                )
                .chain(&table.foot.rows);
            let mut out = Vec::new();
            for (index, row) in rows.enumerate() {
                if index > 0 {
                    append_merged(&mut out, [Inline::LineBreak]);
                }
                for cell in &row.cells {
                    append_merged(&mut out, caption_inlines(&cell.content));
                }
            }
            out
        }
        Block::HorizontalRule => Vec::new(),
    })
}

/// Appends `next` to `out`; where a space or break meets another, the stronger one stands for both
/// (two hard breaks stay), and where text meets text the two join into one string.
fn append_merged(out: &mut Vec<Inline>, next: impl IntoIterator<Item = Inline>) {
    let strength = |inline: &Inline| match inline {
        Inline::Space => 1,
        Inline::SoftBreak => 2,
        Inline::LineBreak => 3,
        _ => 0,
    };
    let mut next = next.into_iter().peekable();
    if let (Some(last), Some(first)) = (out.last_mut(), next.peek()) {
        let (left, right) = (strength(last), strength(first));
        if let (Inline::Str(left), Inline::Str(right)) = (&mut *last, first) {
            // Text meeting text is one word, which escapes as a whole.
            left.push_str(right);
            next.next();
        } else if left > 0 && right > 0 && (left, right) != (3, 3) {
            if left >= right {
                next.next();
            } else {
                out.pop();
            }
        }
    }
    out.extend(next);
}

/// Head rows, omitted when every cell has no blocks.
#[cfg_attr(
    not(any(
        feature = "asciidoc",
        feature = "gfm",
        feature = "markdown",
        feature = "plain",
        feature = "rst"
    )),
    allow(dead_code)
)]
pub(crate) fn head_rows(table: &carta_ast::Table) -> &[carta_ast::Row] {
    if table
        .head
        .rows
        .iter()
        .all(|row| row.cells.iter().all(|cell| cell.content.is_empty()))
    {
        &[]
    } else {
        &table.head.rows
    }
}

/// Rows for formats with one header row; later head rows become body rows.
#[cfg_attr(
    not(any(
        feature = "dokuwiki",
        feature = "jira",
        feature = "man",
        feature = "org"
    )),
    allow(dead_code)
)]
pub(crate) fn simple_table_rows(
    table: &carta_ast::Table,
) -> impl Iterator<Item = (&carta_ast::Row, bool)> {
    table
        .head
        .rows
        .iter()
        .enumerate()
        .filter(|(index, row)| *index != 0 || row.cells.iter().any(|cell| !cell.content.is_empty()))
        .map(|(index, row)| (row, index == 0))
        .chain(
            table
                .bodies
                .iter()
                .flat_map(|body| body.head.iter().chain(body.body.iter()))
                .chain(table.foot.rows.iter())
                .map(|row| (row, false)),
        )
}

/// Every row of every body, intermediate head rows included, in document order.
#[cfg_attr(
    not(any(
        feature = "gfm",
        feature = "markdown",
        feature = "plain",
        feature = "rst"
    )),
    allow(dead_code)
)]
pub(crate) fn body_rows(table: &carta_ast::Table) -> Vec<&carta_ast::Row> {
    table
        .bodies
        .iter()
        .flat_map(|body| body.head.iter().chain(body.body.iter()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use carta_ast::Cell;

    #[test]
    #[allow(clippy::indexing_slicing)]
    fn header_presence_depends_on_blocks_in_cells() {
        let mut table = carta_ast::Table::default();
        table.head.rows.push(carta_ast::Row {
            cells: vec![cell(1, 1)],
            ..carta_ast::Row::default()
        });
        assert!(head_rows(&table).is_empty());
        table.head.rows[0].cells[0].attr.id = "cell".into();
        assert!(head_rows(&table).is_empty());
        table.head.rows.push(carta_ast::Row {
            cells: vec![cell(1, 1)],
            ..carta_ast::Row::default()
        });
        assert_eq!(
            simple_table_rows(&table)
                .map(|(_, header)| header)
                .collect::<Vec<_>>(),
            [false]
        );
        table.head.rows[0].cells[0]
            .content
            .push(Block::Plain(vec![]));
        assert_eq!(head_rows(&table).len(), 2);
        assert_eq!(
            simple_table_rows(&table)
                .map(|(_, header)| header)
                .collect::<Vec<_>>(),
            [true, false]
        );
    }

    #[test]
    fn caption_blocks_flatten_with_merged_breaks() {
        let text = |value: &str| Inline::Str(value.into());
        let plain = |inlines: Vec<Inline>| Block::Plain(inlines);
        let blocks = vec![
            Block::Para(vec![text("a"), Inline::SoftBreak]),
            Block::BulletList(vec![
                vec![plain(vec![text("b")])],
                vec![plain(vec![text("c")])],
            ]),
            Block::DefinitionList(vec![(vec![text("t")], vec![vec![plain(vec![text("d")])]])]),
            Block::HorizontalRule,
            plain(vec![Inline::Space, text("e")]),
        ];
        assert_eq!(
            caption_inlines(&blocks),
            vec![
                text("a"),
                Inline::LineBreak,
                text("bc"),
                Inline::LineBreak,
                text("t:"),
                Inline::Space,
                text("d"),
                Inline::LineBreak,
                Inline::LineBreak,
                text("e"),
            ]
        );
    }

    fn cell(row_span: i64, col_span: i64) -> Cell {
        Cell {
            attr: carta_ast::Attr::default(),
            align: carta_ast::Alignment::AlignDefault,
            row_span,
            col_span,
            content: Vec::new(),
        }
    }

    fn slot_kinds(slots: &[GridSlot]) -> Vec<char> {
        slots
            .iter()
            .map(|slot| match slot {
                GridSlot::Cell(_, _) => 'c',
                GridSlot::Covered => '-',
            })
            .collect()
    }

    #[test]
    fn column_span_within_table_covers_following_columns() {
        let mut grid = RowSpanGrid::new(3);
        let row = [cell(1, 2), cell(1, 1)];
        assert_eq!(slot_kinds(&grid.place_slots(&row)), ['c', '-', 'c']);
    }

    #[test]
    fn ragged_rows_are_padded_cut_and_clipped_to_the_columns() {
        let text = |text: &str| {
            let mut cell = cell(1, 1);
            cell.content = vec![Block::Plain(vec![Inline::Str(text.into())])];
            cell
        };
        let mut spanning = text("e");
        spanning.row_span = 9;
        spanning.col_span = 5;
        let rows = [
            Row {
                cells: vec![text("a")],
                ..Row::default()
            },
            Row {
                cells: vec![text("b"), text("c"), text("d"), text("extra")],
                ..Row::default()
            },
            Row {
                cells: vec![text("x"), spanning],
                ..Row::default()
            },
        ];
        let laid_out = laid_out_rows(&rows, 3).unwrap_or_default();
        let shape: Vec<Vec<(i64, i64, bool)>> = laid_out
            .iter()
            .map(|row| {
                row.cells
                    .iter()
                    .map(|cell| (cell.row_span, cell.col_span, cell.content.is_empty()))
                    .collect()
            })
            .collect();
        assert_eq!(
            shape,
            [
                vec![(1, 1, false), (1, 1, true), (1, 1, true)],
                vec![(1, 1, false), (1, 1, false), (1, 1, false)],
                vec![(1, 1, false), (1, 2, false)],
            ]
        );
        assert!(laid_out_rows(&laid_out, 3).is_none());
    }

    #[test]
    fn column_span_clamps_to_table_edge() {
        let mut grid = RowSpanGrid::new(3);
        let row = [cell(1, 1), cell(1, i64::MAX)];
        assert_eq!(slot_kinds(&grid.place_slots(&row)), ['c', 'c', '-']);
    }

    #[test]
    fn column_span_in_zero_column_table_stays_single() {
        let mut grid = RowSpanGrid::new(0);
        let row = [cell(1, i64::MAX), cell(1, i64::MAX)];
        assert_eq!(slot_kinds(&grid.place_slots(&row)), ['c', 'c']);
    }

    #[test]
    fn nonpositive_spans_occupy_one_column_and_one_row() {
        let mut grid = RowSpanGrid::new(2);
        let first = [cell(0, -5), cell(-1, 0)];
        assert_eq!(slot_kinds(&grid.place_slots(&first)), ['c', 'c']);
        let second = [cell(1, 1), cell(1, 1)];
        assert_eq!(slot_kinds(&grid.place_slots(&second)), ['c', 'c']);
    }

    #[test]
    fn oversized_row_span_covers_each_following_row() {
        let mut grid = RowSpanGrid::new(2);
        let first = [cell(i64::MAX, 1), cell(1, 1)];
        assert_eq!(slot_kinds(&grid.place_slots(&first)), ['c', 'c']);
        let second = [cell(1, 1)];
        assert_eq!(slot_kinds(&grid.place_slots(&second)), ['-', 'c']);
        let third = [cell(1, 1)];
        assert_eq!(slot_kinds(&grid.place_slots(&third)), ['-', 'c']);
    }
}
