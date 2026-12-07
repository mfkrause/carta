//! Table rendering to `longtable` and nested `tabular` environments.

use std::cell::RefCell;
use std::fmt::Write as _;

use carta_ast::{Alignment, Block, Cell, ColWidth, Inline, Row, Table};
use carta_core::{WrapMode, budget};

use crate::common::normalized_table;
use crate::common::{Piece, display_width};
use crate::grid;

use super::inline::footnote_texts;
use super::{Context, Dialect, InlineLayout, inline_pieces, render_blocks, short_caption};

const NESTED_CAPTION: &str = concat!(
    "\\expandafter\\def\\csname @captype\\endcsname{table}",
    "\\ifx\\cartaRepeatTableHead\\empty",
    "\\expandafter\\let\\expandafter\\addcontentsline\\csname @gobblethree\\endcsname",
    "\\expandafter\\let\\expandafter\\label\\csname @gobble\\endcsname\\fi",
    "\\refstepcounter{table}\\csname @dblarg\\endcsname{\\csname @caption\\endcsname{table}}",
);

/// Render a table as `longtable`, or `tabular` inside a cell. Captionless tables leave the table
/// counter unchanged. Captioned tables outside cells repeat their heads at page breaks.
/// Spans become `\multicolumn`/`\multirow`; columns are letter classes unless explicit or
/// block-level cells call for sized `p{…}` columns with minipage cells.
///
pub(super) fn render_table(table: &Table, width: usize, context: Context<'_>) -> String {
    let table = &*normalized_table(table);
    if budget::exhausted() {
        return String::new();
    }
    let nested = context.in_table;
    let caption_context = context.table_content();
    let notes = RefCell::new(Vec::new());
    let mut context: Context<'_> = caption_context;
    // Slide footnotes cannot sit in a cell: the outermost table sets their texts after itself.
    if context.dialect.is_slide() && context.deferred_notes.is_none() {
        context.deferred_notes = Some(&notes);
    }
    let plan = ColumnPlan::new(table);
    let head_rows: Vec<&Row> = table.head.rows.iter().collect();
    let body_rows: Vec<&Row> = table
        .bodies
        .iter()
        .flat_map(|body| body.head.iter().chain(body.body.iter()))
        .collect();
    let foot_rows: Vec<&Row> = table.foot.rows.iter().collect();

    let head_lines = render_section(&head_rows, &plan, true, width, context);
    let body_lines = render_section(&body_rows, &plan, false, width, context);
    let foot_lines = render_section(&foot_rows, &plan, false, width, context);
    let caption = table_caption(table, width, caption_context, nested);
    if budget::exhausted() {
        return String::new();
    }

    let environment = if nested { "tabular" } else { "longtable" };
    let options = if nested { "" } else { "[]" };
    let mut parts = vec![format!(
        "\\begin{{{environment}}}{options}{{{}}}",
        plan.colspec()
    )];
    let nested_captions = !nested
        && head_lines
            .iter()
            .any(|line| line.contains("\\cartaRepeatTableHead"));
    if nested {
        parts.push(head_block(&head_lines, None));
    } else if caption.is_some() || nested_captions {
        if let Some(caption) = &caption {
            parts.push(caption.clone());
        }
        if nested_captions {
            parts.push("\\noalign{\\xdef\\cartaTableHeadStart{\\arabic{table}}}".to_owned());
        }
        parts.push(head_block(&head_lines, Some("\\endfirsthead")));
        // Without head rows the repeated head draws nothing, so a rule of its own would double up.
        if head_lines.is_empty() {
            parts.push("\\endhead".to_owned());
        } else if nested_captions {
            // Repeated heads reuse caption numbers without adding labels or list entries.
            parts.push("\\noalign{\\xdef\\cartaTableHeadEnd{\\arabic{table}}\\setcounter{table}{\\cartaTableHeadStart}\\global\\let\\cartaRepeatTableHead\\empty}".to_owned());
            parts.push(head_block(&head_lines, None));
            parts.push("\\noalign{\\setcounter{table}{\\cartaTableHeadEnd}\\global\\let\\cartaRepeatTableHead\\relax}".to_owned());
            parts.push("\\endhead".to_owned());
        } else {
            parts.push(head_block(&head_lines, Some("\\endhead")));
        }
    } else {
        parts.push(head_block(&head_lines, Some("\\endhead")));
    }
    match context.dialect {
        Dialect::Article if !nested => {
            if !foot_lines.is_empty() {
                parts.push("\\midrule\\noalign{}".to_owned());
                parts.extend(foot_lines);
            }
            parts.push("\\bottomrule\\noalign{}".to_owned());
            parts.push("\\endlastfoot".to_owned());
            parts.extend(body_lines);
        }
        Dialect::Article | Dialect::Slide { .. } => {
            parts.extend(body_lines);
            if !foot_lines.is_empty() {
                parts.push("\\midrule\\noalign{}".to_owned());
                parts.extend(foot_lines);
            }
            parts.push("\\bottomrule\\noalign{}".to_owned());
        }
    }
    parts.push(format!("\\end{{{environment}}}"));
    parts.extend(footnote_texts(&notes.into_inner(), "\n"));
    let body = parts.join("\n");

    let rendered = if nested {
        if let Some(caption) = caption {
            format!("\\begin{{minipage}}[t]{{\\linewidth}}\n{caption}\n{body}\n\\end{{minipage}}")
        } else {
            body
        }
    } else if caption.is_some() {
        body
    } else {
        format!("{{\\def\\LTcaptype{{none}} % do not increment counter\n{body}\n}}")
    };
    budget::charge(rendered.len());
    rendered
}

/// Render the table head, with a page header terminator for `longtable`.
fn head_block(head_lines: &[String], terminator: Option<&str>) -> String {
    let mut parts = vec!["\\toprule\\noalign{}".to_owned()];
    parts.extend(head_lines.iter().cloned());
    if !head_lines.is_empty() {
        parts.push("\\midrule\\noalign{}".to_owned());
    }
    if let Some(terminator) = terminator {
        parts.push(terminator.to_owned());
    }
    parts.join("\n")
}

/// How a table's columns are sized and aligned.
struct ColumnPlan {
    columns: usize,
    aligns: Vec<Alignment>,
    /// At least one column carries an explicit fractional width.
    explicit: bool,
    /// Columns render as sized `p{…}` boxes (explicit widths, or block-level cell content).
    sized: bool,
    /// Each column's width fraction: the explicit fraction when present, else an equal share.
    fractions: Vec<f64>,
}

impl ColumnPlan {
    fn new(table: &Table) -> ColumnPlan {
        let columns = table.col_specs.len();
        let aligns: Vec<Alignment> = table
            .col_specs
            .iter()
            .map(|spec| spec.align.clone())
            .collect();
        let explicit = table
            .col_specs
            .iter()
            .any(|spec| matches!(spec.width, ColWidth::ColWidth(fraction) if fraction > 0.0));
        let block_cells = all_rows(table).any(|row| {
            row.cells
                .iter()
                .any(|cell| !is_simple_cell(cell) || simple_cell_has_break(cell))
        });
        let sized = explicit || block_cells;
        let fractions = if explicit {
            table
                .col_specs
                .iter()
                .map(|spec| match spec.width {
                    ColWidth::ColWidth(fraction) => fraction,
                    ColWidth::ColWidthDefault => 0.0,
                })
                .collect()
        } else if columns > 0 {
            #[allow(clippy::cast_precision_loss)]
            let equal = 1.0 / columns as f64;
            vec![equal; columns]
        } else {
            Vec::new()
        };
        ColumnPlan {
            columns,
            aligns,
            explicit,
            sized,
            fractions,
        }
    }

    /// The table's column descriptor.
    fn colspec(&self) -> String {
        if self.sized {
            let pad = 2 * self.columns.saturating_sub(1);
            let columns: Vec<String> = (0..self.columns)
                .map(|index| {
                    let align = self.aligns.get(index).cloned().unwrap_or(Alignment::AlignDefault);
                    let fraction = self.fractions.get(index).copied().unwrap_or(0.0);
                    format!(
                        "  >{{{}\\arraybackslash}}p{{(\\linewidth - {pad}\\tabcolsep) * \\real{{{fraction:.4}}}}}",
                        column_command(&align)
                    )
                })
                .collect();
            format!("@{{}}\n{}@{{}}", columns.join("\n"))
        } else if self.aligns.is_empty() {
            "@{}l@{}".to_owned()
        } else {
            let letters: String = self.aligns.iter().map(column_letter).collect();
            format!("@{{}}{letters}@{{}}")
        }
    }
}

/// Iterate every row of a table: header, each body's intermediate-head and body rows, then footer.
fn all_rows(table: &Table) -> impl Iterator<Item = &Row> {
    table
        .head
        .rows
        .iter()
        .chain(
            table
                .bodies
                .iter()
                .flat_map(|body| body.head.iter().chain(body.body.iter())),
        )
        .chain(table.foot.rows.iter())
}

/// Shared layout context for a table section's rows: the column plan, whether these are header
/// rows, the reflow width, and the context cell content renders under.
struct TableContext<'a> {
    plan: &'a ColumnPlan,
    head: bool,
    width: usize,
    context: Context<'a>,
}

/// Render a section's rows, resolving spans against the section's own grid.
fn render_section<'a>(
    rows: &[&Row],
    plan: &'a ColumnPlan,
    head: bool,
    width: usize,
    context: Context<'a>,
) -> Vec<String> {
    if plan.columns == 0 {
        return Vec::new();
    }
    let section = TableContext {
        plan,
        head,
        width,
        context,
    };
    let placements = grid::place_columns(rows, plan.columns);
    rows.iter()
        .enumerate()
        .map(|(index, row)| {
            let row_placements = placements.get(index).map_or(&[][..], Vec::as_slice);
            render_row(row, row_placements, &section)
        })
        .collect()
}

/// A single layout token in a table row: an unbreakable word, a breakable space, a forced line
/// break that survives reflow (it never collapses with an adjacent break), or a kept soft break
/// that ends a line only when the line has content and swallows the spaces around it.
enum Token {
    Word(String),
    Space,
    Break,
    Soft,
}

/// Render one row, reflowing it at `width` while preserving the hard breaks inside multi-line
/// cells. Fields are separated by ` & ` and the row ends with ` \\`. A column covered by a span
/// from an earlier or wider cell that still precedes a later cell contributes an empty field;
/// columns trailing the row's last cell (covered by a multi-row cell stacked above) are dropped,
/// ending the row early.
fn render_row(row: &Row, placements: &[(usize, usize)], section: &TableContext) -> String {
    let mut tokens: Vec<Token> = Vec::new();
    let mut cells = row.cells.iter().zip(placements.iter());
    let mut next = cells.next();
    let mut column = 0usize;
    let mut first = true;
    let mut trailing_cell_space = false;
    let last_column = placements
        .iter()
        .map(|&(start, span)| start + span.max(1))
        .max()
        .unwrap_or(0);
    while column < last_column {
        if !first {
            tokens.push(Token::Space);
            tokens.push(Token::Word("&".to_owned()));
            tokens.push(Token::Space);
        }
        first = false;
        match next {
            Some((cell, &(start, span))) if start == column => {
                let before = tokens.len();
                render_field(&mut tokens, cell, start, span, section);
                trailing_cell_space =
                    tokens.len() > before && matches!(tokens.last(), Some(Token::Space));
                column += span.max(1);
                next = cells.next();
            }
            _ => {
                trailing_cell_space = false;
                column += 1;
            }
        }
    }
    while matches!(tokens.last(), Some(Token::Space)) {
        tokens.pop();
    }
    // The final cell's trailing space is visible; a bare separator from an empty final cell is not.
    if trailing_cell_space {
        tokens.push(Token::Space);
    }
    glue_suffix(&mut tokens, " \\\\");
    layout_row(&tokens, section.width, section.context.wrap)
}

/// Split a rendered field into layout tokens: inter-word spaces become breakable, newlines forced
/// breaks. A line's leading indentation glues to its first word so block-level structure survives
/// reflow rather than collapsing at the line start.
fn push_field_tokens(tokens: &mut Vec<Token>, field: &str) {
    for (line_index, line) in field.split('\n').enumerate() {
        if line_index > 0 {
            tokens.push(Token::Break);
        }
        let trimmed = line.trim_start_matches(' ');
        let indent = &line[..line.len() - trimmed.len()];
        for (word_index, word) in trimmed.split(' ').enumerate() {
            if word_index > 0 {
                tokens.push(Token::Space);
            }
            if word.is_empty() {
                continue;
            }
            if word_index == 0 && !indent.is_empty() {
                tokens.push(Token::Word(format!("{indent}{word}")));
            } else {
                tokens.push(Token::Word(word.to_owned()));
            }
        }
    }
}

/// Greedily lay tokens out at `width`: place words separated by single spaces, break a line before
/// a word that would overflow, and honor forced breaks verbatim. Soft reflow applies only under
/// [`WrapMode::Auto`]; otherwise the row stays on one logical line and only its forced breaks split
/// it.
fn layout_row(tokens: &[Token], width: usize, wrap: WrapMode) -> String {
    let width = match wrap {
        WrapMode::Auto => width,
        WrapMode::None | WrapMode::Preserve => usize::MAX,
    };
    let mut out = String::new();
    let mut column = 0usize;
    let mut line_start = true;
    let mut pending_space = false;
    for token in tokens {
        match token {
            Token::Word(word) => {
                let word_width = display_width(word);
                if line_start {
                    out.push_str(word);
                    column = word_width;
                    line_start = false;
                } else if pending_space && column + 1 + word_width > width {
                    out.push('\n');
                    out.push_str(word);
                    column = word_width;
                } else if pending_space {
                    out.push(' ');
                    out.push_str(word);
                    column += 1 + word_width;
                } else {
                    out.push_str(word);
                    column += word_width;
                }
                pending_space = false;
            }
            Token::Space => pending_space = true,
            Token::Break => {
                if pending_space {
                    out.push(' ');
                }
                out.push('\n');
                column = 0;
                line_start = true;
                pending_space = false;
            }
            Token::Soft => {
                if !line_start {
                    out.push('\n');
                    column = 0;
                    line_start = true;
                }
                pending_space = false;
            }
        }
    }
    out
}

/// Append flattened inline pieces as tokens. Text is literal, so its spaces never break and
/// adjacent texts join into one word; newlines inside it are forced breaks.
fn push_piece_tokens(tokens: &mut Vec<Token>, pieces: &[Piece]) {
    for piece in pieces {
        match piece {
            Piece::Text(text) => {
                for (index, line) in text.split('\n').enumerate() {
                    if index > 0 {
                        tokens.push(Token::Break);
                    }
                    if line.is_empty() {
                        continue;
                    }
                    match tokens.last_mut() {
                        Some(Token::Word(word)) => word.push_str(line),
                        _ => tokens.push(Token::Word(line.to_owned())),
                    }
                }
            }
            Piece::Space => tokens.push(Token::Space),
            Piece::Soft => tokens.push(Token::Soft),
            Piece::Hard => tokens.push(Token::Break),
            Piece::LineStart(_) => {}
        }
    }
}

/// Render one field into the row's token stream, wrapping the cell content in `\multirow` and
/// `\multicolumn` for its spans. A span's structural markup (the `\multicolumn` opening with its
/// sized column spec) is emitted as unbreakable words so reflow never splits it.
fn render_field(
    tokens: &mut Vec<Token>,
    cell: &Cell,
    start: usize,
    span: usize,
    section: &TableContext,
) {
    let mut field = render_cell(cell, start, section);

    let row_span = cell.row_span.max(1);
    if row_span > 1 {
        let prefix = section.plan.aligns.get(start).map_or("", multirow_prefix);
        // `=` sizes the stacked cell to an explicit column width; `*` takes the content's own width.
        let sizing = if section.plan.explicit { "=" } else { "*" };
        glue_prefix(
            &mut field,
            &format!("\\multirow{{{row_span}}}{{{sizing}}}{{{prefix}"),
        );
        glue_suffix(&mut field, "}");
    }
    if span > 1 {
        let spec = multicolumn_spec(cell, start, span, section.plan);
        glue_suffix(&mut field, "}");
        let mut wrapped = vec![
            Token::Word(format!("\\multicolumn{{{span}}}{{{spec}}}{{%")),
            Token::Break,
        ];
        wrapped.append(&mut field);
        field = wrapped;
    }
    tokens.append(&mut field);
}

/// Glue a literal prefix onto a field's first word so it stays unbreakable with the content.
fn glue_prefix(tokens: &mut Vec<Token>, prefix: &str) {
    match tokens.first_mut() {
        Some(Token::Word(word)) => *word = format!("{prefix}{word}"),
        _ => tokens.insert(0, Token::Word(prefix.to_owned())),
    }
}

/// Glue a literal suffix onto a field's last word.
fn glue_suffix(tokens: &mut Vec<Token>, suffix: &str) {
    match tokens.last_mut() {
        Some(Token::Word(word)) => word.push_str(suffix),
        _ => tokens.push(Token::Word(suffix.to_owned())),
    }
}

/// Render a cell's content as layout tokens, wrapping it in a `minipage` when the columns are
/// explicitly sized and the cell is a header cell, holds a block other than a paragraph, or holds
/// a hard line break.
fn render_cell(cell: &Cell, start: usize, section: &TableContext) -> Vec<Token> {
    let stacked_lines = section.plan.sized && !section.plan.explicit;
    let tokens = cell_content(cell, stacked_lines, section.width, section.context);
    let sized_column = section.plan.explicit
        && section
            .plan
            .fractions
            .get(start)
            .is_some_and(|width| *width > 0.0);
    if !sized_column {
        return tokens;
    }
    let hard_break = has_line_break_including_notes(&cell.content);
    let boxed = section.head
        || hard_break
        || cell
            .content
            .iter()
            .any(|block| !matches!(block, Block::Plain(_) | Block::Para(_)));
    if !boxed {
        return tokens;
    }
    minipage(
        section.head,
        column_command(&resolved_align(cell, start, section.plan)),
        tokens,
        hard_break,
    )
}

/// A `minipage` cell box. Header cells sit on the bottom baseline, body cells on the top; `strut`
/// (a hard line break in the cell) ends the content with a `\strut` so its final line keeps its
/// full height.
fn minipage(head: bool, align: &str, mut content: Vec<Token>, strut: bool) -> Vec<Token> {
    let position = if head { "b" } else { "t" };
    let mut tokens = vec![
        Token::Word(format!(
            "\\begin{{minipage}}[{position}]{{\\linewidth}}{align}"
        )),
        Token::Break,
    ];
    while matches!(content.last(), Some(Token::Space | Token::Soft)) {
        content.pop();
    }
    tokens.append(&mut content);
    if strut {
        glue_suffix(&mut tokens, "\\strut");
    }
    if !matches!(tokens.last(), Some(Token::Break)) {
        tokens.push(Token::Break);
    }
    tokens.push(Token::Word("\\end{minipage}".to_owned()));
    tokens
}

/// The column specification inside a `\multicolumn`: a letter class or a sized `p{…}` box, bounded
/// by `@{}` on the table's outer edges.
fn multicolumn_spec(cell: &Cell, start: usize, span: usize, plan: &ColumnPlan) -> String {
    let align = resolved_align(cell, start, plan);
    let lead = if start == 0 { "@{}" } else { "" };
    let trail = if start + span == plan.columns {
        "@{}"
    } else {
        ""
    };
    if plan.sized {
        let pad = 2 * plan.columns.saturating_sub(1);
        let fraction: f64 = plan.fractions.iter().skip(start).take(span).sum();
        let extra = 2 * span.saturating_sub(1);
        format!(
            "{lead}>{{{}\\arraybackslash}}p{{(\\linewidth - {pad}\\tabcolsep) * \\real{{{fraction:.4}}} + {extra}\\tabcolsep}}{trail}",
            column_command(&align)
        )
    } else {
        format!("{lead}{}{trail}", column_letter(&align))
    }
}

/// Render a cell's content to layout tokens: a simple cell flattens to one logical line, split at
/// the soft breaks the wrap mode keeps; a block-level cell renders as stacked blocks.
fn cell_content(
    cell: &Cell,
    stacked_lines: bool,
    width: usize,
    context: Context<'_>,
) -> Vec<Token> {
    let mut context = context;
    context.stacked_lines = stacked_lines;
    let mut tokens = Vec::new();
    if is_simple_cell(cell) {
        if let Some(Block::Plain(inlines) | Block::Para(inlines)) = cell.content.first() {
            let layout = inline_pieces(inlines, width, context);
            push_piece_tokens(&mut tokens, &layout.flatten_pieces(context.wrap));
        }
    } else {
        let text = render_blocks(&cell.content, width, context.with_enum_depth(0));
        push_field_tokens(&mut tokens, &text);
    }
    tokens
}

/// Whether a cell holds at most a single paragraph, so it flattens to one logical line.
fn is_simple_cell(cell: &Cell) -> bool {
    match cell.content.as_slice() {
        [] => true,
        [block] => matches!(block, Block::Plain(_) | Block::Para(_)),
        _ => false,
    }
}

/// Whether a cell is a single paragraph split by a hard line break; such a cell forces the sized
/// table form so its lines can stack.
fn simple_cell_has_break(cell: &Cell) -> bool {
    is_simple_cell(cell) && has_line_break_including_notes(&cell.content)
}

/// Whether blocks hold a hard line break at any depth, notes and image descriptions included.
fn has_line_break_including_notes(blocks: &[Block]) -> bool {
    enum Node<'a> {
        Blocks(&'a [Block]),
        Inlines(&'a [Inline]),
    }
    let mut pending = vec![Node::Blocks(blocks)];
    while let Some(node) = pending.pop() {
        match node {
            Node::Blocks(blocks) => {
                for block in blocks {
                    match block {
                        Block::Plain(inlines)
                        | Block::Para(inlines)
                        | Block::Header(_, _, inlines) => {
                            pending.push(Node::Inlines(inlines));
                        }
                        Block::LineBlock(lines) => {
                            pending.extend(lines.iter().map(|line| Node::Inlines(line)));
                        }
                        Block::BlockQuote(blocks) | Block::Div(_, blocks) => {
                            pending.push(Node::Blocks(blocks));
                        }
                        Block::Figure(_, caption, blocks) => {
                            pending.push(Node::Blocks(&caption.long));
                            pending.push(Node::Blocks(blocks));
                        }
                        Block::BulletList(items) | Block::OrderedList(_, items) => {
                            pending.extend(items.iter().map(|item| Node::Blocks(item)));
                        }
                        Block::DefinitionList(entries) => {
                            for (term, definitions) in entries {
                                pending.push(Node::Inlines(term));
                                pending.extend(definitions.iter().map(|item| Node::Blocks(item)));
                            }
                        }
                        Block::Table(table) => {
                            pending.push(Node::Blocks(&table.caption.long));
                            pending.extend(
                                all_rows(table)
                                    .flat_map(|row| row.cells.iter())
                                    .map(|cell| Node::Blocks(&cell.content)),
                            );
                        }
                        Block::CodeBlock(..) | Block::RawBlock(..) | Block::HorizontalRule => {}
                    }
                }
            }
            Node::Inlines(inlines) => {
                for inline in inlines {
                    match inline {
                        Inline::LineBreak => return true,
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
                        | Inline::Span(_, children) => pending.push(Node::Inlines(children)),
                        Inline::Note(blocks) => pending.push(Node::Blocks(blocks)),
                        Inline::Str(_)
                        | Inline::Code(..)
                        | Inline::Space
                        | Inline::SoftBreak
                        | Inline::Math(..)
                        | Inline::RawInline(..) => {}
                    }
                }
            }
        }
    }
    false
}

/// A cell's effective alignment: its own when set, otherwise its starting column's.
fn resolved_align(cell: &Cell, column: usize, plan: &ColumnPlan) -> Alignment {
    if cell.align == Alignment::AlignDefault {
        plan.aligns
            .get(column)
            .cloned()
            .unwrap_or(Alignment::AlignDefault)
    } else {
        cell.align.clone()
    }
}

/// The column-class letter for an alignment (a default column is left-aligned).
fn column_letter(align: &Alignment) -> &'static str {
    match align {
        Alignment::AlignRight => "r",
        Alignment::AlignCenter => "c",
        _ => "l",
    }
}

/// The paragraph-shaping command for a sized column.
fn column_command(align: &Alignment) -> &'static str {
    match align {
        Alignment::AlignRight => "\\raggedleft",
        Alignment::AlignCenter => "\\centering",
        _ => "\\raggedright",
    }
}

/// The shaping prefix for a `\multirow` cell, set by its column; left and default columns take none.
fn multirow_prefix(align: &Alignment) -> &'static str {
    match align {
        Alignment::AlignCenter => "\\centering\\arraybackslash ",
        Alignment::AlignRight => "\\raggedright\\arraybackslash ",
        _ => "",
    }
}

/// Render a table caption, or return `None` for a table whose caption renders to nothing and that has
/// no identifier (an identifier alone takes an empty caption to carry its label).
fn table_caption(
    table: &Table,
    width: usize,
    context: Context<'_>,
    nested: bool,
) -> Option<String> {
    let context = context.caption();
    let caption = &table.caption;
    let text = inline_pieces(
        &crate::common::caption_inlines(&caption.long),
        width,
        context,
    );
    if table.attr.id.is_empty() && text.flatten().is_empty() {
        return None;
    }
    // The enclosing longtable replaces \caption, so nested captions call the class handler.
    let command = if nested { NESTED_CAPTION } else { "\\caption" };
    let mut pieces = InlineLayout::default();
    pieces.push(Piece::text(command));
    if let Some(short) = short_caption(caption, width, context) {
        pieces.push(Piece::text("["));
        pieces.append(short);
        pieces.push(Piece::text("]"));
    }
    pieces.push(Piece::text("{"));
    pieces.append(text);
    let mut close = String::from("}");
    if !table.attr.id.is_empty() {
        let _ = write!(
            close,
            "\\label{{{}}}",
            super::escaping::cross_reference_label(&table.attr.id)
        );
    }
    if !nested {
        close.push_str("\\tabularnewline");
    }
    pieces.push(Piece::text(close));
    Some(pieces.render(width, context.wrap))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str) -> Token {
        Token::Word(text.to_owned())
    }

    #[test]
    fn kept_soft_breaks_end_only_lines_with_content() {
        let tokens = [
            Token::Soft,
            word("h"),
            Token::Space,
            Token::Soft,
            Token::Space,
            word("&"),
            Token::Space,
            Token::Soft,
            word("j"),
            Token::Soft,
            Token::Soft,
            word(" \\\\"),
        ];
        assert_eq!(
            layout_row(&tokens, usize::MAX, WrapMode::Preserve),
            "h\n&\nj\n \\\\"
        );
    }

    #[test]
    fn piece_text_keeps_its_spaces_and_joins_adjacent_text() {
        let pieces = [
            Piece::text("\\hbox{\\strut "),
            Piece::Space,
            Piece::text("a  b"),
            Piece::text("}"),
            Piece::Soft,
            Piece::text("c\n  d"),
        ];
        let mut tokens = Vec::new();
        push_piece_tokens(&mut tokens, &pieces);
        assert_eq!(
            layout_row(&tokens, 4, WrapMode::Preserve),
            "\\hbox{\\strut  a  b}\nc\n  d"
        );
    }
}
