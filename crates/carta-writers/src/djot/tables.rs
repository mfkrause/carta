//! Tables: pipe tables for single-paragraph cells, nested bullet lists otherwise.

use carta_ast::{Alignment, Block, Caption, Cell, Inline, Row, Table};

use super::State;
use super::attributes::{Wrappers, is_wrapper};
use super::blocks::{indented, merged_attr};
use super::layout::{Item, Start, fill, measure};
use crate::common::display_width;

/// Upper bound on the columns a single spanning cell may cover.
const MAX_SPAN: usize = 10_000;

/// One pipe-table cell's laid-out content and its measured width.
struct MeasuredCell {
    items: Vec<Item>,
    width: usize,
    /// Whether the cell renders anything, which takes a column even in a column of no width.
    filled: bool,
}

impl State {
    /// Renders a table as a pipe table, or as a `{.table}` bullet list when a cell needs blocks.
    /// A first row opening the lines keeps its later lines `overhang` columns right, under its
    /// first line.
    pub(super) fn table(
        &mut self,
        table: &Table,
        width: Option<usize>,
        extra: &Wrappers<'_>,
        column: i64,
        overhang: usize,
    ) -> Vec<String> {
        let count = table.col_specs.len();
        let mut sections: Vec<Vec<Vec<Option<&Cell>>>> = vec![section_grid(&table.head.rows, 0)];
        for body in &table.bodies {
            sections.push(section_grid(&body.head, 0));
            let head_columns = usize::try_from(body.row_head_columns).unwrap_or(0);
            sections.push(section_grid(&body.body, head_columns));
        }
        sections.push(section_grid(&table.foot.rows, 0));
        let mut head_rows = table.head.rows.len();
        let mut rows: Vec<Vec<Option<&Cell>>> = sections.into_iter().flatten().collect();
        let mut columns = count;
        for row in &mut rows {
            row.resize(columns, None);
        }
        if count == 0 {
            // Without columns the first head row vanishes and each other row is one empty cell.
            let others = rows.len().saturating_sub(head_rows.min(1));
            rows = vec![vec![None]; others];
            head_rows = 0;
            columns = 1;
        }
        let simple = rows
            .iter()
            .flatten()
            .flatten()
            .all(|cell| simple_cell(cell));
        if !simple {
            return self.table_fallback(&rows, head_rows > 0, width, extra, column);
        }
        let mut lines = merged_attr(&table.attr, extra, width, column);
        let before_cells = self.referenced.len();
        let measured: Vec<Vec<MeasuredCell>> = rows
            .iter()
            .map(|row| row.iter().map(|cell| self.pipe_cell(*cell)).collect())
            .collect();
        // Caption notes take labels after the cells' but their definitions come first.
        let after_cells = self.referenced.len();
        let caption = self.caption(&table.caption.long, width);
        if let Some(cells) = self.referenced.get_mut(before_cells..) {
            cells.rotate_left(after_cells.saturating_sub(before_cells));
        }
        let alignments = column_alignments(table, columns);
        let widths: Vec<usize> = (0..columns)
            .map(|index| {
                measured
                    .iter()
                    .filter_map(|row| row.get(index))
                    .map(|cell| cell.width)
                    .max()
                    .unwrap_or(0)
            })
            .collect();
        let separator = separator_line(&alignments, &widths);
        if rows.is_empty() {
            lines.push("|--|".to_owned());
        }
        let leading_separator = head_rows == 0
            && !rows.is_empty()
            && alignments
                .first()
                .is_some_and(|alignment| *alignment != Alignment::AlignDefault);
        if leading_separator {
            lines.push(separator.clone());
        }
        let shift = " ".repeat(if lines.is_empty() { overhang } else { 0 });
        for (index, row) in measured.iter().enumerate() {
            let shift = if index == 0 { shift.as_str() } else { "" };
            for (line, text) in row_lines(row, &alignments, &widths).into_iter().enumerate() {
                let indent = if line == 0 { "" } else { shift };
                lines.push(format!("{indent}{text}"));
            }
            if index == 0 && head_rows > 0 {
                lines.push(separator.clone());
            }
        }
        if !caption.is_empty() {
            lines.push(String::new());
            lines.extend(caption);
        }
        lines
    }

    /// Renders a table caption as `^ text` with a two-column hang; a `^` wider than the line
    /// stands alone with the text below it.
    fn caption(&mut self, blocks: &[Block], width: Option<usize>) -> Vec<String> {
        let inlines = crate::common::caption_inlines(blocks);
        if inlines.is_empty() {
            return Vec::new();
        }
        let items = self.inlines(&inlines);
        let alone = width.is_some_and(|width| width < 2);
        // A caption rendering nothing leaves a bare marker, whose space a tight item drops.
        self.flow.marker_space = !alone && renders_nothing(&inlines);
        let width = width.map(|w| w.saturating_sub(2));
        let start = Start {
            column: 0,
            fresh_line: alone,
            flush: false,
            hang: Some(self.hang(width)),
        };
        let mut lines = fill(&items, width, start);
        if alone {
            // A marker standing alone needs no line for content rendering nothing.
            if lines.iter().all(String::is_empty) {
                lines.clear();
            }
            lines.insert(0, String::new());
        } else if lines.is_empty() {
            lines.push(String::new());
        }
        lines
            .into_iter()
            .enumerate()
            .map(|(index, line)| {
                if index == 0 {
                    if alone {
                        "^".to_owned()
                    } else {
                        format!("^ {line}")
                    }
                } else {
                    indented(line, "  ")
                }
            })
            .collect()
    }

    fn pipe_cell(&mut self, cell: Option<&Cell>) -> MeasuredCell {
        let inlines = match cell.and_then(|cell| cell.content.first()) {
            Some(Block::Plain(inlines) | Block::Para(inlines)) => inlines.as_slice(),
            _ => &[],
        };
        let items = self.inlines(inlines);
        // A `{}` after a leading space is not measured.
        let width = measure(&items).into_iter().max().unwrap_or(0);
        let filled = items
            .iter()
            .any(|item| !matches!(item, Item::Text(text) if text.is_empty()));
        MeasuredCell {
            items,
            width,
            filled,
        }
    }

    /// Renders rows as a loose bullet list of loose cell lists, the first item holding the head.
    fn table_fallback(
        &mut self,
        rows: &[Vec<Option<&Cell>>],
        has_head: bool,
        width: Option<usize>,
        extra: &Wrappers<'_>,
        column: i64,
    ) -> Vec<String> {
        let base = carta_ast::Attr {
            classes: vec!["table".into()],
            ..carta_ast::Attr::default()
        };
        let mut lines = merged_attr(&base, extra, width, column);
        let marker = if self.bullet_flag { "+" } else { "-" };
        let empty_head: [Vec<Option<&Cell>>; 1] = [Vec::new()];
        let rows: Vec<&Vec<Option<&Cell>>> = if has_head {
            rows.iter().collect()
        } else {
            empty_head.iter().chain(rows).collect()
        };
        let inner_width = width.map(|w| w.saturating_sub(2));
        for (index, row) in rows.into_iter().enumerate() {
            // A row ending in a blank line, even a quote's soft one, needs no other.
            let soft_end = std::mem::take(&mut self.flow.soft_end);
            if index > 0 && !soft_end && lines.last().is_some_and(|line| !line.is_empty()) {
                lines.push(String::new());
            }
            let items: Vec<Vec<Block>> = row
                .iter()
                .map(|cell| cell.map(|cell| cell.content.clone()).unwrap_or_default())
                .collect();
            let cell_marker = if self.bullet_flag { "+" } else { "-" };
            let markers = vec![cell_marker.to_owned(); items.len()];
            let inner = self.list(&items, &markers, inner_width, true);
            self.bullet_flag = !self.bullet_flag;
            let mut inner = inner.into_iter();
            // A marker wider than its line stands alone, as in lists.
            if width.is_some_and(|width| width < 2) {
                lines.push(marker.to_owned());
            } else {
                lines.push(format!("{marker} {}", inner.next().unwrap_or_default()));
            }
            lines.extend(inner.map(|line| indented(line, "  ")));
        }
        self.listed_table = true;
        lines
    }
}

/// The alignment of each of the first `columns` columns; columns without a spec align by default.
fn column_alignments(table: &Table, columns: usize) -> Vec<Alignment> {
    (0..columns)
        .map(|index| {
            table
                .col_specs
                .get(index)
                .map_or(Alignment::AlignDefault, |spec| spec.align.clone())
        })
        .collect()
}

/// Lays out one table section's rows on a grid: spanned positions become `None`, and row spans
/// stay within the section, and cells starting in the first `head_columns` columns end there.
fn section_grid(rows: &[Row], head_columns: usize) -> Vec<Vec<Option<&Cell>>> {
    let mut covered: Vec<usize> = Vec::new();
    let mut grid = Vec::with_capacity(rows.len());
    for row in rows {
        let blocked: Vec<bool> = covered.iter().map(|&left| left > 0).collect();
        for left in &mut covered {
            *left = left.saturating_sub(1);
        }
        let is_blocked = |column: usize| blocked.get(column).copied().unwrap_or(false);
        let mut line: Vec<Option<&Cell>> = Vec::new();
        for cell in &row.cells {
            while is_blocked(line.len()) {
                line.push(None);
            }
            let span = usize::try_from(cell.col_span)
                .unwrap_or(1)
                .clamp(1, MAX_SPAN);
            let below = usize::try_from(cell.row_span)
                .unwrap_or(1)
                .max(1)
                .saturating_sub(1);
            let column = line.len();
            // A row-head cell never spans past the row head.
            let span = match head_columns.checked_sub(column) {
                Some(room) if room > 0 => span.min(room),
                _ => span,
            };
            // Nor does a cell span into a column that a cell above still covers.
            let span = blocked
                .iter()
                .skip(column)
                .position(|&held| held)
                .map_or(span, |room| span.min(room));
            line.push(Some(cell));
            line.resize(column.saturating_add(span), None);
            if covered.len() < line.len() {
                covered.resize(line.len(), 0);
            }
            for left in covered.iter_mut().skip(column).take(span) {
                *left = below;
            }
        }
        while is_blocked(line.len()) {
            line.push(None);
        }
        grid.push(line);
    }
    grid
}

/// Whether `inlines` render no text at all: soft breaks, empty text, raw text of other formats, and
/// citations or wrapper spans holding nothing else.
fn renders_nothing(inlines: &[Inline]) -> bool {
    inlines.iter().all(|inline| match inline {
        Inline::SoftBreak => true,
        Inline::Str(text) => text.is_empty(),
        Inline::RawInline(format, text) => format.0 != "djot" || text.is_empty(),
        Inline::Cite(_, children) => renders_nothing(children),
        Inline::Span(attr, children) if is_wrapper(attr) => renders_nothing(children),
        _ => false,
    })
}

/// Whether a cell fits a pipe table: no blocks, or one paragraph with no hard line break anywhere
/// inside it, notes and citations included.
fn simple_cell(cell: &Cell) -> bool {
    match cell.content.as_slice() {
        [] => true,
        [Block::Plain(inlines) | Block::Para(inlines)] => !has_line_break(inlines),
        _ => false,
    }
}

fn has_line_break(inlines: &[Inline]) -> bool {
    inlines.iter().any(|inline| match inline {
        Inline::LineBreak => true,
        Inline::Emph(children)
        | Inline::Underline(children)
        | Inline::Strong(children)
        | Inline::Strikeout(children)
        | Inline::Superscript(children)
        | Inline::Subscript(children)
        | Inline::SmallCaps(children)
        | Inline::Quoted(_, children)
        | Inline::Link(_, children, _)
        | Inline::Image(_, children, _)
        | Inline::Span(_, children) => has_line_break(children),
        Inline::Cite(citations, children) => {
            has_line_break(children)
                || citations.iter().any(|citation| {
                    has_line_break(&citation.prefix) || has_line_break(&citation.suffix)
                })
        }
        Inline::Note(blocks) => blocks_have_line_break(blocks),
        _ => false,
    })
}

fn blocks_have_line_break(blocks: &[Block]) -> bool {
    blocks.iter().any(|block| match block {
        Block::Plain(inlines) | Block::Para(inlines) | Block::Header(_, _, inlines) => {
            has_line_break(inlines)
        }
        Block::LineBlock(rows) => rows.iter().any(|row| has_line_break(row)),
        Block::BlockQuote(blocks) | Block::Div(_, blocks) => blocks_have_line_break(blocks),
        Block::BulletList(items) | Block::OrderedList(_, items) => {
            items.iter().any(|item| blocks_have_line_break(item))
        }
        Block::DefinitionList(entries) => entries.iter().any(|(term, definitions)| {
            has_line_break(term)
                || definitions
                    .iter()
                    .any(|definition| blocks_have_line_break(definition))
        }),
        Block::Figure(_, caption, content) => {
            caption_has_line_break(caption) || blocks_have_line_break(content)
        }
        Block::Table(table) => {
            caption_has_line_break(&table.caption)
                || table
                    .head
                    .rows
                    .iter()
                    .chain(
                        table
                            .bodies
                            .iter()
                            .flat_map(|body| body.head.iter().chain(&body.body)),
                    )
                    .chain(&table.foot.rows)
                    .flat_map(|row| &row.cells)
                    .any(|cell| blocks_have_line_break(&cell.content))
        }
        Block::HorizontalRule | Block::CodeBlock(..) | Block::RawBlock(..) => false,
    })
}

fn caption_has_line_break(caption: &Caption) -> bool {
    caption.short.as_deref().is_some_and(has_line_break) || blocks_have_line_break(&caption.long)
}

/// The `|---|:--|` line for the given column alignments and widths.
fn separator_line(alignments: &[Alignment], widths: &[usize]) -> String {
    let cells: Vec<String> = alignments
        .iter()
        .zip(widths)
        .map(|(alignment, &width)| {
            let dashes = |count: usize| "-".repeat(count);
            match alignment {
                Alignment::AlignLeft => format!(":{}", dashes(width.saturating_add(1))),
                Alignment::AlignRight => format!("{}:", dashes(width.saturating_add(1))),
                Alignment::AlignCenter => format!(":{}:", dashes(width)),
                Alignment::AlignDefault => dashes(width),
            }
        })
        .collect();
    format!("|{}|", cells.join("|"))
}

/// Pads `text` to `width` columns; centering puts the odd space on the right.
fn align(text: &str, alignment: &Alignment, width: usize) -> String {
    let room = width.saturating_sub(display_width(text));
    let (left, right) = match alignment {
        Alignment::AlignRight => (room, 0),
        Alignment::AlignCenter => (room / 2, room.saturating_sub(room / 2)),
        Alignment::AlignLeft | Alignment::AlignDefault => (0, room),
    };
    format!("{}{text}{}", " ".repeat(left), " ".repeat(right))
}

/// Lays out one pipe-table row, each cell filled at its column's width; a filled cell in a
/// column of no width takes one column, aligning within its column and then padding.
fn row_lines(row: &[MeasuredCell], alignments: &[Alignment], widths: &[usize]) -> Vec<String> {
    let cells: Vec<(Vec<String>, usize)> = row
        .iter()
        .zip(widths)
        .map(|(cell, &width)| {
            let width = if cell.filled { width.max(1) } else { width };
            (cell_lines(&cell.items, width), width)
        })
        .collect();
    let height = cells
        .iter()
        .map(|(lines, _)| lines.len())
        .max()
        .unwrap_or(1);
    (0..height.max(1))
        .map(|line| {
            let texts: Vec<String> = cells
                .iter()
                .zip(alignments)
                .zip(widths)
                .map(|(((lines, width), alignment), &column)| {
                    let text = lines.get(line).map_or("", String::as_str);
                    align(
                        &align(text, alignment, column),
                        &Alignment::AlignLeft,
                        *width,
                    )
                })
                .collect();
            format!("| {} |", texts.join(" | "))
        })
        .collect()
}

/// Fills cell content at `width`, as a block of its own, and drops its final blank line: the
/// empty line after trailing line breaks, or else a last line holding only whitespace of no width.
fn cell_lines(items: &[Item], width: usize) -> Vec<String> {
    let start = Start {
        column: 0,
        fresh_line: true,
        flush: true,
        hang: Some(0),
    };
    let mut lines = fill(items, Some(width), start);
    let line_ended = items
        .iter()
        .rfind(|item| !matches!(item, Item::Space) && **item != Item::Text(String::new()))
        .is_some_and(|item| matches!(item, Item::Newline | Item::LineEnd));
    if line_ended {
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
    } else if lines
        .last()
        .is_some_and(|line| line.chars().all(char::is_whitespace) && display_width(line) == 0)
    {
        lines.pop();
    }
    lines
}
