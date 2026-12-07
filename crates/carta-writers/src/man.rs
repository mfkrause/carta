//! Render roff source for the `man` macro package.

use std::fmt::Write as _;

use carta_ast::{
    Alignment, Block, Caption, ColWidth, Document, Format, Inline, ListAttributes, MathType,
    QuoteType, Row, Table, Target,
};
use carta_core::{Result, WrapMode, Writer, WriterOptions};

use crate::common::normalized_table;
use crate::common::{
    FILL_COLUMN, GridSlot, NoteOrder, RowSpanGrid, clean_prefix_len, display_width,
    is_known_scheme, is_valid_uri, label_escapes_to, ordered_marker, simple_table_rows,
    word_line_metrics,
};

/// Renders a document to roff man source (no trailing newline).
#[derive(Debug, Default, Clone, Copy)]
pub struct ManWriter;

impl Writer for ManWriter {
    fn render_document(&self, document: &Document, options: &WriterOptions) -> Result<String> {
        let render = |note_order| {
            let mut state = State {
                notes: Vec::new(),
                note_order,
                width: options.columns.unwrap_or(FILL_COLUMN),
                wrap: options.wrap,
                options,
                table_cell: false,
            };
            let body = state.blocks(&document.blocks);
            (state, body)
        };
        let (mut state, mut out) = render(NoteOrder::default());
        if let Some(plan) = state.note_order.plan(state.notes.len()) {
            (state, out) = render(plan);
        }
        let notes = state.note_order.arrange(state.notes);
        if !notes.is_empty() {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(".SH NOTES");
            for (index, note) in notes.iter().enumerate() {
                let _ = write!(out, "\n.SS [{}]", index + 1);
                if !note.is_empty() {
                    out.push('\n');
                    out.push_str(note);
                }
            }
        }
        Ok(out.trim_end_matches('\n').to_owned())
    }

    fn default_template(&self) -> Option<&'static str> {
        Some(include_str!("templates/default.man"))
    }

    fn flatten_block_metadata(&self) -> bool {
        true
    }
}

/// Writer state threaded through the render: the accumulated footnote bodies, in reference order,
/// the fill column that bounds wrapped prose, and the paragraph layout mode that governs whether
/// filled text wraps to that column.
#[derive(Debug)]
struct State<'a> {
    notes: Vec<String>,
    note_order: NoteOrder,
    width: usize,
    wrap: WrapMode,
    options: &'a WriterOptions,
    table_cell: bool,
}

/// The active font attributes, rendered to a `\f[..]` selector. Each emphasis inline pushes its
/// attribute; the selector is computed from whichever are currently active.
#[derive(Debug, Clone, Copy, Default)]
struct Font {
    bold: bool,
    italic: bool,
    mono: bool,
}

impl Font {
    /// The roff font selector for this combination: a leading `C` for monospace, then `B`/`I` for the
    /// active weight and slant, falling back to `R` when neither applies.
    fn code(self) -> String {
        let mut weight = String::new();
        if self.bold {
            weight.push('B');
        }
        if self.italic {
            weight.push('I');
        }
        if self.mono {
            let tail = if weight.is_empty() { "R" } else { &weight };
            format!("C{tail}")
        } else if weight.is_empty() {
            "R".to_owned()
        } else {
            weight
        }
    }
}

/// One unit of laid-out inline content. Text fragments carry their rendered (escaped) form alongside
/// the visible column width used for wrapping, so multi-byte escapes and font selectors do not distort
/// the fill. A `Control` fragment is a run of whole request lines (a link or a forced break) that
/// interrupts the filled flow. A `Display` fragment is one display equation's rendered content, which
/// is set off in its own relative-indent group on its own line. A `Raw` fragment is passthrough roff,
/// filled like text but never escaped.
#[derive(Debug, Clone)]
enum Fragment {
    Text { rendered: String, width: usize },
    Raw(String),
    Space,
    Control(String),
    Display(String),
}

impl State<'_> {
    /// Render a block sequence at the top level or inside an indent group. A paragraph is preceded by
    /// `.PP` unless it immediately follows a heading; every other block carries its own leading
    /// request, so blocks are newline-joined.
    fn blocks(&mut self, items: &[Block]) -> String {
        let mut out = String::new();
        let mut previous_is_header = false;
        for item in items {
            let piece = self.block(item, previous_is_header);
            if piece.is_empty() {
                previous_is_header = matches!(item, Block::Header(..));
                continue;
            }
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&piece);
            previous_is_header = matches!(item, Block::Header(..));
        }
        out
    }

    fn block(&mut self, value: &Block, suppress_para_marker: bool) -> String {
        match value {
            Block::Plain(items) => self.fill_inlines(items),
            Block::Para(items) => {
                let body = self.fill_inlines(items);
                if suppress_para_marker {
                    body
                } else {
                    let request = if self.table_cell { ".sp" } else { ".PP" };
                    if body.is_empty() {
                        request.to_owned()
                    } else {
                        format!("{request}\n{body}")
                    }
                }
            }
            Block::Header(level, _, items) => self.header(*level, items),
            Block::CodeBlock(attributes, text) => {
                let paragraph = if self.table_cell { ".br" } else { ".IP" };
                format!(
                    "{paragraph}\n{}",
                    code_block(attributes, text, self.options)
                )
            }
            Block::RawBlock(format, text) => raw_passthrough(format, text),
            Block::BlockQuote(items) => self.block_quote(items),
            Block::BulletList(items) => self.bullet_list(items),
            Block::OrderedList(attrs, items) => self.ordered_list(attrs, items),
            Block::DefinitionList(items) => self.definition_list(items),
            Block::HorizontalRule => ".PP\n   *   *   *   *   *".to_owned(),
            Block::LineBlock(lines) => self.line_block(lines),
            Block::Table(table) => self.table(table),
            Block::Figure(_, caption, items) => self.figure(caption, items),
            Block::Div(_, items) => self.blocks(items),
        }
    }

    fn header(&mut self, level: i64, items: &[Inline]) -> String {
        let text = self.inline_run(items, false);
        if level <= 1 {
            format!(".SH {text}")
        } else {
            format!(".SS {text}")
        }
    }

    fn block_quote(&mut self, items: &[Block]) -> String {
        let body = self.blocks(items);
        let (open, close) = if self.table_cell {
            (".br\n.in +7n", ".br\n.in -7n")
        } else {
            (".RS", ".RE")
        };
        if body.is_empty() {
            format!("{open}\n{close}")
        } else {
            format!("{open}\n{body}\n{close}")
        }
    }

    fn line_block(&mut self, lines: &[Vec<Inline>]) -> String {
        let mut out = String::from(if self.table_cell { ".sp\n" } else { ".PP\n" });
        for (index, line) in lines.iter().enumerate() {
            if index > 0 {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str(if self.table_cell {
                    ".br\n"
                } else {
                    ".PD 0\n.P\n.PD\n"
                });
            }
            let fragments = self.fragments(line, Font::default());
            out.push_str(&fill(&fragments, self.width, true, self.wrap));
        }
        out
    }

    fn bullet_list(&mut self, items: &[Vec<Block>]) -> String {
        let mut out = String::new();
        for item in items {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&self.list_item("\\(bu", false, 2, item));
        }
        out
    }

    fn ordered_list(&mut self, attrs: &ListAttributes, items: &[Vec<Block>]) -> String {
        let markers = ordered_markers(attrs, items.len());
        let mut out = String::new();
        for (marker, item) in markers.iter().zip(items) {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&self.list_item(marker, true, 4, item));
        }
        out
    }

    /// Renders a list marker and its body. A numbered marker is quoted, and the first block of a
    /// numbered item follows the marker line whatever its kind.
    fn list_item(
        &mut self,
        marker: &str,
        numbered: bool,
        relative: usize,
        item: &[Block],
    ) -> String {
        let field = visible_width(marker) + 1;
        if self.table_cell {
            // Tagged paragraph macros end the text diversion used by a table cell.
            let marker = marker.replace(' ', "\\ ");
            let body = self.list_body(item, Some(relative), false);
            let body = if body.is_empty() {
                String::new()
            } else {
                format!("\n{body}")
            };
            return format!(
                ".br\n.in +{field}n\n.ti -{field}n\n{marker}\\~{body}\n.br\n.in -{field}n"
            );
        }
        let head = if numbered {
            format!(".IP \"{marker}\" {field}")
        } else {
            format!(".IP {marker} {field}")
        };
        let body = self.list_body(item, Some(relative), numbered);
        if body.is_empty() {
            head
        } else {
            format!("{head}\n{body}")
        }
    }

    /// Renders an item's blocks. The first block follows the marker line directly when it is text or
    /// when `leads` says so; the blocks after it nest in a relative indent.
    fn list_body(&mut self, items: &[Block], relative: Option<usize>, leads: bool) -> String {
        let Some((first, rest)) = items.split_first() else {
            return String::new();
        };
        let starts_with_text = leads || matches!(first, Block::Plain(_) | Block::Para(_));
        let mut out = if starts_with_text {
            self.block(first, true)
        } else {
            String::new()
        };
        let continuation = if starts_with_text { rest } else { items };
        let body = self.blocks(continuation);
        if !body.is_empty() {
            if !out.is_empty() {
                out.push('\n');
            }
            if self.table_cell {
                out.push_str(&body);
            } else {
                let indent = relative.map_or_else(String::new, |width| format!(" {width}"));
                let _ = write!(out, ".RS{indent}\n{body}\n.RE");
            }
        }
        out
    }

    /// Renders definition terms and their bodies with scoped continuation indents.
    fn definition_list(&mut self, items: &[(Vec<Inline>, Vec<Vec<Block>>)]) -> String {
        let mut out = String::new();
        for (term, definitions) in items {
            if !out.is_empty() {
                out.push('\n');
            }
            let term = self.inline_run(term, true);
            if self.table_cell {
                let _ = write!(out, ".br\n{term}\n.br\n.in +7n");
            } else if term.is_empty() {
                out.push_str(".TP");
            } else {
                let _ = write!(out, ".TP\n{term}");
            }
            let blocks: Vec<Block> = definitions.iter().flatten().cloned().collect();
            let body = self.list_body(&blocks, None, term.is_empty());
            if !body.is_empty() {
                out.push('\n');
                out.push_str(&body);
            }
            if self.table_cell {
                out.push_str("\n.br\n.in -7n");
            }
        }
        out
    }

    /// A figure's content, then its caption as ordinary blocks.
    fn figure(&mut self, caption: &Caption, items: &[Block]) -> String {
        let content = self.blocks(items);
        let caption = self.blocks(&caption.long);
        if content.is_empty() || caption.is_empty() {
            content + &caption
        } else {
            format!("{content}\n{caption}")
        }
    }

    fn table(&mut self, table: &Table) -> String {
        let table = &*normalized_table(table);
        let mut out = String::from(".PP\n");
        let caption = self.caption(&table.caption.long);
        if !caption.is_empty() {
            out.push_str(&caption);
            out.push('\n');
        }
        out.push_str(".TS\ntab(@);\n");
        out.push_str(&column_spec(table));
        out.push_str(".\n");

        let mut grid = RowSpanGrid::new(table.col_specs.len());

        for (row, header) in simple_table_rows(table) {
            out.push_str(&self.table_row(row, &mut grid));
            if header {
                out.push_str("_\n");
            }
        }
        out.push_str(".TE");
        out
    }

    /// Render one table row across the column grid. Each cell's content wraps in a `T{`/`T}` block;
    /// a column covered by a column span or by a row span opened above contributes an empty block.
    fn table_row(&mut self, row: &Row, grid: &mut RowSpanGrid) -> String {
        let mut blocks: Vec<String> = Vec::new();
        for slot in grid.place_slots(&row.cells) {
            match slot {
                GridSlot::Cell(_, cell) => {
                    let table_cell = std::mem::replace(&mut self.table_cell, true);
                    let body = self.blocks(&cell.content);
                    self.table_cell = table_cell;
                    blocks.push(if body.is_empty() {
                        "T{\nT}".to_owned()
                    } else {
                        format!("T{{\n{body}\nT}}")
                    });
                }
                GridSlot::Covered => blocks.push("T{\nT}".to_owned()),
            }
        }
        format!("{}\n", blocks.join("@"))
    }

    /// Render a table caption: its blocks flattened to one run of text, filled at the column.
    fn caption(&mut self, blocks: &[Block]) -> String {
        self.fill_flowed(&crate::common::caption_inlines(blocks))
    }

    /// Render inline content as paragraph text, breaking the line after a sentence-ending word. Under
    /// `WrapMode::Auto` the text is filled to the fill column; otherwise the paragraph stays one line.
    fn fill_inlines(&mut self, items: &[Inline]) -> String {
        let fragments = self.fragments(items, Font::default());
        fill(&fragments, self.width, true, self.wrap)
    }

    /// Render inline content as paragraph text without breaking after sentence ends; used where the
    /// surrounding macro reflows the text itself, as in a caption. Under `WrapMode::Auto` the text is
    /// filled to the fill column; otherwise the paragraph stays one line.
    fn fill_flowed(&mut self, items: &[Inline]) -> String {
        let fragments = self.fragments(items, Font::default());
        fill(&fragments, self.width, false, self.wrap)
    }

    /// Render inline content as an unwrapped run (heading, list term). Text and spaces stay on one
    /// line; a control run (a forced break or a link) takes its own lines and the text after it opens
    /// a fresh line. `own_line` says the run starts a line of its own rather than following a macro
    /// name; a line opened by text then escapes a leading space or control character.
    fn inline_run(&mut self, items: &[Inline], own_line: bool) -> String {
        let mut out = String::new();
        let mut at_line_start = own_line;
        for fragment in self.fragments(items, Font::default()) {
            match fragment {
                Fragment::Text { rendered, .. } => {
                    if at_line_start && rendered.starts_with(['.', '\'']) {
                        out.push_str("\\&");
                    }
                    out.push_str(&rendered);
                    at_line_start = rendered.ends_with('\n');
                }
                Fragment::Raw(text) => {
                    out.push_str(&text);
                    at_line_start = text.ends_with('\n');
                }
                Fragment::Space => {
                    out.push_str(if at_line_start { "\\ " } else { " " });
                    at_line_start = false;
                }
                Fragment::Control(text) => {
                    if !at_line_start && !text.starts_with("\\c") {
                        out.push('\n');
                    }
                    out.push_str(&text);
                    out.push('\n');
                    at_line_start = true;
                }
                Fragment::Display(content) => {
                    if !at_line_start {
                        out.push('\n');
                    }
                    out.push_str(&display_group(&content));
                    at_line_start = false;
                }
            }
        }
        out.trim_end_matches('\n').to_owned()
    }

    fn fragments(&mut self, items: &[Inline], font: Font) -> Vec<Fragment> {
        let mut out = Vec::new();
        for item in items {
            self.fragment(item, font, &mut out);
        }
        out
    }

    fn fragment(&mut self, item: &Inline, font: Font, out: &mut Vec<Fragment>) {
        match item {
            Inline::Str(text) => push_text(out, &escape_text(text)),
            Inline::Space | Inline::SoftBreak => out.push(Fragment::Space),
            Inline::LineBreak => {
                // A paragraph macro in a table cell resets the cell's indent.
                let request = if self.table_cell {
                    ".br"
                } else {
                    ".PD 0\n.P\n.PD"
                };
                out.push(Fragment::Control(request.to_owned()));
            }
            // roff man has no underline font, so underlined text falls back to italic.
            Inline::Emph(items) | Inline::Underline(items) => {
                self.styled(out, font, font_with(font, |f| f.italic = !f.italic), items);
            }
            Inline::Strong(items) => {
                self.styled(out, font, font_with(font, |f| f.bold = !f.bold), items);
            }
            Inline::Strikeout(items) => {
                push_text(out, "[STRIKEOUT:");
                out.extend(self.fragments(items, font));
                push_text(out, "]");
            }
            Inline::Superscript(items) => {
                push_text(out, "^");
                out.extend(self.fragments(items, font));
                push_text(out, "^");
            }
            Inline::Subscript(items) => {
                push_text(out, "~");
                out.extend(self.fragments(items, font));
                push_text(out, "~");
            }
            Inline::SmallCaps(items) | Inline::Span(_, items) => {
                out.extend(self.fragments(items, font));
            }
            Inline::Quoted(kind, items) => self.quoted(out, font, kind, items),
            Inline::Cite(_, items) => out.extend(self.fragments(items, font)),
            Inline::Code(_, text) => Self::code(out, font, text),
            Inline::Math(kind, text) => self.math(out, font, kind, text),
            Inline::RawInline(format, text) => {
                if format.0.eq_ignore_ascii_case("man") && !text.is_empty() {
                    out.push(Fragment::Raw(text.to_string()));
                }
            }
            Inline::Link(_, items, target) => self.link(out, font, items, target),
            Inline::Image(_, alt, target) => self.image(out, font, alt, target),
            Inline::Note(blocks) => {
                let marker = self.record_note(blocks);
                push_text(out, &marker);
            }
        }
    }

    /// Render a font-changing inline: emit a selector for the new font, the children, then a selector
    /// restoring the outer font.
    fn styled(&mut self, out: &mut Vec<Fragment>, outer: Font, inner: Font, items: &[Inline]) {
        push_text(out, &format!("\\f[{}]", inner.code()));
        out.extend(self.fragments(items, inner));
        push_text(out, &format!("\\f[{}]", outer.code()));
    }

    fn quoted(&mut self, out: &mut Vec<Fragment>, font: Font, kind: &QuoteType, items: &[Inline]) {
        let (open, close) = match kind {
            QuoteType::SingleQuote => ("`", "'"),
            QuoteType::DoubleQuote => ("\\(lq", "\\(rq"),
        };
        push_text(out, open);
        out.extend(self.fragments(items, font));
        push_text(out, close);
    }

    fn code(out: &mut Vec<Fragment>, font: Font, text: &str) {
        let mono = font_with(font, |f| f.mono = true);
        push_text(out, &format!("\\f[{}]", mono.code()));
        push_text(out, &escape_text(text));
        push_text(out, &format!("\\f[{}]", font.code()));
    }

    /// A hyperlink renders as a `.UR`/`.UE` (or `.MT`/`.ME` for `mailto:`) pair only when its target
    /// is a valid URI with a registered scheme; otherwise roff cannot address it, so the label text is
    /// filled inline. An autolink (a single string whose escaped form is the address) and an empty
    /// label both drop the label line.
    fn link(&mut self, out: &mut Vec<Fragment>, font: Font, items: &[Inline], target: &Target) {
        let Some((request, end, address)) = link_request(&target.url) else {
            out.extend(self.fragments(items, font));
            return;
        };
        let autolink = matches!(items, [Inline::Str(text)] if label_escapes_to(text, &address));
        let mut control = format!("\\c\n.{request} {}\n", escape_url(&address));
        if !autolink {
            let label = self.fill_inlines(items);
            if !label.is_empty() {
                control.push_str(&label);
                control.push('\n');
            }
        }
        let _ = write!(control, ".{end} \\c");
        out.push(Fragment::Control(control));
    }

    fn image(&mut self, out: &mut Vec<Fragment>, font: Font, alt: &[Inline], target: &Target) {
        push_text(out, "[IMAGE: ");
        let names_target = matches!(alt, [Inline::Str(text)] if *text == target.url);
        let caption: Vec<Inline> = if alt.is_empty() || names_target {
            vec![Inline::Str("image".into())]
        } else {
            alt.to_vec()
        };
        if link_request(&target.url).is_some() {
            self.link(out, font, &caption, target);
        } else {
            out.extend(self.fragments(&caption, font));
        }
        push_text(out, "]");
    }

    /// Render a math expression. A convertible expression lowers to the writer-agnostic inline tree
    /// (italic variables, sub/superscripts via `~`/`^`, unicode symbols and Greek letters), which the
    /// inline machinery above renders with no math-specific code. An expression with no single-line
    /// form is emitted verbatim, wrapped in the delimiters of its kind (`$…$` inline, `$$…$$` display)
    /// and roff-escaped like ordinary text. A display equation is set off on its own indented line.
    fn math(&mut self, out: &mut Vec<Fragment>, font: Font, kind: &MathType, text: &str) {
        let content = match crate::math::to_inlines(text) {
            Some(inlines) => self.fragments(&inlines, font),
            None if text.trim().is_empty() => Vec::new(),
            None => {
                let delimiter = match kind {
                    MathType::InlineMath => "$",
                    MathType::DisplayMath => "$$",
                };
                let rendered = escape_text(&format!("{delimiter}{text}{delimiter}"));
                vec![Fragment::Text {
                    width: display_width(&rendered),
                    rendered,
                }]
            }
        };
        match kind {
            MathType::InlineMath => out.extend(content),
            MathType::DisplayMath => out.push(Fragment::Display(flatten_fragments(&content))),
        }
    }

    /// Record a footnote: reserve its slot before rendering, then fill the slot with the rendered
    /// body and return the inline `[n]` reference marker.
    fn record_note(&mut self, blocks: &[Block]) -> String {
        let index = self.notes.len();
        self.notes.push(String::new());
        let number = self.note_order.reserve(index);
        let table_cell = std::mem::replace(&mut self.table_cell, false);
        let outer = self.note_order.enter(index);
        let body = self.blocks(blocks);
        self.note_order.leave(outer);
        self.table_cell = table_cell;
        if let Some(slot) = self.notes.get_mut(index) {
            *slot = body;
        }
        format!("[{number}]")
    }
}

/// Protect a link target for a roff macro argument: only the escape character itself must be guarded,
/// since URI punctuation carries no roff meaning in this position.
fn escape_url(url: &str) -> String {
    url.replace('\\', "\\(rs")
}

/// Split a link target into the roff macro pair and the address it carries, or `None` when the target
/// is not a valid URI with a registered scheme. A `mailto:` target maps to the mail macros with the
/// scheme stripped.
fn link_request(url: &str) -> Option<(&'static str, &'static str, String)> {
    let (scheme, rest) = url.split_once(':')?;
    if !is_known_scheme(scheme) || !is_valid_uri(url, true) {
        return None;
    }
    if scheme == "mailto" {
        return Some(("MT", "ME", rest.to_owned()));
    }
    Some(("UR", "UE", url.to_owned()))
}

fn font_with(base: Font, apply: impl Fn(&mut Font)) -> Font {
    let mut font = base;
    apply(&mut font);
    font
}

/// Push a fragment of already-rendered source as a fillable run. The fill column is measured against
/// the rendered (escaped) form, so an escape or font selector counts its full source length toward the
/// wrap, joining to its neighbours as one unbreakable word.
fn push_text(out: &mut Vec<Fragment>, rendered: &str) {
    if rendered.is_empty() {
        return;
    }
    out.push(Fragment::Text {
        rendered: rendered.to_owned(),
        width: display_width(rendered),
    });
}

fn display_group(content: &str) -> String {
    if content.is_empty() {
        ".RS\n.RE".to_owned()
    } else {
        format!(".RS\n{content}\n.RE")
    }
}

/// Flatten a fragment run onto a single line: text renders as itself, a space as one blank, and a
/// control run inlines its request lines. Display equation content is laid out on one line without
/// fill, so this collapses the laid-out fragments back to source order.
fn flatten_fragments(fragments: &[Fragment]) -> String {
    let mut out = String::new();
    for fragment in fragments {
        match fragment {
            Fragment::Text { rendered, .. } => out.push_str(rendered),
            Fragment::Space => out.push(' '),
            Fragment::Raw(text) | Fragment::Control(text) | Fragment::Display(text) => {
                out.push_str(text);
            }
        }
    }
    out
}

/// The visible column width of an escaped roff string, counting each `\(xx` special and the soft
/// `\&`/`\ ` escapes as the single glyph (or none) they render. Used to size a list marker's indent
/// field, which is laid out in display columns rather than source characters.
fn visible_width(text: &str) -> usize {
    let mut width = 0;
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            width += display_width(&ch.to_string());
            continue;
        }
        match chars.next() {
            Some('(') => {
                chars.next();
                chars.next();
                width += 1;
            }
            Some('&') => {}
            _ => width += 1,
        }
    }
    width
}

/// The visible glyph string of an escaped roff run: font selectors are dropped, each `\(xx` special
/// and the soft escapes collapse to a single placeholder glyph, and literal characters pass through.
fn visible_text(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('f') => {
                if chars.clone().next() == Some('[') {
                    for next in chars.by_ref() {
                        if next == ']' {
                            break;
                        }
                    }
                } else {
                    chars.next();
                }
            }
            Some('(') => {
                chars.next();
                chars.next();
                out.push('\u{1}');
            }
            Some('&') | None => {}
            Some(' ') => out.push(' '),
            Some(other) => out.push(other),
        }
    }
    out
}

/// A filled line is broken after a text run ending a sentence so roff applies inter-sentence
/// spacing. A run ends a sentence when its visible text closes with `.`, `!`, or `?`, optionally
/// followed by one `)` or `]`, except a lone capital letter followed by that mark (a name initial),
/// which stays joined to what follows.
fn ends_sentence(visible: &str) -> bool {
    let mut chars = visible.chars();
    let last = chars.next_back();
    let mark = if matches!(last, Some(')' | ']')) {
        chars.next_back()
    } else {
        last
    };
    if !matches!(mark, Some('.' | '!' | '?')) {
        return false;
    }
    let mut chars = visible.chars();
    let is_lone_initial = matches!(
        (chars.next(), chars.next(), chars.next()),
        (Some(first), Some(_), None) if is_capital(first)
    );
    !is_lone_initial
}

/// An uppercase or titlecase letter; other characters with an uppercase form, such as Roman
/// numerals and circled letters, are not letters.
fn is_capital(character: char) -> bool {
    use unicode_general_category::{GeneralCategory, get_general_category};
    matches!(
        get_general_category(character),
        GeneralCategory::UppercaseLetter | GeneralCategory::TitlecaseLetter
    )
}

/// Greedily fill fragments to the fill column, measured on each word's rendered length. A `Control`
/// fragment forces the flow onto its own lines; text resuming after it begins a fresh filled line.
/// Under `WrapMode::Auto` the effective fill column is the fill column; otherwise it is unbounded, so
/// no width-based break is ever taken and each paragraph stays a single physical line (only an
/// explicit hard break, carried as a `Control` fragment, still starts a new line).
fn fill(fragments: &[Fragment], width: usize, sentence_breaks: bool, wrap: WrapMode) -> String {
    let fill_column = if wrap == WrapMode::Auto {
        width
    } else {
        usize::MAX
    };
    let mut filler = Filler {
        at_line_start: true,
        fill_column,
        ..Filler::default()
    };
    for fragment in fragments {
        match fragment {
            Fragment::Text { rendered, width } => filler.push_text(rendered, *width),
            Fragment::Raw(text) => {
                if filler.word.is_empty() {
                    filler.word_opens_raw = true;
                }
                filler.push_word(text, display_width(text));
            }
            Fragment::Space => filler.space(sentence_breaks),
            Fragment::Control(text) => filler.control(text),
            Fragment::Display(content) => filler.display(content),
        }
    }
    filler.finish()
}

/// Word-wrap state machine. Words accumulate into `word`; `space`/`control` decide where line breaks
/// fall before the pending word is flushed to `out`. `fill_column` is the width a filled line may
/// reach before a space breaks it; setting it to `usize::MAX` disables width-based breaking entirely.
#[derive(Default)]
#[allow(clippy::struct_excessive_bools)]
struct Filler<'a> {
    out: String,
    column: usize,
    fill_column: usize,
    at_line_start: bool,
    pending_space: bool,
    pending_break: bool,
    word: Vec<&'a str>,
    word_width: usize,
    word_opens_raw: bool,
}

impl<'a> Filler<'a> {
    fn push_word(&mut self, rendered: &'a str, width: usize) {
        self.word.push(rendered);
        self.word_width += width;
    }

    /// Push escaped text, guarding a leading control character that a newline earlier in the word
    /// puts at the start of a line.
    fn push_text(&mut self, rendered: &'a str, width: usize) {
        if rendered.starts_with(['.', '\''])
            && self.word.last().is_some_and(|part| part.ends_with('\n'))
        {
            self.word.push("\\&");
        }
        self.push_word(rendered, width);
    }

    /// A space separator. Consecutive spaces with no word between them (an empty inline collapsed to
    /// nothing) each materialize, so the pending one is emitted literally before the new one is held.
    /// A space after a sentence break opens the next line.
    fn space(&mut self, sentence_breaks: bool) {
        if self.word.is_empty() {
            if self.pending_break {
                self.out.push('\n');
                self.column = 0;
                self.at_line_start = true;
                self.pending_break = false;
            } else if self.pending_space {
                self.open_space();
            }
            self.pending_space = true;
            return;
        }
        // Only the last run counts: a font change or marker between the mark and the space hides it.
        let closes_sentence = sentence_breaks
            && self
                .word
                .last()
                .is_some_and(|part| ends_sentence(&visible_text(part)));
        self.flush_word();
        self.pending_space = true;
        self.pending_break = closes_sentence;
    }

    /// Emit the pending space. roff drops a plain space that opens a line, so that one is escaped.
    fn open_space(&mut self) {
        if self.at_line_start {
            self.out.push_str("\\ ");
            self.column = 2;
            self.at_line_start = false;
        } else {
            self.out.push(' ');
            self.column += 1;
        }
    }

    fn control(&mut self, text: &str) {
        let text = if let Some(rest) = text.strip_prefix("\\c\n") {
            self.push_word("\\c", 2);
            self.flush_word();
            self.out.push('\n');
            rest
        } else {
            self.flush_word();
            if !self.out.is_empty() && !self.out.ends_with('\n') {
                self.out.push('\n');
            }
            text
        };
        self.out.push_str(text);
        self.out.push('\n');
        self.column = 0;
        self.at_line_start = true;
        self.pending_space = false;
        self.pending_break = false;
    }

    /// Set off a display equation on its own line, indented one relative-indent level. The flow breaks
    /// to a fresh line before the group and resumes on the closing `.RE` line, so any following text
    /// continues after it on the same line.
    fn display(&mut self, content: &str) {
        self.flush_word();
        if !self.out.is_empty() && !self.out.ends_with('\n') {
            self.out.push('\n');
        }
        self.out.push_str(&display_group(content));
        self.column = visible_width(".RE");
        self.at_line_start = false;
        self.pending_space = false;
        self.pending_break = false;
    }

    fn flush_word(&mut self) {
        if self.word.is_empty() {
            return;
        }
        let (first_width, multiline, last_width) = word_line_metrics(&self.word, self.word_width);
        let starts_line = self.open_word_line(first_width);
        let opens_request = !self.word_opens_raw
            && matches!(
                self.word.first().and_then(|part| part.chars().next()),
                Some('.' | '\'')
            );
        if starts_line && opens_request {
            self.out.push_str("\\&");
        }
        for part in &self.word {
            self.out.push_str(part);
        }
        self.column = if multiline {
            last_width
        } else {
            self.column + self.word_width
        };
        if multiline {
            self.at_line_start = last_width == 0;
        }
        self.word.clear();
        self.word_width = 0;
        self.word_opens_raw = false;
        self.pending_space = false;
        self.pending_break = false;
    }

    /// Emit the separator that precedes the pending word and report whether the word opens a line.
    fn open_word_line(&mut self, first_width: usize) -> bool {
        if self.at_line_start {
            let escaped_space = self.pending_space;
            if escaped_space {
                self.open_space();
            }
            self.at_line_start = false;
            !escaped_space
        } else if self.pending_break
            || (self.pending_space
                && self.column.saturating_add(1).saturating_add(first_width) > self.fill_column)
        {
            self.out.push('\n');
            self.column = 0;
            true
        } else {
            if self.pending_space {
                self.open_space();
            }
            false
        }
    }

    fn finish(mut self) -> String {
        self.flush_word();
        // The escape of a space that opens the last line stays; the space itself is trimmed.
        if self.pending_space && self.at_line_start {
            self.out.push('\\');
        }
        self.out.trim_end_matches('\n').to_owned()
    }
}

/// Prefix `\&` when a line opens with a control character, unless it already opens a roff request.
fn escape_line_start(line: &str) -> String {
    match line.chars().next() {
        Some('.' | '\'') if !line.starts_with("\\&") => format!("\\&{line}"),
        _ => line.to_owned(),
    }
}

/// The ordered-list markers, each right-padded with leading spaces to the longest marker's width so
/// the delimiters align.
fn ordered_markers(attrs: &ListAttributes, count: usize) -> Vec<String> {
    let raw: Vec<String> = (0..count)
        .map(|offset| ordered_marker(attrs.start, offset, attrs.style, attrs.delim))
        .collect();
    let longest = raw
        .iter()
        .map(|marker| display_width(marker))
        .max()
        .unwrap_or(0);
    raw.into_iter()
        .map(|marker| {
            let pad = longest.saturating_sub(display_width(&marker));
            format!("{}{marker}", " ".repeat(pad))
        })
        .collect()
}

/// The column specification line for a table: per column an alignment letter, then any explicit width
/// in `n` units (every column carries a width once any column does).
fn column_spec(table: &Table) -> String {
    let any_width = table
        .col_specs
        .iter()
        .any(|spec| matches!(spec.width, ColWidth::ColWidth(_)));
    let mut parts = Vec::new();
    for spec in &table.col_specs {
        let letter = alignment_letter(&spec.align);
        match spec.width {
            ColWidth::ColWidth(fraction) if any_width => {
                parts.push(format!("{letter}w({}n)", width_units(fraction)));
            }
            _ if any_width => parts.push(format!("{letter}w(0.0n)")),
            _ => parts.push(letter.to_owned()),
        }
    }
    parts.join(" ")
}

/// A column width fraction expressed in `n` units, to one decimal place. The reference width is the
/// fill column less the inter-column padding the table layout reserves.
fn width_units(fraction: f64) -> String {
    const TABLE_WIDTH: f64 = 70.0;
    format!("{:.1}", fraction * TABLE_WIDTH)
}

fn alignment_letter(align: &Alignment) -> &'static str {
    match align {
        Alignment::AlignRight => "r",
        Alignment::AlignCenter => "c",
        Alignment::AlignLeft | Alignment::AlignDefault => "l",
    }
}

/// A code block: each line escaped and control-character-protected, wrapped in an `.IP`/`.EX`/`.EE`
/// example group.
fn code_block(attributes: &carta_ast::Attr, text: &str, options: &WriterOptions) -> String {
    #[cfg(feature = "highlight")]
    if let Some(code) = highlighted_code_block(attributes, text, &options.highlight) {
        return code;
    }
    #[cfg(not(feature = "highlight"))]
    let _ = (attributes, options);
    let mut out = String::from(".EX");
    if !text.is_empty() {
        for line in text.strip_suffix('\n').unwrap_or(text).split('\n') {
            out.push('\n');
            out.push_str(&escape_line_start(&escape_text(line)));
        }
    }
    out.push_str("\n.EE");
    out
}

#[cfg(feature = "highlight")]
fn highlighted_code_block(
    attributes: &carta_ast::Attr,
    text: &str,
    options: &carta_core::HighlightOptions,
) -> Option<String> {
    let highlighter = options.highlighter.as_deref()?;
    let theme = options.theme.as_ref()?;
    let lines = attributes
        .classes
        .iter()
        .find_map(|language| highlighter.highlight(language, text))?;
    let mut out = String::from(".EX");
    for line in lines {
        let mut rendered = String::new();
        for token in line {
            let font = theme
                .style_for(token.kind)
                .map(|style| Font {
                    bold: style.bold,
                    italic: style.italic || style.underline,
                    mono: false,
                })
                .unwrap_or_default();
            let escaped = escape_text(&token.text);
            if font.bold || font.italic {
                let _ = write!(rendered, "\\f[{}]{escaped}\\f[R]", font.code());
            } else {
                rendered.push_str(&escaped);
            }
        }
        out.push('\n');
        out.push_str(&escape_line_start(&rendered));
    }
    out.push_str("\n.EE");
    Some(out)
}

fn raw_passthrough(format: &Format, text: &str) -> String {
    if format.0.eq_ignore_ascii_case("man") {
        text.trim_end_matches('\n').to_owned()
    } else {
        String::new()
    }
}

/// Escape literal text for roff: backslash and roff special characters become their `\(xx` forms or
/// escaped equivalents; typographic punctuation maps to its roff special; a period after a newline is
/// guarded so roff does not read the line as a request; everything else passes through as UTF-8.
fn escape_text(text: &str) -> String {
    let is_trigger = |byte: u8| {
        matches!(
            byte,
            b'\\' | b'-' | b'~' | b'^' | b'`' | b'\'' | b'"' | b'@' | b'\n'
        ) || byte >= 0x80
    };
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let clean = clean_prefix_len(rest, is_trigger);
        let Some((head, tail)) = rest.split_at_checked(clean) else {
            out.push_str(rest);
            break;
        };
        out.push_str(head);
        let mut chars = tail.chars();
        let Some(ch) = chars.next() else { break };
        match ch {
            '\\' => out.push_str("\\(rs"),
            '-' => out.push_str("\\-"),
            '~' => out.push_str("\\(ti"),
            '^' => out.push_str("\\(ha"),
            '`' => out.push_str("\\(ga"),
            '\'' => out.push_str("\\(aq"),
            '"' => out.push_str("\\(dq"),
            '@' => out.push_str("\\(at"),
            '\n' if chars.as_str().starts_with('.') => out.push_str("\n\\&"),
            '\u{2013}' => out.push_str("\\(en"),
            '\u{2014}' => out.push_str("\\(em"),
            '\u{2026}' => out.push_str("\\&..."),
            '\u{2018}' => out.push_str("\\(oq"),
            '\u{2019}' => out.push_str("\\(cq"),
            '\u{201C}' => out.push_str("\\(lq"),
            '\u{201D}' => out.push_str("\\(rq"),
            '\u{00A0}' => out.push_str("\\ "),
            other => out.push(other),
        }
        rest = chars.as_str();
    }
    out
}

#[cfg(test)]
mod tests;
