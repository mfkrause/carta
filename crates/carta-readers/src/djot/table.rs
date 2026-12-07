//! Pipe tables: cell splitting that respects inline syntax, and grouping of rows into head and
//! bodies.

use carta_ast::{
    Alignment, Attr, Block, Caption, Cell, ColSpec, ColWidth, Inline, Row, Table, TableBody,
    TableFoot, TableHead,
};

/// Splits a row such as `| a | b |` into the texts between its pipes.
/// `None` when the line is not a row: a row holds at least one cell and ends with a cell-ending
/// `|` followed only by spaces or tabs.
pub(super) fn split_row(text: &str) -> Option<Vec<String>> {
    let (body, separators) = row_separators(text)?;
    let mut start = 0;
    separators
        .iter()
        .map(|&end| {
            // Trailing spaces stay: they decide whether an escape or explicit opener ends the text.
            let cell = body.get(start..end)?;
            start = end + 1;
            Some(cell.to_owned())
        })
        .collect()
}

/// Whether `text` is a table row, as [`split_row`] tells.
pub(super) fn is_row(text: &str) -> bool {
    row_separators(text).is_some()
}

/// The text after a row's opening pipe and the offsets of its cell-ending pipes, or `None` when
/// `text` is not a row.
fn row_separators(text: &str) -> Option<(&str, Vec<usize>)> {
    let body = text.strip_prefix('|')?;
    let separators = super::inline::cell_separators(body);
    let last = *separators.last()?;
    body.get(last + 1..)?
        .bytes()
        .all(|byte| matches!(byte, b' ' | b'\t'))
        .then_some((body, separators))
}

/// One parsed row before conversion: raw cell texts and their alignments.
struct RawRow {
    cells: Vec<String>,
    aligns: Vec<Alignment>,
}

#[derive(Default)]
struct RawBody {
    head: Vec<RawRow>,
    rows: Vec<RawRow>,
}

/// The alignments of a separator row such as `|:--|--:|`, or `None` for a content row.
fn separator(cells: &[String]) -> Option<Vec<Alignment>> {
    cells
        .iter()
        .map(|cell| {
            let cell = cell.trim_start_matches([' ', '\t']).trim_end_matches(' ');
            let left = cell.starts_with(':');
            let right = cell.len() > usize::from(left) && cell.ends_with(':');
            let dashes = cell
                .strip_prefix(':')
                .unwrap_or(cell)
                .strip_suffix(':')
                .filter(|_| right)
                .unwrap_or_else(|| cell.strip_prefix(':').unwrap_or(cell));
            (!dashes.is_empty() && dashes.bytes().all(|byte| byte == b'-')).then_some(
                match (left, right) {
                    (true, true) => Alignment::AlignCenter,
                    (true, false) => Alignment::AlignLeft,
                    (false, true) => Alignment::AlignRight,
                    (false, false) => Alignment::AlignDefault,
                },
            )
        })
        .collect()
}

fn realign(row: &mut RawRow, aligns: &[Alignment]) {
    row.aligns = (0..row.cells.len())
        .map(|index| {
            aligns
                .get(index)
                .cloned()
                .unwrap_or(Alignment::AlignDefault)
        })
        .collect();
}

/// Sorts rows into the table head and bodies, applying separator alignments.
fn group(lines: &[String]) -> (Option<RawRow>, Vec<RawBody>) {
    let mut rows: Vec<(RawRow, bool)> = Vec::new();
    let mut aligns: Vec<Alignment> = Vec::new();
    let mut marking = false;
    // Head rows after the first table row; once one exists, separators only align.
    let mut body_heads = 0_usize;
    for line in lines {
        let cells = split_row(line).unwrap_or_default();
        if let Some(found) = separator(&cells) {
            let index = rows.len().saturating_sub(1);
            if let Some((row, head)) = rows.last_mut() {
                realign(row, &found);
                if marking {
                    *head = true;
                    if index > 0 {
                        body_heads += 1;
                    }
                }
            }
            marking = false;
            aligns = found;
            continue;
        }
        let mut row = RawRow {
            cells,
            aligns: Vec::new(),
        };
        realign(&mut row, &aligns);
        rows.push((row, false));
        marking = body_heads == 0;
    }

    let mut rows = rows.into_iter();
    let mut head = None;
    let mut bodies: Vec<RawBody> = Vec::new();
    if let Some((row, is_head)) = rows.next() {
        if is_head {
            head = Some(row);
        } else {
            bodies.push(RawBody {
                head: Vec::new(),
                rows: vec![row],
            });
        }
    }
    for (row, is_head) in rows {
        match bodies.last_mut() {
            Some(body) if is_head && body.rows.is_empty() => body.head.push(row),
            Some(body) if !is_head => body.rows.push(row),
            _ if is_head => bodies.push(RawBody {
                head: vec![row],
                rows: Vec::new(),
            }),
            _ => bodies.push(RawBody {
                head: Vec::new(),
                rows: vec![row],
            }),
        }
    }
    (head, bodies)
}

/// Builds a table from its row lines; a separator row aligns the rows around it and turns
/// the row before it into a head row.
pub(super) fn build(
    lines: &[String],
    caption: Option<Vec<Block>>,
    attr: Attr,
    inline: &mut dyn FnMut(&str) -> Vec<Inline>,
) -> Table {
    let (head, bodies) = group(lines);
    let first = head.as_ref().or_else(|| {
        bodies
            .first()
            .and_then(|body| body.head.first().or(body.rows.first()))
    });
    let col_specs = first.map_or_else(Vec::new, |row| {
        row.aligns
            .iter()
            .map(|align| ColSpec {
                align: align.clone(),
                width: ColWidth::ColWidthDefault,
            })
            .collect()
    });
    let mut convert = |row: RawRow| Row {
        attr: Attr::default(),
        cells: row
            .cells
            .iter()
            .zip(row.aligns)
            .map(|(text, align)| Cell {
                attr: Attr::default(),
                align,
                row_span: 1,
                col_span: 1,
                content: vec![Block::Para(inline(text))],
            })
            .collect(),
    };
    let head_row = head.map_or_else(
        || Row {
            attr: Attr::default(),
            cells: Vec::new(),
        },
        &mut convert,
    );
    let bodies = bodies
        .into_iter()
        .map(|body| TableBody {
            attr: Attr::default(),
            row_head_columns: 0,
            head: body.head.into_iter().map(&mut convert).collect(),
            body: body.rows.into_iter().map(&mut convert).collect(),
        })
        .collect();
    Table {
        attr,
        caption: Caption {
            short: None,
            long: caption.unwrap_or_default(),
        },
        col_specs,
        head: TableHead {
            attr: Attr::default(),
            rows: vec![head_row],
        },
        bodies,
        foot: TableFoot::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::{group, split_row};

    #[test]
    fn pipes_inside_atomic_inline_syntax_do_not_split() {
        let cells = split_row(r"| `a|b` | c \| d | [x](u|v) |  ").unwrap_or_default();
        assert_eq!(cells, [" `a|b` ", r" c \| d ", " [x](u|v) "]);
        let cells =
            split_row("|<a|b@c.d>|x{.c|d}|[a][b|c]|a[^b|c]|_[a](b|c)_|").unwrap_or_default();
        assert_eq!(
            cells,
            ["<a|b@c.d>", "x{.c|d}", "[a][b|c]", "a[^b|c]", "_[a](b|c)_"]
        );
        // A destination needs a live bracket opener in the same cell.
        assert_eq!(
            split_row("| a](b|c) | [a|b](c) |").unwrap_or_default(),
            [" a](b", "c) ", " [a", "b](c) "]
        );
        assert_eq!(
            split_row(r"| `C:\` | `D:\` |").unwrap_or_default(),
            [r" `C:\` ", r" `D:\` "]
        );
        assert_eq!(split_row(r"| a \|"), None);
        assert_eq!(split_row("| a | b"), None);
        assert_eq!(split_row("|   "), None);
        assert_eq!(split_row("||"), Some(vec![String::new()]));
    }

    /// The head, then each body as `head rows / rows`, every row shown by its first cell.
    fn shape(lines: &[&str]) -> String {
        let lines: Vec<String> = lines.iter().map(|line| (*line).to_owned()).collect();
        let join = |rows: &[super::RawRow]| {
            rows.iter()
                .map(|row| row.cells.first().map_or("", |cell| cell.trim()))
                .collect::<Vec<_>>()
                .join(",")
        };
        let (head, bodies) = group(&lines);
        let bodies = bodies
            .iter()
            .map(|body| format!(" | {}/{}", join(&body.head), join(&body.rows)));
        head.map_or_else(String::new, |row| join(&[row])) + &bodies.collect::<String>()
    }

    #[test]
    fn separators_turn_the_row_before_into_a_head() {
        assert_eq!(shape(&["| a |", "|-|", "| c |"]), "a | /c");
        assert_eq!(shape(&["| a |", "| b |", "|-|", "| c |"]), " | /a | b/c");
        assert_eq!(
            shape(&["| a |", "|-|", "| b |", "| c |", "|-|", "| d |"]),
            "a | /b | c/d"
        );
        assert_eq!(
            shape(&["| a |", "| b |", "|-|", "| c |", "|-|", "| d |"]),
            " | /a | b/c,d"
        );
    }
}
