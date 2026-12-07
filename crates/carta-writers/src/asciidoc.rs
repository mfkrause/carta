//! Render the document model as `AsciiDoc` markup without a trailing newline.

use std::fmt::Write as _;

use carta_ast::{
    Attr, Block, Caption, Cell, Document, Inline, ListAttributes, MathType, Row, Table, Target,
    Text, single_block_inlines, to_plain_text,
};
use carta_core::sections::{merges_into_section, section_heading};
use carta_core::{Result, TocStyle, WrapMode, Writer, WriterOptions, budget};

use crate::common::{
    self, FILL_COLUMN, Piece, RawTrim, RowSpanGrid, display_width, drop_closing_soft_breaks, fill,
    fill_hang, fill_offset, head_rows, is_valid_uri, label_escapes_to, trim_surrounding_space,
};

mod helpers;

use self::helpers::{
    HeadingIds, alignment_operator, blocks_constrained, cell_span, code_block, display_math_block,
    ends_word, escape_text, flush_left, holds_display_math, image_fallback_name, image_options,
    indent, is_autolink_scheme, labeled_block, lift_display_math, ordered_style_line, quote_glyphs,
    reads_as_markup, span_role, starts_word, table_options_line, task_checkbox, url_scheme,
    without_flush_marks,
};

/// Renders a document to `AsciiDoc` markup.
#[derive(Debug, Default, Clone, Copy)]
pub struct AsciidocWriter;

impl Writer for AsciidocWriter {
    fn render_document(&self, document: &Document, options: &WriterOptions) -> Result<String> {
        render_document(document, options, false)
    }

    fn default_template(&self) -> Option<&'static str> {
        Some(include_str!("templates/default.asciidoc"))
    }

    fn body_ends_with_newline(&self) -> bool {
        true
    }

    fn toc_style(&self) -> TocStyle {
        TocStyle::Native
    }
}

/// Renders a document with legacy `AsciiDoc` syntax.
#[derive(Debug, Default, Clone, Copy)]
pub struct AsciidocLegacyWriter;

impl Writer for AsciidocLegacyWriter {
    fn render_document(&self, document: &Document, options: &WriterOptions) -> Result<String> {
        render_document(document, options, true)
    }

    fn default_template(&self) -> Option<&'static str> {
        AsciidocWriter.default_template()
    }

    fn body_ends_with_newline(&self) -> bool {
        true
    }

    fn toc_style(&self) -> TocStyle {
        TocStyle::Native
    }
}

fn render_document(document: &Document, options: &WriterOptions, legacy: bool) -> Result<String> {
    budget::scope(document, || {
        let mut state = State {
            wrap: options.wrap,
            legacy,
            ..State::default()
        };
        let width = options.columns.unwrap_or(FILL_COLUMN);
        let body = state.blocks(&document.blocks, width);
        Ok(body.trim_matches('\n').to_owned())
    })
}

#[derive(Debug, Default)]
struct State {
    /// Set when filled text inside a table would pass the fill width on unbroken lines.
    overflowed: bool,
    bullet_depth: usize,
    ordered_depth: usize,
    definition_depth: usize,
    table_depth: usize,
    wrap: WrapMode,
    legacy: bool,
    /// Inside a block other than a division, where a division's heading opens no section.
    nested: bool,
    heading_ids: HeadingIds,
}

impl State {
    /// Render a block sequence: blocks separated by a single blank line, with empties dropped. An
    /// empty opening paragraph leaves a leading newline, a blank line under the enclosing block's
    /// opening line.
    fn blocks(&mut self, blocks: &[Block], width: usize) -> String {
        let mut out = String::new();
        let mut opens_empty = false;
        for (index, block) in blocks.iter().enumerate() {
            let text = self.block(block, width);
            if text.is_empty() {
                opens_empty |= index == 0 && matches!(block, Block::Plain(_) | Block::Para(_));
                continue;
            }
            if out.is_empty() {
                if opens_empty && !text.starts_with('\n') {
                    out.push('\n');
                }
                out.push_str(&text);
            } else {
                // Blank lines merge, so a block's own leading newline adds no second one.
                out.push_str("\n\n");
                out.push_str(text.trim_start_matches('\n'));
            }
        }
        out
    }

    fn block(&mut self, block: &Block, width: usize) -> String {
        let nested = self.nested;
        self.nested = nested || !matches!(block, Block::Div(..));
        let rendered = self.block_content(block, width);
        self.nested = nested;
        rendered
    }

    fn block_content(&mut self, block: &Block, width: usize) -> String {
        match block {
            Block::Plain(inlines) => self.paragraph(inlines, false, width, 0),
            Block::Para(inlines) => self.paragraph(inlines, true, width, 0),
            Block::Header(level, attr, inlines) => self.header(*level, attr, inlines),
            Block::CodeBlock(attr, text) => {
                let block = code_block(attr, text);
                // Verbatim lines keep column zero under a definition's indent.
                if self.definition_depth == 0 {
                    block
                } else {
                    flush_left(&block)
                }
            }
            Block::RawBlock(format, text) => {
                common::raw_passthrough(format, text, "asciidoc", RawTrim::DropOne)
            }
            Block::BlockQuote(blocks) => {
                let body = self.blocks(blocks, width);
                let trimmed = body.trim_end_matches('\n');
                if blocks
                    .iter()
                    .any(|block| matches!(block, Block::BlockQuote(_)))
                {
                    format!("____\n--\n{trimmed}\n\n--\n____")
                } else if trimmed.is_empty() {
                    "____\n____".to_owned()
                } else {
                    format!("____\n{trimmed}\n____")
                }
            }
            Block::BulletList(items) => self.bullet_list(items, width),
            Block::OrderedList(attrs, items) => self.ordered_list(attrs, items, width),
            Block::DefinitionList(items) => self.definition_list(items, width),
            // The newline keeps a blank line above the rule, even first in a container.
            Block::HorizontalRule => "\n'''''".to_owned(),
            Block::Table(table) => self.table(table, width),
            Block::Figure(attr, caption, blocks) => self.figure(attr, caption, blocks, width),
            Block::Div(attr, blocks) => self.div(attr, blocks, width),
            Block::LineBlock(lines) => self.line_block(lines),
        }
    }

    /// Render a text block. A `guarded` one gets an empty attribute reference in front when its
    /// text would otherwise open a list item or stand as a block attribute line.
    fn paragraph(
        &mut self,
        inlines: &[Inline],
        guarded: bool,
        width: usize,
        initial: usize,
    ) -> String {
        if !holds_display_math(inlines) {
            let mut pieces = self.pieces(inlines);
            if guarded && reads_as_markup(&pieces, self.wrap) {
                pieces.insert(0, Piece::text("{empty}"));
            }
            return self.fill(&pieces, width, initial);
        }
        let mut out = String::new();
        let flush_text = |state: &mut Self, run: &[Inline], out: &mut String| {
            let offset = if out.is_empty() { initial } else { 0 };
            if let Some(rendered) = state.text_segment(run, width, offset) {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&rendered);
            }
        };
        // A blank line would end an enclosing list item, so the math block attaches with `+`.
        let in_list = self.bullet_depth > 0 || self.ordered_depth > 0 || self.definition_depth > 0;
        let math_separator = if in_list { "\n+\n" } else { "\n\n" };
        let mut lifted = Vec::new();
        lift_display_math(inlines, &mut lifted);
        let mut run_start = 0;
        for (index, inline) in lifted.iter().enumerate() {
            let Inline::Math(MathType::DisplayMath, math) = inline else {
                continue;
            };
            flush_text(self, lifted.get(run_start..index).unwrap_or(&[]), &mut out);
            // Text already on the line (a table cell's opening) needs the separator too.
            if !out.is_empty() || initial > 0 {
                out.push_str(math_separator);
            }
            out.push_str(&display_math_block(math, self.legacy));
            run_start = index + 1;
        }
        flush_text(self, lifted.get(run_start..).unwrap_or(&[]), &mut out);
        out
    }

    fn text_segment(&mut self, inlines: &[Inline], width: usize, initial: usize) -> Option<String> {
        let trimmed = trim_surrounding_space(inlines);
        if trimmed.is_empty() {
            return None;
        }
        let pieces = self.pieces(trimmed);
        let rendered = self.fill(&pieces, width, initial);
        (!rendered.is_empty()).then_some(rendered)
    }

    fn header(&mut self, level: i64, attr: &Attr, inlines: &[Inline]) -> String {
        let depth = usize::try_from(level.max(0))
            .unwrap_or(usize::MAX)
            .saturating_add(1);
        budget::charge(depth);
        if budget::exhausted() {
            return String::new();
        }
        let equals = "=".repeat(depth);
        let mut pieces = self.pieces(inlines);
        // The title ends its own line, so preserved closing line breaks print nothing.
        if self.wrap == WrapMode::Preserve {
            drop_closing_soft_breaks(&mut pieces);
        }
        // A section title is a single line: it is never reflowed, and its spaces print as given.
        let pieces: Vec<Piece> = pieces
            .into_iter()
            .map(|piece| match piece {
                Piece::Space | Piece::Soft => Piece::text(" "),
                other => other,
            })
            .collect();
        let text = fill(&pieces, usize::MAX, WrapMode::Auto);
        let heading = format!("{equals} {text}");
        let default_id = self.heading_ids.claim(&to_plain_text(inlines));
        if !attr.id.is_empty() && attr.id != default_id {
            format!("[[{}]]\n{heading}", attr.id)
        } else {
            heading
        }
    }

    fn line_block(&mut self, lines: &[Vec<Inline>]) -> String {
        let body: Vec<String> = lines
            .iter()
            .map(|line| fill_hang(&self.pieces(line), usize::MAX, self.wrap))
            .collect();
        format!("[verse]\n--\n{}\n--", body.join("\n"))
    }

    fn div(&mut self, attr: &Attr, blocks: &[Block], width: usize) -> String {
        let Some((label, fence)) = labeled_block(attr) else {
            if let Some(section) = self.section(attr, blocks, width) {
                return section;
            }
            return anchored(&attr.id, self.blocks(blocks, width));
        };
        let (title, content) = match blocks {
            [Block::Div(title_attr, title), rest @ ..]
                if title_attr.classes.first().map(Text::as_str) == Some("title") =>
            {
                (title.as_slice(), rest)
            }
            _ => (&[][..], blocks),
        };
        let mut out = format!("[{label}]\n");
        // A title that only repeats the label adds nothing.
        let repeats_label = to_plain_text(single_block_inlines(title))
            .trim()
            .eq_ignore_ascii_case(label);
        let title = self.blocks(title, width);
        if !title.is_empty() && !repeats_label {
            let _ = writeln!(out, ".{title}");
        }
        let _ = writeln!(out, "{fence}");
        let body = self.blocks(content, width);
        if !body.is_empty() {
            let _ = writeln!(out, "{}", body.trim_end_matches('\n'));
        }
        out.push_str(fence);
        anchored(&attr.id, out)
    }

    /// Render a division that opens a section, whose identifier then names its heading; `None` for
    /// any other division. At the top level that is a division that becomes its heading's section;
    /// inside other blocks, a section division led by its heading.
    fn section(&mut self, attr: &Attr, blocks: &[Block], width: usize) -> Option<String> {
        let (Block::Header(level, heading, inlines), rest) = blocks.split_first()? else {
            return None;
        };
        let opens = if self.nested {
            section_heading(attr, blocks).is_some()
                && (heading.id.is_empty() || heading.id == attr.id)
        } else {
            merges_into_section(attr, blocks)
        };
        if !opens {
            return None;
        }
        let id = if heading.id.is_empty() {
            &attr.id
        } else {
            &heading.id
        };
        let heading = Attr {
            id: id.clone(),
            ..heading.as_ref().clone()
        };
        let heading = self.header(*level, &heading, inlines);
        let rest = self.blocks(rest, width).trim_start_matches('\n').to_owned();
        Some(
            [heading, rest]
                .into_iter()
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join("\n\n"),
        )
    }

    fn figure(&mut self, attr: &Attr, caption: &Caption, blocks: &[Block], width: usize) -> String {
        let block_image = match blocks {
            [Block::Plain(inlines) | Block::Para(inlines)] => match inlines.as_slice() {
                [Inline::Image(image_attr, alt, target)] => Some((image_attr, alt, target)),
                _ => None,
            },
            _ => None,
        };
        let Some((image_attr, alt, target)) = block_image else {
            return anchored(&attr.id, self.blocks(blocks, width));
        };
        let mut out = String::new();
        if let Some(text) = render_caption(caption, self, width) {
            let _ = writeln!(out, ".{text}");
        }
        if !attr.id.is_empty() {
            let _ = writeln!(out, "[#{}]", attr.id);
        }
        let mut pieces = Vec::new();
        self.image("image::", image_attr, alt, target, &mut pieces);
        out.push_str(&self.fill(&pieces, width, 0));
        out
    }

    fn bullet_list(&mut self, items: &[Vec<Block>], width: usize) -> String {
        self.bullet_depth = self.bullet_depth.saturating_add(1);
        let marker = "*".repeat(self.bullet_depth);
        let rendered = self.list_items(items, &marker, None, true, width);
        self.bullet_depth = self.bullet_depth.saturating_sub(1);
        rendered
    }

    fn ordered_list(
        &mut self,
        attrs: &ListAttributes,
        items: &[Vec<Block>],
        width: usize,
    ) -> String {
        self.ordered_depth = self.ordered_depth.saturating_add(1);
        let marker = ".".repeat(self.ordered_depth);
        let style_line = ordered_style_line(attrs);
        let rendered = self.list_items(items, &marker, style_line, false, width);
        self.ordered_depth = self.ordered_depth.saturating_sub(1);
        rendered
    }

    /// Render the items of a bullet or ordered list. `marker` is the depth-repeated leading marker;
    /// `style` is an optional attribute line (`[arabic]`, …) emitted once before the items.
    fn list_items(
        &mut self,
        items: &[Vec<Block>],
        marker: &str,
        style: Option<String>,
        task_markers: bool,
        width: usize,
    ) -> String {
        let rendered: Vec<String> = items
            .iter()
            .map(|item| self.list_item(item, marker, task_markers, width))
            .collect();
        let body = rendered.join("\n");
        match style {
            Some(line) => format!("{line}\n{body}"),
            None => body,
        }
    }

    fn list_item(
        &mut self,
        item: &[Block],
        marker: &str,
        task_markers: bool,
        width: usize,
    ) -> String {
        // Display math opening the item is a block of its own, which cannot share the marker line.
        let opens_paragraph = |block: Option<&Block>| {
            matches!(
                block,
                Some(Block::Plain(inlines) | Block::Para(inlines)) if !opens_with_display_math(inlines)
            )
        };
        let mut rest = item;
        let mut out = format!("{marker} {{blank}}");
        while opens_paragraph(rest.first())
            && let Some((block, tail)) = rest.split_first()
            && let Block::Plain(inlines) | Block::Para(inlines) = block
        {
            let initial = marker.len() + 1;
            let checkbox = (task_markers && !self.legacy)
                .then(|| task_checkbox(block))
                .flatten();
            let text = if let Some((box_marker, rest)) = checkbox {
                let mut body = vec![
                    Inline::RawInline(carta_ast::Format("asciidoc".into()), box_marker.into()),
                    Inline::Space,
                ];
                body.extend(rest);
                self.paragraph(&body, false, width, initial)
            } else {
                let guarded = matches!(block, Block::Para(_));
                self.paragraph(inlines, guarded, width, initial)
            };
            rest = tail;
            out = format!("{marker} {text}");
            // An empty paragraph gives the marker line to the paragraph after it.
            if !(text.is_empty() && opens_paragraph(rest.first())) {
                break;
            }
        }
        let mut continued = false;
        for block in rest {
            let rendered = self.block(block, width);
            if matches!(block, Block::BulletList(_) | Block::OrderedList(..)) {
                // A continued block ends in a blank line, which a list style line replaces.
                let styled = match block {
                    Block::OrderedList(attrs, _) => ordered_style_line(attrs).is_some(),
                    _ => false,
                };
                out.push_str(if continued && !styled { "\n\n" } else { "\n" });
                continued = false;
            } else {
                out.push_str("\n+");
                continued = !opens_paragraph_with_display_math(block);
                // An empty block keeps its continuation line.
                if rendered.is_empty() {
                    continue;
                }
                out.push('\n');
            }
            out.push_str(&rendered);
        }
        out.truncate(out.trim_end_matches('\n').len());
        out
    }

    fn definition_list(
        &mut self,
        items: &[(Vec<Inline>, Vec<Vec<Block>>)],
        width: usize,
    ) -> String {
        self.definition_depth = self.definition_depth.saturating_add(1);
        // Alternating markers keep a nested list apart from the one that holds it.
        let marker = if self.definition_depth % 2 == 1 {
            "::"
        } else {
            ";;"
        };
        let mut entries = Vec::new();
        for (term, definitions) in items {
            // A term holds one line, so it never breaks.
            let mut pieces = self.pieces(term);
            pieces.push(Piece::text(marker));
            let mut entry = self.fill_with(&pieces, width, 0, WrapMode::None);
            let body = self.definition_body(definitions, width);
            if !body.is_empty() {
                let _ = write!(entry, "\n{body}");
            }
            entries.push(entry);
        }
        self.definition_depth = self.definition_depth.saturating_sub(1);
        let list = entries.join("\n");
        if self.definition_depth == 0 {
            without_flush_marks(&list)
        } else {
            list
        }
    }

    /// Render a term's definitions as one run of blocks indented two columns, opening every block
    /// after the first with a `+` continuation line, which stays even when the block is empty.
    fn definition_body(&mut self, definitions: &[Vec<Block>], width: usize) -> String {
        let body_width = width.saturating_sub(2);
        let mut lines: Vec<String> = Vec::new();
        for (index, block) in definitions.iter().flatten().enumerate() {
            let text = self.block(block, body_width);
            if index > 0 {
                lines.push("+".to_owned());
            }
            if !text.is_empty() {
                lines.push(text);
            }
        }
        indent(&lines.join("\n"), "  ")
    }

    fn table(&mut self, table: &Table, width: usize) -> String {
        let columns = table.col_specs.len();
        let header_rows: Vec<&Row> = head_rows(table).iter().collect();
        let has_footer = !table.foot.rows.is_empty();
        let mut out = String::new();
        if let Some(caption) = render_caption(&table.caption, self, width) {
            let _ = writeln!(out, ".{caption}");
        }
        out.push_str(&table_options_line(
            table,
            !header_rows.is_empty(),
            has_footer,
        ));
        self.table_depth = self.table_depth.saturating_add(1);
        let separator = self.cell_separator();
        let _ = write!(out, "\n{separator}===");
        let enclosing_overflow = std::mem::take(&mut self.overflowed);
        let mut overflowed = false;
        let mut grid = RowSpanGrid::new(columns);
        let rows = header_rows
            .iter()
            .copied()
            .chain(
                table
                    .bodies
                    .iter()
                    .flat_map(|body| body.head.iter().chain(body.body.iter())),
            )
            .chain(table.foot.rows.iter());
        let measured = self.wrap == WrapMode::Auto;
        let mut rendered = Vec::new();
        for row in rows {
            let text = self.table_row(row, &mut grid, width);
            overflowed =
                overflowed || self.overflowed || (measured && exceeds_width(&text, 0, width));
            self.overflowed = false;
            rendered.push(text);
        }
        self.overflowed = enclosing_overflow || overflowed;
        // Rows too wide for one line stand apart, except next to the header and footer rows.
        let spaced = overflowed && measured;
        let first_spaced = usize::from(!header_rows.is_empty());
        let last_spaced = rendered.len().saturating_sub(usize::from(has_footer));
        for (index, row) in rendered.iter().enumerate() {
            out.push('\n');
            if spaced && index > first_spaced && index < last_spaced && !out.ends_with("\n\n") {
                out.push('\n');
            }
            out.push_str(row);
        }
        let _ = write!(out, "\n{separator}===");
        self.table_depth = self.table_depth.saturating_sub(1);
        out
    }

    /// The cell separator of the table being written: a table inside a cell takes `!` so that its
    /// cells do not end the cell that holds it.
    fn cell_separator(&self) -> char {
        if self.table_depth > 1 { '!' } else { '|' }
    }

    /// Lay out a row's cells on shared lines: a cell that would push its opening word past `width`
    /// starts a new line, and a cell after block content starts after a blank line.
    fn table_row(&mut self, row: &Row, grid: &mut RowSpanGrid, width: usize) -> String {
        let mut line = String::new();
        let mut column: usize = 0;
        for (index, (_, cell)) in grid.place(&row.cells).into_iter().enumerate() {
            let cell = self.table_cell(cell);
            if index > 0 {
                if line.ends_with('\n') {
                    line.push('\n');
                    column = 0;
                } else if self.wrap == WrapMode::Auto
                    && column + 1 + display_width(&cell.opening) + cell.leading_width > width
                {
                    line.push('\n');
                    column = 0;
                    self.overflowed = true;
                } else {
                    line.push(' ');
                    column = column.saturating_add(1);
                }
            }
            let initial = column.saturating_add(display_width(&cell.opening));
            let body = match cell.content {
                CellContent::Text(pieces) => self.fill(&pieces, width, initial),
                CellContent::Math(inlines) => self.paragraph(inlines, false, width, initial),
                CellContent::Blocks(blocks) => {
                    let body = self.blocks(blocks, width);
                    let body = body.trim_end_matches('\n');
                    if body.is_empty() {
                        String::new()
                    } else {
                        format!("\n{body}\n")
                    }
                }
            };
            let rendered = format!("{}{body}", cell.opening);
            column = match rendered.rsplit_once('\n') {
                Some((_, last)) => display_width(last),
                None => column.saturating_add(display_width(&rendered)),
            };
            line.push_str(&rendered);
        }
        line
    }

    /// Prepare a cell: its opening (span, alignment, and style markers with the separator), the
    /// width of the first word that must share the opening's line, and the content to lay out.
    fn table_cell<'c>(&mut self, cell: &'c Cell) -> PreparedCell<'c> {
        let mut opening = String::new();
        let span = cell_span(cell);
        if !span.is_empty() {
            opening.push_str(&span);
            opening.push('+');
        }
        if let Some(operator) = alignment_operator(&cell.align) {
            opening.push(operator);
        }
        let inlines = match cell.content.as_slice() {
            [] => &[][..],
            [Block::Plain(inlines) | Block::Para(inlines)] => inlines.as_slice(),
            blocks => {
                opening.push('a');
                opening.push(self.cell_separator());
                return PreparedCell {
                    opening,
                    leading_width: 0,
                    content: CellContent::Blocks(blocks),
                };
            }
        };
        opening.push(self.cell_separator());
        if holds_display_math(inlines) {
            let mut lifted = Vec::new();
            lift_display_math(inlines, &mut lifted);
            let text_end = lifted
                .iter()
                .position(|inline| matches!(inline, Inline::Math(MathType::DisplayMath, _)))
                .unwrap_or(lifted.len());
            let leading = self.pieces(trim_surrounding_space(
                lifted.get(..text_end).unwrap_or(&[]),
            ));
            return PreparedCell {
                opening,
                leading_width: leading_word_width(&leading),
                content: CellContent::Math(inlines),
            };
        }
        let pieces = self.pieces(inlines);
        PreparedCell {
            opening,
            leading_width: leading_word_width(&pieces),
            content: CellContent::Text(pieces),
        }
    }

    /// Fill `pieces` from column `initial`. Inside a table, notes in `overflowed` whether the text
    /// laid out on unbroken lines would pass `width`.
    fn fill(&mut self, pieces: &[Piece], width: usize, initial: usize) -> String {
        self.fill_with(pieces, width, initial, self.wrap)
    }

    /// Fill `pieces` as [`Self::fill`] does, under `wrap` rather than the document's wrap mode.
    fn fill_with(
        &mut self,
        pieces: &[Piece],
        width: usize,
        initial: usize,
        wrap: WrapMode,
    ) -> String {
        if self.table_depth > 0 && self.wrap == WrapMode::Auto && !self.overflowed {
            let unbroken = fill_offset(pieces, width, initial, WrapMode::None);
            self.overflowed = exceeds_width(&unbroken, initial, width);
        }
        fill_offset(pieces, width, initial, wrap)
    }

    fn pieces(&mut self, inlines: &[Inline]) -> Vec<Piece> {
        let mut out = Vec::new();
        self.push_inlines(inlines, &mut out);
        out
    }

    /// Render a run of inlines. An inline that ends a word pairs with the next one, whose markup
    /// then joins it; the inline after a pair looks only ahead, unless the pair's last character
    /// keeps a constrained marker from opening.
    fn push_inlines(&mut self, inlines: &[Inline], out: &mut Vec<Piece>) {
        let mut paired = false;
        let mut after_pair: Option<&Inline> = None;
        for (index, inline) in inlines.iter().enumerate() {
            let behind = after_pair.is_some_and(|previous| {
                ends_word(previous)
                    && last_character(out)
                        .is_some_and(|last| blocks_constrained(previous, last, inline))
            });
            let joined = paired || behind || starts_word(inlines.get(index + 1));
            self.inline(inline, joined, out);
            if paired {
                paired = false;
                after_pair = Some(inline);
            } else {
                paired = ends_word(inline);
                after_pair = None;
            }
        }
    }

    /// Render one inline; `joined` asks for the unconstrained markers that hold inside a word.
    fn inline(&mut self, inline: &Inline, joined: bool, out: &mut Vec<Piece>) {
        let text = match inline {
            Inline::Str(text) => escape_text(text, self.table_depth > 0),
            Inline::Emph(inlines) => {
                self.emphasis(inlines, joined, out);
                return;
            }
            Inline::Strong(inlines) => {
                let marker = if joined { "**" } else { "*" };
                self.phrase(inlines, marker, marker, out);
                return;
            }
            Inline::Strikeout(inlines) => {
                self.phrase(inlines, "[line-through]#", "#", out);
                return;
            }
            Inline::Underline(inlines) => {
                self.phrase(inlines, "[.underline]#", "#", out);
                return;
            }
            Inline::SmallCaps(inlines) => {
                self.phrase(inlines, "[smallcaps]#", "#", out);
                return;
            }
            Inline::Superscript(inlines) => {
                self.phrase(inlines, "^", "^", out);
                return;
            }
            Inline::Subscript(inlines) => {
                self.phrase(inlines, "~", "~", out);
                return;
            }
            Inline::Quoted(kind, inlines) => {
                let (open, close) = quote_glyphs(kind, self.legacy);
                self.wrapped(inlines, open, close, out);
                return;
            }
            Inline::Cite(_, inlines) => {
                self.push_inlines(inlines, out);
                return;
            }
            Inline::Code(_, text) => {
                let code = if self.legacy {
                    text.replace('`', "\\'")
                } else {
                    escape_text(text, self.table_depth > 0)
                };
                format!("`{code}`")
            }
            Inline::Space => {
                out.push(Piece::Space);
                return;
            }
            Inline::SoftBreak => {
                out.push(Piece::Soft);
                return;
            }
            Inline::LineBreak => {
                out.push(Piece::text(" +"));
                out.push(Piece::Hard);
                return;
            }
            Inline::Math(_, text) => {
                if self.legacy {
                    format!("latexmath:[${text}$]")
                } else {
                    format!("latexmath:[{text}]")
                }
            }
            Inline::RawInline(format, text) => {
                let rendered = common::raw_passthrough(format, text, "asciidoc", RawTrim::DropOne);
                if !rendered.is_empty() {
                    out.push(Piece::text(rendered));
                }
                return;
            }
            Inline::Link(_, inlines, target) => {
                self.link(inlines, target, out);
                return;
            }
            Inline::Image(attr, inlines, target) => {
                self.image("image:", attr, inlines, target, out);
                return;
            }
            Inline::Span(attr, inlines) => {
                match span_role(attr) {
                    Some(role) => {
                        let marker = if joined { "##" } else { "#" };
                        self.wrapped(inlines, &format!("{role}{marker}"), marker, out);
                    }
                    None => out.append(&mut self.pieces(inlines)),
                }
                return;
            }
            Inline::Note(blocks) => {
                self.note(blocks, out);
                return;
            }
        };
        out.push(Piece::text(text));
    }

    /// Render emphasis. Emphasis around nothing but strong text goes inside it, since a closing `_`
    /// right before `*` keeps the strong markers from being read.
    fn emphasis(&mut self, inlines: &[Inline], joined: bool, out: &mut Vec<Piece>) {
        if let [Inline::Strong(inner)] = inlines {
            let marker = if joined { "**" } else { "*" };
            let mut content = Vec::new();
            self.emphasis(inner, false, &mut content);
            enclose(content, marker, marker, out);
        } else {
            let marker = if joined { "__" } else { "_" };
            self.phrase(inlines, marker, marker, out);
        }
    }

    /// Render phrase markup, whose markers cannot touch a space: see [`enclose`].
    fn phrase(&mut self, inlines: &[Inline], open: &str, close: &str, out: &mut Vec<Piece>) {
        let content = self.pieces(inlines);
        enclose(content, open, close, out);
    }

    /// Render an inline sequence between `open` and `close` delimiters. The delimiters fuse to the
    /// adjacent words, and spaces inside the sequence stay wrap points.
    fn wrapped(&mut self, inlines: &[Inline], open: &str, close: &str, out: &mut Vec<Piece>) {
        out.push(Piece::text(open));
        out.append(&mut self.pieces(inlines));
        out.push(Piece::text(close));
    }

    /// Emit an image macro, `prefix` being `image:` or `image::`. The alt text fills like a link
    /// label, edge spaces included; an image with no alt text shows its target's name.
    fn image(
        &mut self,
        prefix: &str,
        attr: &Attr,
        alt: &[Inline],
        target: &Target,
        out: &mut Vec<Piece>,
    ) {
        let open = format!("{prefix}{}[", target.url);
        let options = image_options(attr, target);
        if alt.is_empty() || matches!(alt, [Inline::Str(text)] if text.is_empty()) {
            let mut parts = vec![image_fallback_name(target)];
            parts.extend(options);
            out.push(Piece::text(format!("{open}{}]", parts.join(","))));
        } else {
            let mut close = String::new();
            for option in options {
                let _ = write!(close, ",{option}");
            }
            close.push(']');
            self.wrapped(alt, &open, &close, out);
        }
    }

    /// Emit a link, keeping the label's internal spaces as wrap points so a long label can break
    /// across lines while the macro's opening (`url[`) and closing (`]`) stay fused to the adjacent
    /// label words.
    fn link(&mut self, inlines: &[Inline], target: &Target, out: &mut Vec<Piece>) {
        let url = &target.url;
        let shown = url.strip_prefix("mailto:").unwrap_or(url);
        if let [Inline::Str(text)] = inlines
            && label_escapes_to(text, shown)
        {
            out.push(Piece::text(shown.to_owned()));
            return;
        }
        let prefix = if url_scheme(url).is_some_and(is_autolink_scheme) && is_valid_uri(url, false)
        {
            ""
        } else {
            "link:"
        };
        self.wrapped(inlines, &format!("{prefix}{url}["), "]", out);
    }

    fn note(&mut self, blocks: &[Block], out: &mut Vec<Piece>) {
        match blocks {
            [Block::Plain(inlines) | Block::Para(inlines)] => {
                out.push(Piece::text("footnote:["));
                out.extend(self.pieces(inlines));
                out.push(Piece::text("]"));
            }
            _ => out.push(Piece::text("[multiblock footnote omitted]")),
        }
    }
}

/// Put `open` and `close` around rendered content. Spacing that opens or closes the content, also
/// from markup nested in it, moves outside the markers: the leading run before them, the trailing
/// run after. The trailing run also takes the newline of a closing line break, whose ` +` stays
/// inside.
fn enclose(content: Vec<Piece>, open: &str, close: &str, out: &mut Vec<Piece>) {
    let is_space = |piece: &Piece| matches!(piece, Piece::Space | Piece::Soft);
    let start = content
        .iter()
        .position(|piece| !is_space(piece))
        .unwrap_or(content.len());
    let end = content
        .iter()
        .rposition(|piece| !is_space(piece) && !matches!(piece, Piece::Hard))
        .map_or(start, |last| last + 1);
    let mut pieces = content.into_iter();
    out.extend(pieces.by_ref().take(start));
    out.push(Piece::text(open));
    out.extend(pieces.by_ref().take(end.saturating_sub(start)));
    out.push(Piece::text(close));
    out.extend(pieces);
}

/// The last character of the text written so far.
fn last_character(pieces: &[Piece]) -> Option<char> {
    match pieces.last()? {
        Piece::Text(text) => text.chars().next_back(),
        Piece::Space | Piece::Soft | Piece::Hard | Piece::LineStart(_) => None,
    }
}

/// Put a block anchor line above `body`; an empty identifier leaves the body as it is.
fn anchored(id: &str, body: String) -> String {
    if id.is_empty() {
        body
    } else if body.is_empty() {
        format!("[[{id}]]")
    } else {
        format!("[[{id}]]\n{body}")
    }
}

/// Render a caption's blocks, flattened to one run of text, to a title body, or `None` when the
/// caption is empty. The first line is laid out as if one column (the leading `.`) is already consumed.
fn render_caption(caption: &Caption, state: &mut State, width: usize) -> Option<String> {
    let inlines = crate::common::caption_inlines(&caption.long);
    if inlines.is_empty() {
        return None;
    }
    let pieces = state.pieces(&inlines);
    Some(state.fill(&pieces, width, 1))
}

/// A table cell ready to lay out: `opening` holds its markers and separator, and `leading_width` is
/// the width of the first word, which shares the opening's line.
struct PreparedCell<'c> {
    opening: String,
    leading_width: usize,
    content: CellContent<'c>,
}

enum CellContent<'c> {
    /// Inline text filled after the opening.
    Text(Vec<Piece>),
    /// Inline text holding display math, which stands as blocks within the cell.
    Math(&'c [Inline]),
    /// Block content of an `a`-style cell, starting on the line after the opening.
    Blocks(&'c [Block]),
}

/// The width of the word that opens `pieces`: the text before the first break or space.
fn leading_word_width(pieces: &[Piece]) -> usize {
    pieces
        .iter()
        .skip_while(|piece| matches!(piece, Piece::Space | Piece::Soft))
        .map_while(|piece| match piece {
            Piece::Text(text) => Some(display_width(text)),
            Piece::LineStart(_) => Some(0),
            Piece::Space | Piece::Soft | Piece::Hard => None,
        })
        .sum()
}

/// Whether some line of `text`, whose first line starts `initial` columns in, passes `width`.
fn exceeds_width(text: &str, initial: usize, width: usize) -> bool {
    text.split('\n').enumerate().any(|(index, line)| {
        let start = if index == 0 { initial } else { 0 };
        start.saturating_add(display_width(line)) > width
    })
}

/// Whether `block` is a text block whose first inline past spacing is display math.
fn opens_paragraph_with_display_math(block: &Block) -> bool {
    match block {
        Block::Plain(inlines) | Block::Para(inlines) => opens_with_display_math(inlines),
        _ => false,
    }
}

/// Whether the first inline past spacing is display math.
fn opens_with_display_math(inlines: &[Inline]) -> bool {
    matches!(
        inlines
            .iter()
            .find(|inline| !matches!(inline, Inline::Space | Inline::SoftBreak)),
        Some(Inline::Math(MathType::DisplayMath, _))
    )
}

#[cfg(test)]
mod tests;
