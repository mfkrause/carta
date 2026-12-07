//! Render the document model as `MediaWiki` markup.

use std::fmt::Write as _;

use carta_ast::{
    Alignment, Attr, Block, Cell, Document, Format, Inline, ListAttributes, ListNumberStyle,
    MathType, Row, Table, TableBody, Target,
};
use carta_core::{Result, WrapMode, Writer, WriterOptions};

use crate::common::normalized_table;
use crate::common::{
    RowSpanGrid, attribute_value, dimension_pixels, escape_attr, escape_identity, escape_xml,
    has_space, is_known_attribute, is_known_scheme, is_valid_uri, label_escapes_to,
    parse_dimension, plain_text_with_quotes, quote_marks, render_html_attr,
};

/// Renders a document to `MediaWiki` markup.
#[derive(Debug, Default, Clone, Copy)]
pub struct MediawikiWriter;

impl Writer for MediawikiWriter {
    fn render_document(&self, document: &Document, options: &WriterOptions) -> Result<String> {
        let mut state = State {
            wrap: options.wrap,
            ..State::default()
        };
        let rendered = state.render_blocks(&document.blocks, false, false);
        let mut out = join_blocks(&rendered, false, false);
        if state.has_notes {
            // The references list joins the body as one more block would.
            let gap = match rendered.iter().rfind(|(_, core)| !core.is_empty()) {
                Some((block, _)) if joins_tightly(block) => "\n",
                Some(_) => "\n\n",
                None => "",
            };
            out.push_str(gap);
            out.push_str("<references />");
        }
        Ok(out.trim_end_matches('\n').to_owned())
    }

    fn body_ends_with_newline(&self) -> bool {
        true
    }
}

/// Tracks whether any footnote was emitted, so the trailing `<references />` block is added only when
/// the document actually uses notes.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Default)]
struct State {
    html: bool,
    has_notes: bool,
    in_link: bool,
    in_term: bool,
    /// Set while rendering a construct that occupies a single physical line: a compact list item or
    /// a definition term/definition. There a source line break cannot survive as a newline even under
    /// preserve wrapping, so it folds to a space.
    single_line: bool,
    /// The next text block shares its first line with the markup that opens its container, so a
    /// space leading the block stays.
    line_open: bool,
    wrap: WrapMode,
}

impl State {
    /// Render a block sequence that stands alone like a document of its own (a footnote body), where
    /// a paragraph stands on its own line as bare wiki text.
    fn blocks(&mut self, blocks: &[Block]) -> String {
        let previous = std::mem::replace(&mut self.html, false);
        let open = std::mem::replace(&mut self.line_open, false);
        let rendered = self.render_blocks(blocks, false, false);
        self.html = previous;
        self.line_open = open;
        join_blocks(&rendered, false, false)
    }

    /// Render the block sequence of a container. In the HTML context (inside an `<li>`) a paragraph
    /// is wrapped in `<p>` and blocks are joined per the HTML-list spacing; otherwise paragraphs
    /// render as bare text and blocks are joined per the top-level spacing. Blocks that render to
    /// nothing are dropped, and a leading rule is set off from the container's opening by a blank
    /// line. `open` tells whether the container's opening markup shares the first block's line.
    fn block_seq(&mut self, blocks: &[Block], html: bool, open: bool) -> String {
        let previous = std::mem::replace(&mut self.html, html);
        self.line_open = open;
        let rendered = self.render_blocks(blocks, html, true);
        self.html = previous;
        join_blocks(&rendered, html, true)
    }

    /// Render each block in context and pair every surviving string with its source block.
    /// Blocks that produce no output are dropped, except an empty paragraph, whose blank line
    /// still separates. The pairs let a caller both join the strings and inspect the final one.
    /// With `after_markup`, the container's opening markup shares the first line, which plain
    /// spaces that render nothing still end.
    fn render_blocks<'b>(
        &mut self,
        blocks: &'b [Block],
        html: bool,
        after_markup: bool,
    ) -> Vec<(&'b Block, String)> {
        let mut rendered = Vec::new();
        let mut line_ended = false;
        for block in blocks {
            let mut core = self.block_ctx(block, html);
            if core.is_empty() && !matches!(block, Block::Para(_)) {
                if after_markup
                    && rendered.is_empty()
                    && matches!(block, Block::Plain(inlines) if has_space(inlines))
                {
                    line_ended = true;
                    self.line_open = false;
                }
                continue;
            }
            if !core.is_empty() && std::mem::take(&mut line_ended) {
                core.insert(0, '\n');
            }
            self.line_open = false;
            rendered.push((block, core));
        }
        rendered
    }

    fn block(&mut self, block: &Block) -> String {
        self.block_ctx(block, false)
    }

    fn block_ctx(&mut self, block: &Block, html: bool) -> String {
        match block {
            Block::Plain(inlines) => {
                let open = self.line_open;
                let mut flow = self.flow(inlines);
                flow.text = trim_newlines(flow.text);
                flow.with_edges(open, false)
            }
            Block::Para(inlines) => {
                let open = self.line_open;
                let flow = self.flow(inlines);
                paragraph(flow, html, open)
            }
            Block::Header(level, attr, inlines) => self.header(*level, attr, inlines),
            Block::CodeBlock(attr, text) => code_block(attr, text),
            Block::RawBlock(format, text) => {
                let rendered = raw_passthrough(format, text);
                rendered
                    .strip_suffix('\n')
                    .map(str::to_owned)
                    .unwrap_or(rendered)
            }
            Block::BlockQuote(blocks) => {
                let body = self.block_seq(blocks, html, true);
                format!("<blockquote>{}\n</blockquote>", body.trim_end_matches('\n'))
            }
            Block::BulletList(_) | Block::OrderedList(..) if html => self.html_list(block),
            Block::BulletList(items) => self.list(block, '*', items),
            Block::OrderedList(_, items) => self.list(block, '#', items),
            Block::DefinitionList(items) if html => self.html_definition_list(items),
            Block::DefinitionList(items) => self.definition_list(items),
            Block::HorizontalRule => "-----".to_owned(),
            Block::Table(table) => self.table(table),
            Block::Figure(attr, _, blocks) => self.figure(attr, blocks, html),
            Block::Div(attr, blocks) => self.division(attr, blocks, html),
            Block::LineBlock(lines) => {
                let open = self.line_open;
                let flow = self.line_block(lines);
                paragraph(flow, html, open)
            }
        }
    }

    fn header(&mut self, level: i64, attr: &Attr, inlines: &[Inline]) -> String {
        let depth = level.clamp(1, 6);
        let equals = "=".repeat(usize::try_from(depth.unsigned_abs()).unwrap_or(usize::MAX));
        let text = self.inlines(inlines);
        let heading = if text.is_empty() {
            format!("{equals} {equals}")
        } else {
            format!("{equals} {text} {equals}")
        };
        if attr.id.is_empty() || attr.id == section_anchor(inlines) {
            heading
        } else {
            format!(
                "<span id=\"{}\"></span>\n{heading}",
                escape_identity(&attr.id)
            )
        }
    }

    fn figure(&mut self, attr: &Attr, blocks: &[Block], html: bool) -> String {
        let merged = Attr {
            id: attr.id.clone(),
            classes: std::iter::once(carta_ast::Text::from("figure"))
                .chain(attr.classes.iter().cloned())
                .collect(),
            attributes: attr.attributes.clone(),
        };
        let legacy_image = matches!(
            blocks,
            [Block::Para(inlines)]
                if matches!(inlines.as_slice(), [Inline::Image(_, _, target)] if target.title == "fig:")
        );
        if legacy_image {
            let body = self.block_seq(blocks, html, false);
            format!("<div{}>\n{body}\n</div>", render_html_attr(&merged))
        } else {
            self.division(&merged, blocks, html)
        }
    }

    fn division(&mut self, attr: &Attr, blocks: &[Block], html: bool) -> String {
        if blocks.is_empty() {
            return format!("<div{}>\n</div>", render_html_attr(attr));
        }
        self.line_open = false;
        let rendered = self.render_blocks(blocks, html, false);
        let body = join_blocks(&rendered, html, false);
        let opens_empty = opens_with_empty_para(&rendered);
        let mut visible = rendered.iter().filter(|(_, core)| !core.is_empty());
        let trailing = match visible.clone().next_back() {
            Some((block, _))
                if (!html && matches!(block, Block::Para(_) | Block::LineBlock(_)))
                    || needs_trailing_blank(block) =>
            {
                "\n\n"
            }
            Some(_) => "\n",
            None => "",
        };
        let leading = if opens_empty || matches!(visible.next(), Some((Block::HorizontalRule, _))) {
            "\n"
        } else {
            ""
        };
        format!(
            "<div{}>\n{leading}{body}{trailing}</div>",
            render_html_attr(attr)
        )
    }

    /// Render a definition list, choosing the compact prefix notation when every definition is a
    /// single-line item and HTML tags otherwise.
    fn definition_list(&mut self, items: &[(Vec<Inline>, Vec<Vec<Block>>)]) -> String {
        if is_simple_definition_list(items) {
            self.compact_definition_list(items, "")
        } else {
            self.html_definition_list(items)
        }
    }

    /// Render a definition list in the compact prefix notation. `parent` is the accumulated marker
    /// run of the enclosing levels; a term line appends `;` to it, a definition line `:`, and a list
    /// nested inside a definition continues the run with this level's `;`.
    fn compact_definition_list(
        &mut self,
        items: &[(Vec<Inline>, Vec<Vec<Block>>)],
        parent: &str,
    ) -> String {
        let term_prefix = format!("{parent};");
        let definition_prefix = format!("{parent}:");
        let mut lines = Vec::new();
        for (term, definitions) in items {
            self.in_term = true;
            self.single_line = true;
            let rendered_term = self.inlines(term);
            self.in_term = false;
            self.single_line = false;
            lines.push(marked_line(&term_prefix, &rendered_term));
            for definition in definitions {
                if definition.is_empty() {
                    lines.push(format!("{definition_prefix} "));
                    continue;
                }
                let mut definition_has_marker = false;
                for inner in definition {
                    match inner {
                        Block::BulletList(_)
                        | Block::OrderedList(..)
                        | Block::DefinitionList(_) => {
                            let mut rendered = self.compact_sublist(inner, &term_prefix);
                            if !definition_has_marker {
                                rendered = format!("{definition_prefix} {rendered}");
                            }
                            lines.push(rendered);
                        }
                        other => {
                            self.single_line = true;
                            self.line_open = true;
                            let body = self.block(other);
                            self.line_open = false;
                            self.single_line = false;
                            lines.push(format!(
                                "{definition_prefix} {}",
                                body.trim_end_matches('\n')
                            ));
                        }
                    }
                    definition_has_marker = true;
                }
            }
        }
        lines.join("\n")
    }

    /// Render a list nested inside a compact item or definition, continuing the marker run `parent`.
    fn compact_sublist(&mut self, block: &Block, parent: &str) -> String {
        match block {
            Block::BulletList(items) => self.compact_list('*', items, parent),
            Block::OrderedList(_, items) => self.compact_list('#', items, parent),
            Block::DefinitionList(items) => self.compact_definition_list(items, parent),
            _ => String::new(),
        }
    }

    fn html_definition_list(&mut self, items: &[(Vec<Inline>, Vec<Vec<Block>>)]) -> String {
        let mut groups = Vec::new();
        for (term, definitions) in items {
            self.in_term = true;
            let mut flow = self.flow(term);
            flow.text = trim_newlines(flow.text);
            let rendered_term = flow.with_edges(true, false);
            self.in_term = false;
            let mut group = format!("<dt>{rendered_term}</dt>\n");
            let mut bodies = Vec::new();
            for definition in definitions {
                let body = self.block_seq(definition, true, true);
                bodies.push(format!("<dd>{}</dd>", body.trim_end_matches('\n')));
            }
            group.push_str(&bodies.join("\n"));
            groups.push(group);
        }
        format!("<dl>\n{}</dl>", groups.join("\n"))
    }

    /// Render a bullet or ordered list, choosing the compact prefix notation when the whole list is
    /// simple (single-block items, with default-style ordered sublists) and HTML tags otherwise.
    /// `marker` is the compact-notation prefix character for this list kind (`*` or `#`).
    fn list(&mut self, block: &Block, marker: char, items: &[Vec<Block>]) -> String {
        if is_simple_list(block) {
            self.compact_list(marker, items, "")
        } else {
            self.html_list(block)
        }
    }

    /// Render a list in the compact prefix notation. `parent` is the accumulated marker run of the
    /// enclosing levels; this level appends its own marker to it on every line.
    fn compact_list(&mut self, marker: char, items: &[Vec<Block>], parent: &str) -> String {
        let prefix = format!("{parent}{marker}");
        let mut lines = Vec::new();
        for item in items {
            if item.is_empty() {
                lines.push(prefix.clone());
                continue;
            }
            // A sublist on the marker line reads as text, so a leading one gets a bare marker line.
            let mut item_has_marker = false;
            for inner in item {
                match inner {
                    Block::Plain(inlines) => {
                        self.single_line = true;
                        let text = self.inlines(inlines);
                        self.single_line = false;
                        lines.push(marked_line(&prefix, &text));
                        item_has_marker = true;
                    }
                    Block::Para(inlines) => {
                        self.single_line = true;
                        let text = guarded_paragraph(self.flow(inlines), false);
                        self.single_line = false;
                        lines.push(marked_line(&prefix, &text));
                        item_has_marker = true;
                    }
                    Block::BulletList(_) | Block::OrderedList(..) | Block::DefinitionList(_) => {
                        if !item_has_marker {
                            lines.push(prefix.clone());
                            item_has_marker = true;
                        }
                        lines.push(self.compact_sublist(inner, &prefix));
                    }
                    other => lines.push(self.block(other)),
                }
            }
        }
        lines.join("\n")
    }

    fn html_list(&mut self, block: &Block) -> String {
        let (open, close, items) = match block {
            Block::BulletList(items) => ("<ul>".to_owned(), "</ul>", items),
            Block::OrderedList(attrs, items) => (ordered_open_tag(attrs), "</ol>", items),
            _ => return String::new(),
        };
        let rendered: Vec<String> = items.iter().map(|item| self.html_item(item)).collect();
        format!("{open}\n{}{close}", rendered.join("\n"))
    }

    fn html_item(&mut self, item: &[Block]) -> String {
        let body = self.block_seq(item, true, true);
        format!("<li>{}</li>", body.trim_end_matches('\n'))
    }

    fn table(&mut self, table: &Table) -> String {
        let table = &*normalized_table(table);
        let aligns: Vec<Alignment> = table
            .col_specs
            .iter()
            .map(|spec| spec.align.clone())
            .collect();
        let mut table_attr = table.attr.clone();
        table_attr.classes.insert(0, "wikitable".into());
        let mut out = format!("{{|{}", render_html_attr(&table_attr));
        if !table.caption.long.is_empty() {
            let caption = self.block_seq(&table.caption.long, self.html, true);
            let _ = write!(out, "\n|+ {}", caption.trim_end_matches('\n'));
        }
        let mut rows: Vec<String> = Vec::new();
        let mut head_grid = RowSpanGrid::new(aligns.len());
        for row in &table.head.rows {
            rows.push(self.table_row(row, &aligns, true, 0, &mut head_grid));
        }
        for body in &table.bodies {
            rows.extend(self.body_rows(body, &aligns));
        }
        let mut foot_grid = RowSpanGrid::new(aligns.len());
        for row in &table.foot.rows {
            rows.push(self.table_row(row, &aligns, true, 0, &mut foot_grid));
        }
        for row in rows {
            let _ = write!(out, "\n{row}");
        }
        out.push_str("\n|}");
        out
    }

    fn body_rows(&mut self, body: &TableBody, aligns: &[Alignment]) -> Vec<String> {
        let mut head_grid = RowSpanGrid::new(aligns.len());
        let mut rows: Vec<String> = body
            .head
            .iter()
            .map(|row| self.table_row(row, aligns, true, 0, &mut head_grid))
            .collect();
        let mut body_grid = RowSpanGrid::new(aligns.len());
        rows.extend(
            body.body.iter().map(|row| {
                self.table_row(row, aligns, false, body.row_head_columns, &mut body_grid)
            }),
        );
        rows
    }

    fn table_row(
        &mut self,
        row: &Row,
        aligns: &[Alignment],
        header: bool,
        head_columns: i64,
        grid: &mut RowSpanGrid,
    ) -> String {
        let mut out = format!("|-{}", render_html_attr(&row.attr));
        let head_columns = usize::try_from(head_columns).unwrap_or(0);
        for (column, cell) in grid.place(&row.cells) {
            let rendered = self.cell(cell, aligns.get(column), header || column < head_columns);
            let _ = write!(out, "\n{rendered}");
        }
        out
    }

    fn cell(&mut self, cell: &Cell, col_align: Option<&Alignment>, header: bool) -> String {
        let marker = if header { '!' } else { '|' };
        let effective = match &cell.align {
            Alignment::AlignDefault => col_align.unwrap_or(&Alignment::AlignDefault),
            explicit => explicit,
        };
        let mut attrs = Vec::new();
        if !cell.attr.id.is_empty() {
            attrs.push(format!("id=\"{}\"", escape_identity(&cell.attr.id)));
        }
        if !cell.attr.classes.is_empty() {
            attrs.push(format!(
                "class=\"{}\"",
                escape_identity(&cell.attr.classes.join(" "))
            ));
        }
        if cell.row_span != 1 {
            attrs.push(format!("rowspan=\"{}\"", cell.row_span));
        }
        if cell.col_span != 1 {
            attrs.push(format!("colspan=\"{}\"", cell.col_span));
        }
        if let Some(style) = alignment_style(effective) {
            attrs.push(format!("style=\"{style}\""));
        }
        for (key, value) in &cell.attr.attributes {
            let name = if is_known_attribute(key) {
                key.to_string()
            } else {
                format!("data-{key}")
            };
            attrs.push(format!("{name}=\"{}\"", escape_attr(value)));
        }
        let body = self.block_seq(&cell.content, self.html, false);
        let content = body.trim_end_matches('\n');
        let gap = if content.starts_with('\n') { "" } else { " " };
        match (attrs.is_empty(), content.is_empty()) {
            (true, true) => marker.to_string(),
            (true, false) => format!("{marker}{gap}{content}"),
            (false, true) => format!("{marker} {}|", attrs.join(" ")),
            (false, false) => format!("{marker} {}|{gap}{content}", attrs.join(" ")),
        }
    }

    /// Render an inline run without the breaking spaces at its edges.
    fn inlines(&mut self, inlines: &[Inline]) -> String {
        self.flow(inlines).text
    }

    /// Render an inline run, keeping any leading and trailing whitespace. Used for content nested in a
    /// formatting wrapper (a span, emphasis, …), where an edge space sits inside the markup and is
    /// significant, unlike a block boundary where edge whitespace is dropped.
    fn inlines_keep_edges(&mut self, inlines: &[Inline]) -> String {
        let flow = self.flow(inlines);
        flow.with_edges(true, true)
    }

    /// Render an inline run, reporting the breaking spaces at its edges apart from the text so the
    /// caller can keep each one only where text shares its line.
    fn flow(&mut self, inlines: &[Inline]) -> Flow {
        let mut flow = Flow::default();
        self.push_inlines(inlines, &mut flow);
        flow.trailing = flow.pending && !flow.text.ends_with('\n');
        flow
    }

    fn push_inlines(&mut self, inlines: &[Inline], flow: &mut Flow) {
        // `[[` would read as an internal-link opener; an empty `<nowiki/>` breaks the pair.
        let mut after_bracket = false;
        for inline in inlines {
            let follows_bracket = std::mem::take(&mut after_bracket);
            match inline {
                Inline::SoftBreak if self.wrap == WrapMode::Preserve && !self.single_line => {
                    if flow.text.is_empty() {
                        flow.leading = Some('\n');
                    } else {
                        flow.text.push('\n');
                    }
                    flow.pending = false;
                }
                Inline::Space | Inline::SoftBreak => flow.pending = true,
                // Markup-free wrappers share the surrounding flow, edge spaces included.
                Inline::SmallCaps(inner) | Inline::Cite(_, inner) => self.push_inlines(inner, flow),
                _ => {
                    let rendered = self.inline(inline);
                    if rendered.is_empty() {
                        continue;
                    }
                    flow.space();
                    // A link nested in a link label renders as a span, which needs no guard.
                    let opens_bracket = match inline {
                        Inline::Link(..) => !self.in_link,
                        Inline::Image(..) => true,
                        _ => false,
                    };
                    if opens_bracket && follows_bracket {
                        flow.text.push_str("<nowiki/>");
                    }
                    after_bracket = matches!(inline, Inline::Str(_)) && rendered.ends_with('[');
                    flow.text.push_str(&rendered);
                }
            }
        }
    }

    /// Render the lines of a line block as one flow, each line after the first opening with a
    /// break.
    fn line_block(&mut self, lines: &[Vec<Inline>]) -> Flow {
        let mut flow = Flow::default();
        for (index, line) in lines.iter().enumerate() {
            if index > 0 {
                flow.space();
                flow.text.push_str("<br />\n");
            }
            self.push_inlines(line, &mut flow);
        }
        flow.trailing = flow.pending && !flow.text.ends_with('\n');
        flow
    }

    fn inline(&mut self, inline: &Inline) -> String {
        match inline {
            Inline::Str(text) if self.in_term => {
                escape_text(text).replace(':', "<nowiki>:</nowiki>")
            }
            Inline::Str(text) => escape_text(text),
            Inline::Emph(inlines) => format!("''{}''", self.inlines_keep_edges(inlines)),
            Inline::Strong(inlines) => format!("'''{}'''", self.inlines_keep_edges(inlines)),
            Inline::Strikeout(inlines) => format!("<s>{}</s>", self.inlines_keep_edges(inlines)),
            Inline::Superscript(inlines) => {
                format!("<sup>{}</sup>", self.inlines_keep_edges(inlines))
            }
            Inline::Subscript(inlines) => {
                format!("<sub>{}</sub>", self.inlines_keep_edges(inlines))
            }
            Inline::Underline(inlines) => format!("<u>{}</u>", self.inlines_keep_edges(inlines)),
            Inline::SmallCaps(inlines) | Inline::Cite(_, inlines) => self.inlines(inlines),
            Inline::Quoted(kind, inlines) => {
                let (open, close) = quote_marks(kind);
                format!("{open}{}{close}", self.inlines_keep_edges(inlines))
            }
            Inline::Code(_, text) => format!("<code>{}</code>", escape_text(text)),
            // Preserve soft breaks only inside multiline constructs; otherwise use spaces.
            Inline::SoftBreak if self.wrap == WrapMode::Preserve && !self.single_line => {
                "\n".to_owned()
            }
            Inline::Space | Inline::SoftBreak => " ".to_owned(),
            Inline::LineBreak => "<br />\n".to_owned(),
            Inline::Math(kind, text) => {
                let display = match kind {
                    MathType::InlineMath => "inline",
                    MathType::DisplayMath => "block",
                };
                format!("<math display=\"{display}\">{text}</math>")
            }
            Inline::RawInline(format, text) => raw_passthrough(format, text),
            Inline::Link(attr, inlines, target) => self.link(attr, inlines, target),
            Inline::Image(attr, inlines, target) => self.image(attr, inlines, target),
            Inline::Span(attr, inlines) => {
                format!(
                    "<span{}>{}</span>",
                    render_html_attr(attr),
                    self.inlines_keep_edges(inlines)
                )
            }
            Inline::Note(blocks) => self.note(blocks),
        }
    }

    fn link(&mut self, attr: &Attr, inlines: &[Inline], target: &Target) -> String {
        if self.in_link {
            return format!(
                "<span{}>{}</span>",
                render_html_attr(attr),
                self.inlines_keep_edges(inlines)
            );
        }
        self.in_link = true;
        let rendered = self.link_markup(inlines, target);
        self.in_link = false;
        rendered
    }

    fn link_markup(&mut self, inlines: &[Inline], target: &Target) -> String {
        let label = self.inlines(inlines);
        let url = &target.url;
        // A fragment never decides between external and wiki-link syntax.
        let before_fragment = url.split_once('#').map_or(url.as_str(), |(head, _)| head);
        if is_external_uri(before_fragment) {
            if let [Inline::Str(text)] = inlines
                && is_valid_uri(url, true)
                && label_escapes_to(text, url)
            {
                url.to_string()
            } else {
                format!("[{url} {label}]")
            }
        } else {
            let destination = target.url.strip_prefix('/').unwrap_or(&target.url);
            if label == target.url.as_str() {
                format!("[[{destination}]]")
            } else {
                format!("[[{destination}|{label}]]")
            }
        }
    }

    fn image(&mut self, attr: &Attr, inlines: &[Inline], target: &Target) -> String {
        if is_external_uri(&target.url) {
            return format!("<nowiki></nowiki>{}<nowiki></nowiki>", target.url);
        }
        let mut parts = vec![format!("File:{}", target.url)];
        let alt = self.inlines(inlines);
        let is_figure = target.title == "fig:";
        if is_figure {
            parts.push("thumb".to_owned());
            parts.push("none".to_owned());
        } else if let Some(size) = image_size(attr) {
            parts.push(size);
        }
        if !attr.classes.is_empty() {
            parts.push(format!("class={}", attr.classes.join(" ")));
        }
        if is_figure {
            if !alt.is_empty() {
                parts.push(format!("alt={alt}"));
                parts.push(alt);
            }
        } else {
            let caption = if alt.is_empty() {
                target.title.to_string()
            } else {
                alt
            };
            if !caption.is_empty() {
                parts.push(caption);
            }
        }
        format!("[[{}]]", parts.join("|"))
    }

    fn note(&mut self, blocks: &[Block]) -> String {
        self.has_notes = true;
        let body = self.blocks(blocks);
        format!("<ref>{}</ref>", body.trim_end_matches('\n'))
    }
}

/// A rendered inline run. A breaking space survives only between text on the same line, so the
/// spaces at the run's edges are kept apart for the caller to place.
#[derive(Debug, Default)]
struct Flow {
    text: String,
    /// A space waits for the next rendered inline.
    pending: bool,
    /// The space or kept line break before the text.
    leading: Option<char>,
    trailing: bool,
}

impl Flow {
    /// Settle a waiting space before more text: with nothing before it, it marks the leading edge;
    /// at the start of a line it vanishes.
    fn space(&mut self) {
        if std::mem::take(&mut self.pending) {
            if self.text.is_empty() {
                self.leading.get_or_insert(' ');
            } else if !self.text.ends_with('\n') {
                self.text.push(' ');
            }
        }
    }

    /// The text with the edge spaces kept where `leading` and `trailing` allow.
    fn with_edges(self, leading: bool, trailing: bool) -> String {
        let mut out = String::with_capacity(self.text.len() + 2);
        if leading && let Some(edge) = self.leading {
            out.push(edge);
        }
        out.push_str(&self.text);
        if trailing && self.trailing {
            out.push(' ');
        }
        out
    }
}

/// Join already-rendered blocks with the spacing each consecutive pair calls for. An empty
/// paragraph renders nothing but leaves a blank line before the next block. When `nested`, the
/// sequence fills a container, and a leading rule or empty paragraph sets the content off from the
/// container's opening by a blank line.
fn join_blocks(rendered: &[(&Block, String)], html: bool, nested: bool) -> String {
    let mut out = String::new();
    let mut last: Option<&Block> = None;
    let opens_empty = opens_with_empty_para(rendered);
    let mut skipped_para = false;
    for (block, core) in rendered {
        if core.is_empty() {
            skipped_para |= last.is_some();
            continue;
        }
        let gap = match last {
            Some(_) if skipped_para => "\n\n",
            Some(prev) => separator(prev, block, html),
            None if nested && (opens_empty || matches!(block, Block::HorizontalRule)) => "\n\n",
            None => "",
        };
        skipped_para = false;
        // A blank line absorbs the newlines that open the next block.
        let core = if gap == "\n\n" {
            core.trim_start_matches('\n')
        } else {
            core
        };
        if core.is_empty() {
            continue;
        }
        out.push_str(gap);
        out.push_str(core);
        last = Some(block);
    }
    out
}

/// Whether a rendered block sequence opens with an empty paragraph.
fn opens_with_empty_para(rendered: &[(&Block, String)]) -> bool {
    matches!(rendered.first(), Some((Block::Para(_), core)) if core.is_empty())
}

/// The separator between two consecutive rendered blocks. Inside an HTML list item a blank line
/// follows a block that closes a standalone construct (a heading, rule, or list) and precedes a
/// rule; everything else is joined by a single newline. At the top level a plain block, code block,
/// raw block, or blockquote joins to the next block with a single newline unless that block is a
/// rule, which always stands off by a blank line; any other pairing is separated by a blank line.
fn separator(prev: &Block, next: &Block, html: bool) -> &'static str {
    if html {
        if needs_trailing_blank(prev) || matches!(next, Block::HorizontalRule) {
            "\n\n"
        } else {
            "\n"
        }
    } else if joins_tightly(prev) && !matches!(next, Block::HorizontalRule) {
        "\n"
    } else {
        "\n\n"
    }
}

/// Whether, outside an HTML list item, a block joins the block after it with a single newline.
fn joins_tightly(block: &Block) -> bool {
    matches!(
        block,
        Block::Plain(_) | Block::CodeBlock(..) | Block::RawBlock(..) | Block::BlockQuote(_)
    )
}

/// Whether, inside an HTML list item, a block is set off from what follows by a blank line.
fn needs_trailing_blank(block: &Block) -> bool {
    matches!(
        block,
        Block::Header(..)
            | Block::HorizontalRule
            | Block::BulletList(_)
            | Block::OrderedList(..)
            | Block::DefinitionList(_)
            | Block::Figure(..)
            | Block::Div(..)
            | Block::Table(_)
    )
}

/// A compact-list line: the marker run, then the item text after a separating space. An item that
/// renders to nothing carries the bare marker with no trailing space.
fn marked_line(prefix: &str, text: &str) -> String {
    let text = text.trim_end_matches('\n');
    if text.is_empty() {
        prefix.to_owned()
    } else {
        format!("{prefix} {text}")
    }
}

/// A paragraph: wrapped in `<p>` inside an HTML list item, otherwise bare text guarded against
/// reading as block markup, without the newlines a trailing line break leaves. `open` tells
/// whether markup before the paragraph shares its first line.
fn paragraph(mut flow: Flow, html: bool, open: bool) -> String {
    if html {
        format!("<p>{}</p>", flow.with_edges(true, true))
    } else {
        flow.text = trim_newlines(flow.text);
        guarded_paragraph(flow, open)
    }
}

/// Drop the newlines that end a text block, which the separator to the next block replaces.
fn trim_newlines(mut text: String) -> String {
    text.truncate(text.trim_end_matches('\n').len());
    text
}

/// Guard a bare paragraph whose text would otherwise be read as block markup at the start of a line:
/// a leading list, definition, or indentation marker is neutralized with an empty `<nowiki></nowiki>`.
/// A leading space stays when the guard or other markup (`open`) precedes it on the line.
fn guarded_paragraph(flow: Flow, open: bool) -> String {
    if flow.text.starts_with(['*', '#', ':', ';']) {
        format!("<nowiki></nowiki>{}", flow.with_edges(true, false))
    } else {
        flow.with_edges(open, false)
    }
}

/// The anchor `MediaWiki` derives for a section heading: its plain-text content with spaces turned
/// into underscores. A heading whose explicit id already equals this needs no separate anchor.
fn section_anchor(inlines: &[Inline]) -> String {
    plain_text_with_quotes(inlines).replace(' ', "_")
}

fn alignment_style(align: &Alignment) -> Option<&'static str> {
    match align {
        Alignment::AlignLeft => Some("text-align: left;"),
        Alignment::AlignRight => Some("text-align: right;"),
        Alignment::AlignCenter => Some("text-align: center;"),
        Alignment::AlignDefault => None,
    }
}

/// The `<ol …>` opening tag for an ordered list that must use HTML form: a `start` attribute when
/// the first number is not one, followed by the numeral style as a `list-style-type`.
fn ordered_open_tag(attrs: &ListAttributes) -> String {
    let mut tag = String::from("<ol");
    if attrs.start != 1 {
        let _ = write!(tag, " start=\"{}\"", attrs.start);
    }
    if !matches!(attrs.style, ListNumberStyle::DefaultStyle) {
        let _ = write!(
            tag,
            " style=\"list-style-type: {};\"",
            list_style_type(attrs.style)
        );
    }
    tag.push('>');
    tag
}

fn list_style_type(style: ListNumberStyle) -> &'static str {
    match style {
        ListNumberStyle::DefaultStyle | ListNumberStyle::Decimal => "decimal",
        ListNumberStyle::LowerAlpha => "lower-alpha",
        ListNumberStyle::UpperAlpha => "upper-alpha",
        ListNumberStyle::LowerRoman => "lower-roman",
        ListNumberStyle::UpperRoman => "upper-roman",
        ListNumberStyle::Example => "example",
    }
}

/// Whether a list can be rendered in the compact prefix notation rather than HTML tags. An ordered
/// list qualifies only with a default numeral style starting at one; every item must be simple.
fn is_simple_list(block: &Block) -> bool {
    match block {
        Block::BulletList(items) => items.iter().all(|item| is_simple_item(item)),
        Block::OrderedList(attrs, items) => {
            attrs.start == 1
                && matches!(
                    attrs.style,
                    ListNumberStyle::DefaultStyle | ListNumberStyle::Decimal
                )
                && items.iter().all(|item| is_simple_item(item))
        }
        Block::DefinitionList(items) => is_simple_definition_list(items),
        _ => false,
    }
}

/// Whether a definition list fits the compact notation: every definition is itself a compact item.
fn is_simple_definition_list(items: &[(Vec<Inline>, Vec<Vec<Block>>)]) -> bool {
    items.iter().all(|(_, definitions)| {
        definitions
            .iter()
            .all(|definition| is_simple_item(definition))
    })
}

/// Whether a list item fits the compact notation: empty, a single text block, or a single text block
/// followed by one sublist that is itself simple.
fn is_simple_item(item: &[Block]) -> bool {
    match item {
        [] | [Block::Plain(_) | Block::Para(_)] => true,
        [Block::Plain(_) | Block::Para(_), sublist] | [sublist] => is_simple_list(sublist),
        _ => false,
    }
}

/// Render a code block: a `<syntaxhighlight>` element for the first class naming a known
/// highlighting language (with a `line` flag for line numbering), else an escaped `<pre>` carrying
/// any classes.
fn code_block(attr: &Attr, text: &str) -> String {
    if let Some(language) = attr
        .classes
        .iter()
        .find(|class| is_highlight_language(class))
    {
        let mut numbered = String::new();
        if attr.classes.iter().any(|class| is_number_lines(class)) {
            numbered.push_str(" line");
            if let Some(start) = attribute_value(attr, "startFrom") {
                let _ = write!(numbered, " start=\"{}\"", escape_attr(start));
            }
        }
        format!("<syntaxhighlight lang=\"{language}\"{numbered}>{text}</syntaxhighlight>")
    } else if attr.classes.is_empty() {
        format!("<pre>{}</pre>", escape_text(text))
    } else {
        format!(
            "<pre class=\"{}\">{}</pre>",
            escape_identity(&attr.classes.join(" ")),
            escape_text(text)
        )
    }
}

fn is_number_lines(class: &str) -> bool {
    matches!(class, "numberLines" | "number-lines" | "numberlines")
}

/// The `WxHpx` size descriptor for an image, derived from its `width`/`height` attributes with each
/// resolved to a whole pixel count. A percentage or otherwise unresolvable dimension is treated as
/// absent; the result is `None` when neither axis resolves.
fn image_size(attr: &Attr) -> Option<String> {
    let pixels = |key| {
        attribute_value(attr, key)
            .and_then(parse_dimension)
            .and_then(|dimension| dimension_pixels(&dimension))
    };
    match (pixels("width"), pixels("height")) {
        (Some(w), Some(h)) => Some(format!("{w}x{h}px")),
        (Some(w), None) => Some(format!("{w}px")),
        (None, Some(h)) => Some(format!("x{h}px")),
        (None, None) => None,
    }
}

/// Emit a raw-passthrough payload verbatim when its format is one `MediaWiki` carries directly
/// (`MediaWiki` markup or HTML); otherwise drop it.
fn raw_passthrough(format: &Format, text: &str) -> String {
    if format.0.eq_ignore_ascii_case("mediawiki") || format.0.eq_ignore_ascii_case("html") {
        text.to_owned()
    } else {
        String::new()
    }
}

/// Whether a URL is an absolute reference to an external resource: a valid URI whose scheme is drawn
/// from the known set. Internal references (page names, anchors, relative paths, and malformed
/// addresses) use wiki-link syntax instead.
fn is_external_uri(url: &str) -> bool {
    url.split_once(':')
        .is_some_and(|(scheme, _)| is_known_scheme(scheme))
        && is_valid_uri(url, true)
}

fn escape_text(text: &str) -> String {
    let has_droppable = text
        .bytes()
        .any(|byte| byte < 0x20 && byte != b'\t' && byte != b'\n');
    if !has_droppable {
        return escape_xml(text, true);
    }
    let stripped: String = text
        .chars()
        .filter(|&ch| (ch as u32) >= 0x20 || ch == '\t' || ch == '\n')
        .collect();
    escape_xml(&stripped, true)
}

fn is_highlight_language(name: &str) -> bool {
    HIGHLIGHT_LANGUAGES.lines().any(|language| language == name)
}

/// Source languages recognized for `<syntaxhighlight>`, one per line: the lexer names and aliases
/// of the wiki's highlighter. The match is case-sensitive; any other class falls back to `<pre>`.
const HIGHLIGHT_LANGUAGES: &str = include_str!("mediawiki/highlight-languages.txt");

#[cfg(test)]
mod tests;
