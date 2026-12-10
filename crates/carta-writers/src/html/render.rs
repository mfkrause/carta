//! Block and inline serialization: the `State` walker that renders the document tree.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fmt::Write as _;

use carta_ast::{
    Alignment, Attr, Block, Caption, Cell, Inline, ListAttributes, ListNumberStyle, MathType, Row,
    Table, TableBody, Target, Text,
};
use carta_core::sections::{
    SECTION_CLASS, merges_into_section, section_heading, without_section_class,
};
#[cfg(feature = "highlight")]
use carta_highlight::{SourceLine, Token};

use crate::common::normalized_table;
use crate::common::{RowSpanGrid, checkbox_state, ordered_marker, quote_marks};
#[cfg(feature = "highlight")]
use crate::highlight::{is_number_lines_class, plain_source_lines, start_line};

use super::helpers::{
    alignment_style, anchor_prefix, append_trailing_newline, cell_attr, cell_attr_html4, colgroup,
    dissolved_section_id, has_table_head, header_tag, heading_attr_html4, image,
    is_html_raw_format, is_implicit_figure, list_style_type, ordered_list_type, raw_passthrough,
    render_attr_into, table_width_style, title_attr,
};
#[cfg(feature = "highlight")]
use super::helpers::{render_id_into, render_keyvals_into};
use super::{
    AttrOrder, BREAK, Flavor, MathOutput, OPAQUE, OPAQUE_END, SOFT, STACK_RED_ZONE, STACK_SEGMENT,
    State, escape_attr, escape_attr_into, escape_text_into, escape_url_into, escape_words_into,
    fill_math, fragment_prefix, protect, span_element, webtex_image,
};

impl State<'_> {
    /// Render a block sequence into `out`, one block per line. A block that renders to nothing (such
    /// as an empty paragraph) contributes neither output nor a separating newline.
    pub(super) fn blocks(&mut self, out: &mut String, blocks: &[Block]) {
        self.blocks_separated(out, blocks, "\n");
    }

    /// Render blocks with `separator` between those that print.
    fn blocks_separated(&mut self, out: &mut String, blocks: &[Block], separator: &str) {
        stacker::maybe_grow(STACK_RED_ZONE, STACK_SEGMENT, || {
            let mut wrote_any = false;
            for block in blocks {
                let checkpoint = out.len();
                if wrote_any {
                    out.push_str(separator);
                }
                let body_start = out.len();
                self.block(out, block);
                if out.len() == body_start {
                    out.truncate(checkpoint);
                } else {
                    wrote_any = true;
                }
            }
        });
    }

    fn block(&mut self, out: &mut String, block: &Block) {
        let nested = self.nested;
        self.nested = nested || !matches!(block, Block::Div(..));
        self.block_content(out, block, nested);
        self.nested = nested;
    }

    /// Render one block; `nested` tells whether the block itself sits inside a non-division block.
    fn block_content(&mut self, out: &mut String, block: &Block, nested: bool) {
        match block {
            Block::Plain(inlines) => {
                let start = out.len();
                self.inlines(out, inlines);
                // A plain block with inlines keeps its line even when they print nothing.
                if out.len() == start && !inlines.is_empty() {
                    out.push(OPAQUE);
                    out.push(OPAQUE_END);
                }
            }
            Block::Para(inlines) => {
                if inlines.is_empty() {
                    return;
                }
                out.push_str("<p>");
                self.inlines(out, inlines);
                out.push_str("</p>");
            }
            Block::Header(level, attr, inlines) => {
                // A heading outside any section lists its identifier first.
                let order = if nested {
                    AttrOrder::Standard
                } else {
                    AttrOrder::Header
                };
                self.heading(out, *level, attr, inlines, order);
            }
            Block::CodeBlock(attr, text) => self.code_block(out, attr, text),
            Block::RawBlock(format, text) => {
                // Empty raw markup for this dialect still holds its line.
                if is_html_raw_format(&format.0, self.flavor) && text.is_empty() {
                    out.push(OPAQUE);
                    out.push(OPAQUE_END);
                } else {
                    out.push_str(&raw_passthrough(&format.0, text, self.flavor));
                }
            }
            Block::BlockQuote(blocks) => self.block_quote(out, blocks),
            Block::BulletList(items) => self.bullet_list(out, items),
            Block::OrderedList(attrs, items) => self.ordered_list(out, attrs, items),
            Block::DefinitionList(items) => self.definition_list(out, items),
            Block::Div(attr, blocks) => {
                if let Some(incremental) = self.incremental_region(attr) {
                    self.incremental_blocks(out, blocks, incremental);
                    return;
                }
                if blocks.len() == 1
                    && attr
                        .attributes
                        .iter()
                        .any(|(key, value)| key == "wrapper" && value == "1")
                {
                    let attr = Attr {
                        attributes: attr
                            .attributes
                            .iter()
                            .filter(|(key, _)| key != "wrapper")
                            .cloned()
                            .collect(),
                        ..attr.as_ref().clone()
                    };
                    let mut content = String::new();
                    self.blocks(&mut content, blocks);
                    let mut attributes = String::new();
                    render_attr_into(&mut attributes, &attr, AttrOrder::Standard, self.flavor);
                    // raw markup is no element of this writer's to carry the attributes
                    let raw = matches!(blocks.as_slice(), [Block::RawBlock(..)]);
                    if !raw && let Some(end) = content.find('>') {
                        let position = if content[..end].ends_with(" /") {
                            end - 2
                        } else {
                            end
                        };
                        content.insert_str(position, &attributes);
                    }
                    if content.is_empty() && !attributes.is_empty() {
                        // the wrapper's own attributes keep its line when its block renders nothing
                        content.push(OPAQUE);
                        content.push(OPAQUE_END);
                    }
                    out.push_str(&content);
                    return;
                }
                self.division(out, attr, blocks);
            }
            Block::Figure(attr, caption, blocks) => self.figure(out, attr, caption, blocks),
            Block::HorizontalRule => out.push_str("<hr />"),
            Block::LineBlock(lines) => self.line_block(out, lines),
            Block::Table(table) => self.table(out, table),
        }
    }

    /// A block quote; on a slide, a quote holding only a list instead toggles whether that list
    /// reveals its items one at a time, and writes no quote.
    fn block_quote(&mut self, out: &mut String, blocks: &[Block]) {
        let toggles = self.flavor == Flavor::Slides
            && matches!(
                blocks,
                [Block::BulletList(_) | Block::OrderedList(..) | Block::DefinitionList(_)]
            );
        if toggles {
            self.incremental_blocks(out, blocks, !self.incremental);
        } else {
            out.push_str("<blockquote>\n");
            self.blocks(out, blocks);
            out.push_str("\n</blockquote>");
        }
    }

    /// Renders `blocks` with their lists revealing items one at a time exactly when `incremental`.
    fn incremental_blocks(&mut self, out: &mut String, blocks: &[Block], incremental: bool) {
        let outer = std::mem::replace(&mut self.incremental, incremental);
        self.blocks(out, blocks);
        self.incremental = outer;
    }

    /// The incremental setting a slide division sets for the lists inside it: a division whose only
    /// attribute is the class `incremental` or `nonincremental`, which renders no element.
    fn incremental_region(&self, attr: &Attr) -> Option<bool> {
        if self.flavor != Flavor::Slides || !attr.id.is_empty() || !attr.attributes.is_empty() {
            return None;
        }
        match attr.classes.as_slice() {
            [class] if class == "incremental" => Some(true),
            [class] if class == "nonincremental" => Some(false),
            _ => None,
        }
    }

    /// Render a heading with its attributes in `order`. A heading deeper than level six becomes a
    /// `heading` paragraph.
    fn heading(
        &mut self,
        out: &mut String,
        level: i64,
        attr: &Attr,
        inlines: &[Inline],
        order: AttrOrder,
    ) {
        let (tag, attr) = if level > 6 {
            let mut classes = vec![Text::from("heading")];
            classes.extend(attr.classes.iter().cloned());
            let attr = Attr {
                id: attr.id.clone(),
                classes,
                attributes: attr.attributes.clone(),
            };
            ("p", Cow::Owned(attr))
        } else {
            (header_tag(level), Cow::Borrowed(attr))
        };
        let _ = write!(out, "<{tag}");
        if self.flavor.is_html5_family() {
            render_attr_into(out, &attr, order, self.flavor);
        } else {
            render_attr_into(out, &heading_attr_html4(&attr), order, self.flavor);
        }
        out.push('>');
        self.inlines(out, inlines);
        let _ = write!(out, "</{tag}>");
    }

    /// Render a division. In html5 dialects a division with the section class becomes a
    /// `<section>`; html4 keeps a `<div>` but drops that class from a heading's section. A heading's
    /// section that adds nothing but an identifier dissolves into its heading.
    fn division(&mut self, out: &mut String, attr: &Attr, blocks: &[Block]) {
        let led = section_heading(attr, blocks).is_some();
        // Outside nested blocks, only a division that became its heading's section opens one.
        let heading = led && (self.nested || merges_into_section(attr, blocks));
        if heading
            && !self.section_divs
            && !matches!(self.flavor, Flavor::Epub2 | Flavor::Epub3)
            && let Some((Block::Header(level, heading, inlines), rest)) = blocks.split_first()
            && let Some(id) = dissolved_section_id(attr, heading)
        {
            let heading = Attr {
                id: id.clone(),
                ..heading.as_ref().clone()
            };
            self.heading(out, *level, &heading, inlines, AttrOrder::Header);
            if !rest.is_empty() {
                out.push('\n');
                self.blocks(out, rest);
            }
            return;
        }
        let section = match self.flavor {
            Flavor::Html5 | Flavor::Slides | Flavor::Epub3 => {
                attr.classes.iter().any(|class| class == SECTION_CLASS)
            }
            Flavor::Html4 => heading && !self.section_divs,
            Flavor::Epub2 => false,
        };
        let tag = if section && self.flavor.is_html5_family() {
            "section"
        } else {
            "div"
        };
        let mut attr = if section {
            Cow::Owned(Attr {
                id: attr.id.clone(),
                classes: without_section_class(attr).cloned().collect(),
                attributes: attr.attributes.clone(),
            })
        } else {
            Cow::Borrowed(attr)
        };
        if self.section_divs
            && led
            && let Some(Block::Header(level, ..)) = blocks.first()
        {
            let class = Text::from(format!("level{level}"));
            let classes = &mut attr.to_mut().classes;
            classes.retain(|existing| *existing != class);
            let after_marker = classes.first().is_some_and(|first| first == SECTION_CLASS);
            classes.insert(usize::from(after_marker), class);
        }
        let _ = write!(out, "<{tag}");
        render_attr_into(out, &attr, AttrOrder::Standard, self.flavor);
        out.push_str(">\n");
        match blocks.split_first() {
            // Keep the line after a section heading even when the rest renders empty.
            Some((first, rest)) if led && !rest.is_empty() => {
                self.block(out, first);
                out.push('\n');
                self.blocks(out, rest);
            }
            // Whitespace between columns would show as a gap in an inline-block layout.
            _ if attr.classes.iter().any(|class| class == "columns") => {
                self.blocks_separated(out, blocks, "");
            }
            _ => self.blocks(out, blocks),
        }
        let _ = write!(out, "\n</{tag}>");
    }

    /// Render a code block. A block whose class names a known syntax definition (or that requests
    /// line numbering) is colorized inside the `div.sourceCode` scaffolding; anything else stays a
    /// plain `<pre><code>`. Every code block advances the sequence counter so a colorized block
    /// without its own identifier gets a stable `cbN` one, whatever plain blocks precede it.
    fn code_block(&mut self, out: &mut String, attr: &Attr, text: &str) {
        self.code_block_id += 1;
        let (attr, text) = if self.literate_code && crate::common::is_literate_code(attr) {
            #[cfg(feature = "highlight")]
            let attr = self.literate_code_attr(attr);
            #[cfg(not(feature = "highlight"))]
            let attr = attr.clone();
            let text = if text.is_empty() {
                String::new()
            } else {
                let mut lines = String::new();
                for line in text.split('\n') {
                    lines.push_str("> ");
                    lines.push_str(line);
                    lines.push('\n');
                }
                lines
            };
            (Cow::Owned(attr), Cow::Owned(text))
        } else {
            (Cow::Borrowed(attr), Cow::Borrowed(text))
        };
        #[cfg(feature = "highlight")]
        if self.code_block_highlighted(out, &attr, &text) {
            return;
        }
        out.push_str("<pre");
        render_attr_into(out, &attr, AttrOrder::Standard, self.flavor);
        out.push('>');
        out.push(OPAQUE);
        out.push_str("<code>");
        escape_attr_into(out, &text);
        out.push_str("</code>");
        out.push(OPAQUE_END);
        out.push_str("</pre>");
    }

    #[cfg(feature = "highlight")]
    fn literate_code_attr(&self, attr: &Attr) -> Attr {
        let mut attr = attr.clone();
        if self
            .highlighter
            .as_ref()
            .is_some_and(|highlighter| highlighter.registry().is_known("literatehaskell"))
        {
            for class in &mut attr.classes {
                if class == "haskell" {
                    *class = "literatehaskell".into();
                }
            }
        }
        attr
    }

    /// Emit the colorized form of a code block, returning whether it applied. It does not when
    /// highlighting is off, or when the block neither names a known language nor numbers its lines;
    /// the caller then renders the plain form.
    #[cfg(feature = "highlight")]
    fn code_block_highlighted(&self, out: &mut String, attr: &Attr, text: &str) -> bool {
        let Some(highlighter) = self.highlighter.clone() else {
            return false;
        };
        let numbered = attr.classes.iter().any(is_number_lines_class);
        let language = attr
            .classes
            .iter()
            .find(|class| highlighter.registry().is_known(class.as_str()));
        if language.is_none() && !numbered {
            return false;
        }
        let lines = match language {
            Some(language) => highlighter
                .highlight(language.as_str(), text)
                .unwrap_or_default(),
            None => plain_source_lines(text),
        };
        let canonical =
            language.and_then(|language| highlighter.registry().canonical_name(language.as_str()));
        self.emit_source_block(out, attr, canonical, numbered, &lines);
        true
    }

    /// Emit the colorized form of inline code, returning whether it applied. It does not when
    /// highlighting is off, or when the span neither names a known language nor numbers its lines,
    /// leaving the caller to render the plain `<code>`. The class list leads with the `sourceCode`
    /// marker and the resolved language, then carries the span's remaining classes once each; a
    /// `startFrom` other than 1 sets the line counter, and the id and key/value pairs follow.
    #[cfg(feature = "highlight")]
    fn code_inline_highlighted(&self, out: &mut String, attr: &Attr, text: &str) -> bool {
        let Some(highlighter) = self.highlighter.clone() else {
            return false;
        };
        let numbered = attr.classes.iter().any(is_number_lines_class);
        let language = attr
            .classes
            .iter()
            .find(|class| highlighter.registry().is_known(class.as_str()));
        if language.is_none() && !numbered {
            return false;
        }
        let lines = match language {
            Some(language) => highlighter
                .highlight(language.as_str(), text)
                .unwrap_or_default(),
            None => plain_source_lines(text),
        };

        out.push_str("<code");
        out.push(BREAK);
        out.push_str("class=\"sourceCode");
        let mut seen = BTreeSet::from(["sourceCode"]);
        if let Some(language) = language {
            let canonical = highlighter
                .registry()
                .canonical_name(language.as_str())
                .unwrap_or(language.as_str());
            out.push(' ');
            escape_attr_into(out, canonical);
            seen.insert(canonical);
        }
        for class in &attr.classes {
            if !seen.insert(class.as_str()) {
                continue;
            }
            out.push(' ');
            escape_attr_into(out, class.as_str());
        }
        out.push('"');
        push_counter_reset(out, BREAK, start_line(attr));
        render_id_into(out, &attr.id, self.flavor);
        render_keyvals_into(out, &attr.attributes, self.flavor);
        out.push('>');

        for (index, line) in lines.iter().enumerate() {
            if index > 0 {
                out.push('\n');
            }
            for token in line {
                emit_token(out, token);
            }
        }
        out.push_str("</code>");
        true
    }

    /// Write the `div.sourceCode` / `pre` / `code` scaffolding and the per-line, per-token spans.
    #[cfg(feature = "highlight")]
    fn emit_source_block(
        &self,
        out: &mut String,
        attr: &Attr,
        language: Option<&str>,
        numbered: bool,
        lines: &[SourceLine],
    ) {
        let block_id = if attr.id.is_empty() {
            format!("cb{}", self.code_block_id)
        } else {
            format!("{}{}", anchor_prefix(&attr.id, self.flavor), attr.id)
        };
        let block_id_attr = escape_attr(&block_id);
        let start = start_line(attr);

        out.push_str("<div");
        out.push(BREAK);
        out.push_str("class=\"sourceCode\"");
        out.push(BREAK);
        let _ = write!(out, "id=\"{block_id_attr}\"");
        render_keyvals_into(out, &attr.attributes, self.flavor);
        out.push('>');

        // one break point lets the `<pre>` tag wrap; nothing after it on the line breaks
        out.push_str("<pre");
        out.push(BREAK);
        out.push_str("class=\"sourceCode");
        if numbered {
            out.push_str(" numberSource");
        }
        // Empty classes stay, so the joined list keeps their separators.
        for class in &attr.classes {
            if class == "sourceCode" {
                continue;
            }
            out.push(' ');
            escape_attr_into(out, class.as_str());
        }
        out.push_str("\">");

        out.push(OPAQUE);
        out.push_str("<code class=\"sourceCode");
        if let Some(language) = language {
            out.push(' ');
            escape_attr_into(out, language);
        }
        out.push('"');
        push_counter_reset(out, ' ', start);
        out.push('>');

        let anchor = source_anchor_attrs(self.flavor, numbered);
        for (index, line) in lines.iter().enumerate() {
            if index > 0 {
                out.push('\n');
            }
            let number = start.saturating_add(i64::try_from(index).unwrap_or(i64::MAX));
            let _ = write!(
                out,
                "<span id=\"{block_id_attr}-{number}\"><a href=\"#{block_id_attr}-{number}\"{anchor}></a>"
            );
            for token in line {
                emit_token(out, token);
            }
            out.push_str("</span>");
        }

        out.push_str("</code>");
        out.push(OPAQUE_END);
        out.push_str("</pre></div>");
    }

    fn bullet_list(&mut self, out: &mut String, items: &[Vec<Block>]) {
        // XHTML 1.1 lists require at least one item.
        if self.flavor == Flavor::Epub2 && items.is_empty() {
            return;
        }
        // A list without items counts as a task list: every one of its items is a task.
        if items.iter().all(|item| checkbox_state(item).is_some()) {
            out.push_str("<ul class=\"task-list\">\n");
        } else {
            out.push_str("<ul>\n");
        }
        self.list_items(out, items, None);
        out.push_str("</ul>");
    }

    fn ordered_list(&mut self, out: &mut String, attrs: &ListAttributes, items: &[Vec<Block>]) {
        if self.flavor == Flavor::Epub2 && items.is_empty() {
            return;
        }
        // XHTML 1.1 excludes `start`; literal markers keep the requested numbering.
        let explicit_markers = self.flavor == Flavor::Epub2 && attrs.start != 1;
        out.push_str("<ol");
        if attrs.start != 1 && !explicit_markers {
            let _ = write!(out, " start=\"{}\"", attrs.start);
        }
        if matches!(attrs.style, ListNumberStyle::Example) {
            out.push_str(" class=\"example\"");
        }
        if explicit_markers {
            out.push_str(" style=\"list-style-type: none\"");
        } else if self.flavor.is_html5_family() {
            if let Some(kind) = ordered_list_type(attrs.style) {
                let _ = write!(out, " type=\"{kind}\"");
            }
        } else if let Some(name) = list_style_type(attrs.style) {
            let _ = write!(out, " style=\"list-style-type: {name}\"");
        }
        out.push_str(">\n");
        self.list_items(out, items, explicit_markers.then_some(attrs));
        out.push_str("</ol>");
    }

    /// Render each list item's blocks (no surrounding padding) wrapped in `<li>`, each item followed
    /// by a newline.
    fn list_items(
        &mut self,
        out: &mut String,
        items: &[Vec<Block>],
        numbering: Option<&ListAttributes>,
    ) {
        for (index, item) in items.iter().enumerate() {
            out.push_str(if self.incremental {
                "<li class=\"fragment\">"
            } else {
                "<li>"
            });
            if let Some(attrs) = numbering {
                let mut prefix = ordered_marker(attrs.start, index, attrs.style, attrs.delim);
                prefix.push(BREAK);
                let checked = checkbox_state(item);
                if let Some(checked) = checked {
                    prefix.push_str(if checked { "[x] " } else { "[ ] " });
                }
                self.prefixed_item(
                    out,
                    item,
                    &prefix,
                    "",
                    if checked.is_some() { 2 } else { 0 },
                );
            } else {
                match checkbox_state(item) {
                    Some(checked) => self.checkbox_item(out, item, checked),
                    None => self.blocks(out, item),
                }
            }
            out.push_str("</li>\n");
        }
    }

    fn checkbox_item(&mut self, out: &mut String, item: &[Block], checked: bool) {
        let (input, close) = if self.flavor == Flavor::Epub2 {
            (if checked { "[x] " } else { "[ ] " }, "")
        } else {
            (
                if checked {
                    "<label><input type=\"checkbox\" checked=\"\" />"
                } else {
                    "<label><input type=\"checkbox\" />"
                },
                "</label>",
            )
        };
        self.prefixed_item(out, item, input, close, 2);
    }

    /// Render an item with a marker inside its first paragraph.
    fn prefixed_item(
        &mut self,
        out: &mut String,
        item: &[Block],
        prefix: &str,
        suffix: &str,
        skip: usize,
    ) {
        if item.is_empty() {
            out.push_str(prefix);
            out.push_str(suffix);
            return;
        }
        for (index, block) in item.iter().enumerate() {
            if index > 0 {
                out.push('\n');
            }
            match (index, block) {
                (0, Block::Plain(inlines)) => {
                    out.push_str(prefix);
                    self.inlines(out, inlines.get(skip..).unwrap_or_default());
                    out.push_str(suffix);
                }
                (0, Block::Para(inlines)) => {
                    out.push_str("<p>");
                    out.push_str(prefix);
                    self.inlines(out, inlines.get(skip..).unwrap_or_default());
                    out.push_str(suffix);
                    out.push_str("</p>");
                }
                (0, _) => {
                    out.push_str(prefix);
                    self.block(out, block);
                    out.push_str(suffix);
                }
                _ => self.block(out, block),
            }
        }
    }

    fn definition_list(&mut self, out: &mut String, items: &[(Vec<Inline>, Vec<Vec<Block>>)]) {
        if self.flavor == Flavor::Epub2 && items.is_empty() {
            return;
        }
        let class = if self.incremental {
            " class=\"fragment\""
        } else {
            ""
        };
        out.push_str("<dl>");
        for (term, definitions) in items {
            let _ = write!(out, "\n<dt{class}>");
            self.inlines(out, term);
            out.push_str("</dt>");
            for definition in definitions {
                let _ = write!(out, "\n<dd{class}>\n");
                self.blocks(out, definition);
                out.push_str("\n</dd>");
            }
        }
        out.push_str("\n</dl>");
    }

    fn figure(&mut self, out: &mut String, attr: &Attr, caption: &Caption, blocks: &[Block]) {
        if self.flavor.is_html5_family() {
            self.figure_html5(out, attr, caption, blocks);
        } else {
            self.figure_html4(out, attr, caption, blocks);
        }
    }

    fn figure_html5(&mut self, out: &mut String, attr: &Attr, caption: &Caption, blocks: &[Block]) {
        out.push_str("<figure");
        render_attr_into(out, attr, AttrOrder::Standard, self.flavor);
        out.push_str(">\n");
        self.blocks(out, blocks);
        if !caption.long.is_empty() {
            let hidden = if is_implicit_figure(caption, blocks) {
                " aria-hidden=\"true\""
            } else {
                ""
            };
            let _ = write!(out, "\n<figcaption{hidden}>");
            self.blocks(out, &caption.long);
            out.push_str("</figcaption>");
        }
        out.push_str("\n</figure>");
    }

    fn figure_html4(&mut self, out: &mut String, attr: &Attr, caption: &Caption, blocks: &[Block]) {
        out.push_str("<div class=\"float\"");
        render_attr_into(out, attr, AttrOrder::Standard, self.flavor);
        out.push_str(">\n");
        self.blocks(out, blocks);
        if !caption.long.is_empty() {
            out.push_str("\n<div class=\"figcaption\">");
            self.blocks(out, &caption.long);
            out.push_str("</div>");
        }
        out.push_str("\n</div>");
    }

    fn line_block(&mut self, out: &mut String, lines: &[Vec<Inline>]) {
        out.push_str("<div class=\"line-block\">");
        for (index, line) in lines.iter().enumerate() {
            if index > 0 {
                out.push_str("<br />\n");
            }
            self.inlines(out, line);
        }
        out.push_str("</div>");
    }

    fn table(&mut self, out: &mut String, table: &Table) {
        let table = &*normalized_table(table);
        out.push_str("<table");
        render_attr_into(out, &table.attr, AttrOrder::Standard, self.flavor);
        out.push_str(&table_width_style(&table.col_specs));
        out.push('>');
        if !table.caption.long.is_empty() {
            out.push_str("\n<caption>");
            self.blocks(out, &table.caption.long);
            out.push_str("</caption>");
        }
        let aligns: Vec<Alignment> = table
            .col_specs
            .iter()
            .map(|spec| spec.align.clone())
            .collect();
        out.push_str(&colgroup(&table.col_specs, self.flavor));
        if has_table_head(table) {
            out.push_str("\n<thead");
            render_attr_into(out, &table.head.attr, AttrOrder::Standard, self.flavor);
            out.push('>');
            out.push('\n');
            self.rows(out, &table.head.rows, &aligns, true);
            out.push_str("\n</thead>");
        }
        let body_start = out.len();
        for body in &table.bodies {
            self.table_body(out, body, &aligns);
        }
        // Keep footnote numbers in reading order when the footer must precede the bodies.
        let deferred_body = (!self.flavor.is_html5_family() && !table.foot.rows.is_empty())
            .then(|| out.split_off(body_start));
        if !table.foot.rows.is_empty() {
            if table.bodies.is_empty() || deferred_body.is_some() {
                out.push('\n');
            }
            out.push_str("<tfoot");
            render_attr_into(out, &table.foot.attr, AttrOrder::Standard, self.flavor);
            out.push('>');
            out.push('\n');
            self.rows(out, &table.foot.rows, &aligns, false);
            out.push_str("\n</tfoot>");
        }
        if let Some(body) = deferred_body {
            out.push_str(&body);
        }
        if table.bodies.is_empty() || !table.foot.rows.is_empty() {
            out.push('\n');
        }
        out.push_str("\n</table>");
    }

    fn table_body(&mut self, out: &mut String, body: &TableBody, aligns: &[Alignment]) {
        out.push_str("\n<tbody");
        render_attr_into(out, &body.attr, AttrOrder::Standard, self.flavor);
        out.push('>');
        let mut head_grid = RowSpanGrid::new(aligns.len());
        for row in &body.head {
            out.push('\n');
            self.row(out, row, aligns, true, 0, &mut head_grid);
        }
        if !body.head.is_empty() {
            out.push('\n');
        }
        let mut body_grid = RowSpanGrid::new(aligns.len());
        for row in &body.body {
            out.push('\n');
            self.row(
                out,
                row,
                aligns,
                false,
                body.row_head_columns,
                &mut body_grid,
            );
        }
        out.push_str("\n</tbody>");
    }

    fn rows(&mut self, out: &mut String, rows: &[Row], aligns: &[Alignment], header: bool) {
        let mut grid = RowSpanGrid::new(aligns.len());
        for (index, row) in rows.iter().enumerate() {
            if index > 0 {
                out.push('\n');
            }
            self.row(out, row, aligns, header, 0, &mut grid);
        }
    }

    fn row(
        &mut self,
        out: &mut String,
        row: &Row,
        aligns: &[Alignment],
        header: bool,
        head_columns: i64,
        grid: &mut RowSpanGrid,
    ) {
        out.push_str("<tr");
        render_attr_into(out, &row.attr, AttrOrder::Standard, self.flavor);
        out.push('>');
        out.push('\n');
        let head_columns = usize::try_from(head_columns).unwrap_or(0);
        for (column, cell) in grid.place(&row.cells) {
            self.cell(
                out,
                cell,
                aligns.get(column),
                header || column < head_columns,
            );
            out.push('\n');
        }
        out.push_str("</tr>");
    }

    fn cell(&mut self, out: &mut String, cell: &Cell, col_align: Option<&Alignment>, header: bool) {
        let tag = if header { "th" } else { "td" };
        let effective = match &cell.align {
            Alignment::AlignDefault => col_align.unwrap_or(&Alignment::AlignDefault),
            explicit => explicit,
        };
        let _ = write!(out, "<{tag}");
        if cell.col_span != 1 {
            let _ = write!(out, "{BREAK}colspan=\"{}\"", cell.col_span);
        }
        if cell.row_span != 1 {
            let _ = write!(out, "{BREAK}rowspan=\"{}\"", cell.row_span);
        }
        if self.flavor.is_html5_family() {
            out.push_str(&cell_attr(
                &cell.attr,
                alignment_style(effective),
                self.flavor,
            ));
        } else {
            out.push_str(&cell_attr_html4(&cell.attr, effective, self.flavor));
        }
        out.push('>');
        self.blocks(out, &cell.content);
        let _ = write!(out, "</{tag}>");
    }

    pub(super) fn inlines(&mut self, out: &mut String, inlines: &[Inline]) {
        stacker::maybe_grow(STACK_RED_ZONE, STACK_SEGMENT, || {
            for inline in inlines {
                self.inline(out, inline);
            }
        });
    }

    fn inline(&mut self, out: &mut String, inline: &Inline) {
        match inline {
            Inline::Str(text) => escape_words_into(out, text),
            Inline::Emph(inlines) => self.wrap(out, "em", inlines),
            Inline::Strong(inlines) => self.wrap(out, "strong", inlines),
            Inline::Strikeout(inlines) => self.wrap(out, "del", inlines),
            Inline::Superscript(inlines) => self.wrap(out, "sup", inlines),
            Inline::Subscript(inlines) => self.wrap(out, "sub", inlines),
            Inline::Underline(inlines) => self.wrap(out, "u", inlines),
            Inline::SmallCaps(inlines) => {
                let _ = write!(out, "<span{BREAK}class=\"smallcaps\">");
                self.inlines(out, inlines);
                out.push_str("</span>");
            }
            Inline::Quoted(kind, inlines) => {
                let (open, close) = quote_marks(kind);
                out.push(open);
                self.inlines(out, inlines);
                out.push(close);
            }
            Inline::Code(attr, text) => {
                #[cfg(feature = "highlight")]
                if self.code_inline_highlighted(out, attr, text) {
                    return;
                }
                out.push_str("<code");
                render_attr_into(out, attr, AttrOrder::Standard, self.flavor);
                out.push('>');
                escape_text_into(out, text);
                out.push_str("</code>");
            }
            Inline::Space => out.push(BREAK),
            Inline::SoftBreak => out.push(SOFT),
            Inline::LineBreak => out.push_str("<br />\n"),
            Inline::Math(kind, text) => {
                if self.math == MathOutput::Mathml
                    && let Some(mathml) =
                        crate::math::to_mathml_annotated(text, *kind == MathType::DisplayMath)
                {
                    out.push_str(&protect(&mathml));
                    return;
                }
                let (class, delimiters) = match kind {
                    MathType::InlineMath => ("inline", ("\\(", "\\)")),
                    MathType::DisplayMath => ("display", ("\\[", "\\]")),
                };
                if self.math == MathOutput::Plain
                    && let Some(inlines) = crate::math::to_html_inlines(text)
                {
                    let _ = write!(out, "<span{BREAK}class=\"math {class}\">");
                    self.inlines(out, &inlines);
                    out.push_str("</span>");
                    return;
                }
                let ((open, close), quotes) = match self.math {
                    MathOutput::Webtex(url) => {
                        out.push_str(&webtex_image(url, text, kind));
                        return;
                    }
                    MathOutput::Delimited => (delimiters, true),
                    MathOutput::Raw => (("", ""), true),
                    MathOutput::Plain | MathOutput::Mathml => match kind {
                        MathType::InlineMath => (("$", "$"), false),
                        MathType::DisplayMath => (("$$", "$$"), false),
                    },
                };
                let _ = write!(
                    out,
                    "<span{BREAK}class=\"math {class}\">{open}{}{close}</span>",
                    fill_math(text, quotes)
                );
            }
            Inline::RawInline(format, text) => {
                out.push_str(&raw_passthrough(&format.0, text, self.flavor));
            }
            Inline::Link(attr, inlines, target) => self.link(out, attr, inlines, target),
            Inline::Image(attr, inlines, target) => {
                out.push_str(&image(attr, inlines, target, self.flavor));
            }
            Inline::Span(attr, inlines) => self.span(out, attr, inlines),
            Inline::Cite(citations, inlines) => {
                if self.flavor.is_html5_family() {
                    let ids: Vec<&str> = citations
                        .iter()
                        .map(|citation| citation.id.as_str())
                        .collect();
                    let _ = write!(
                        out,
                        "<span{BREAK}class=\"citation\"{BREAK}data-cites=\"{}\">",
                        escape_attr(&ids.join(" "))
                    );
                } else {
                    let _ = write!(out, "<span{BREAK}class=\"citation\">");
                }
                self.inlines(out, inlines);
                out.push_str("</span>");
            }
            Inline::Note(blocks) => self.note(out, blocks),
        }
    }

    fn wrap(&mut self, out: &mut String, tag: &str, inlines: &[Inline]) {
        let _ = write!(out, "<{tag}>");
        self.inlines(out, inlines);
        let _ = write!(out, "</{tag}>");
    }

    /// Render a span. A class naming a dedicated element (see [`span_element`]) promotes the span
    /// to that element: the first such class becomes the outermost tag and carries the id, key/value
    /// attributes, and any other classes following it; further such classes nest inside it as bare
    /// elements, in class order. Classes preceding the first one are dropped. With no such class the
    /// span renders as a generic `<span>`.
    fn span(&mut self, out: &mut String, attr: &Attr, inlines: &[Inline]) {
        let Some(first) = attr
            .classes
            .iter()
            .position(|class| span_element(class).is_some())
        else {
            out.push_str("<span");
            render_attr_into(out, attr, AttrOrder::Standard, self.flavor);
            out.push('>');
            self.inlines(out, inlines);
            out.push_str("</span>");
            return;
        };
        let mut tags = Vec::new();
        let mut remaining = Vec::new();
        for class in attr.classes.iter().skip(first) {
            match span_element(class) {
                Some(tag) => tags.push(tag),
                None => remaining.insert(0, class.clone()),
            }
        }
        for (index, tag) in tags.iter().enumerate() {
            let _ = write!(out, "<{}", tag.name);
            if let Some(class) = tag.class {
                let _ = write!(out, " class=\"{class}");
                if index == 0 {
                    let mut seen = BTreeSet::new();
                    for other in &remaining {
                        if seen.insert(other.as_str()) {
                            out.push(' ');
                            escape_attr_into(out, other);
                        }
                    }
                }
                out.push('"');
            }
            if index == 0 {
                let outer = Attr {
                    id: attr.id.clone(),
                    classes: if tag.class.is_some() {
                        Vec::new()
                    } else {
                        std::mem::take(&mut remaining)
                    },
                    attributes: attr.attributes.clone(),
                };
                render_attr_into(out, &outer, AttrOrder::Standard, self.flavor);
            }
            out.push('>');
        }
        self.inlines(out, inlines);
        for tag in tags.iter().rev() {
            let _ = write!(out, "</{}>", tag.name);
        }
    }

    fn link(&mut self, out: &mut String, attr: &Attr, inlines: &[Inline], target: &Target) {
        if self.in_anchor {
            out.push_str("<span");
            render_attr_into(out, attr, AttrOrder::Standard, self.flavor);
            out.push('>');
            self.inlines(out, inlines);
            out.push_str("</span>");
            return;
        }
        out.push_str("<a");
        out.push(BREAK);
        out.push_str("href=\"");
        if let Some(fragment) = target.url.strip_prefix('#') {
            out.push_str(fragment_prefix(self.flavor));
            out.push_str(anchor_prefix(fragment, self.flavor));
            escape_url_into(out, fragment, self.flavor);
        } else {
            escape_url_into(out, &target.url, self.flavor);
        }
        out.push('"');
        render_attr_into(out, attr, AttrOrder::Standard, self.flavor);
        out.push_str(&title_attr(&target.title));
        out.push('>');
        self.in_anchor = true;
        self.inlines(out, inlines);
        self.in_anchor = false;
        out.push_str("</a>");
    }

    fn note(&mut self, out: &mut String, blocks: &[Block]) {
        let index = self.footnotes.len();
        self.footnotes.push(String::new());
        let number = self.note_order.reserve(index);
        let outer = self.note_order.enter(index);
        let entry = self.note_entry(out, blocks, number);
        self.note_order.leave(outer);
        if let Some(slot) = self.footnotes.get_mut(index) {
            *slot = entry;
        }
    }

    /// Write the reference to note `number` and return the note's entry in the footnote section.
    fn note_entry(&mut self, out: &mut String, blocks: &[Block], number: usize) -> String {
        let prefix = fragment_prefix(self.flavor);
        match self.flavor {
            Flavor::Epub3 => {
                let mut body = String::new();
                self.blocks(&mut body, blocks);
                let _ = write!(
                    out,
                    "<a{BREAK}href=\"{prefix}fn{number}\"{BREAK}class=\"footnote-ref\"{BREAK}id=\"fnref{number}\"{BREAK}epub:type=\"noteref\"{BREAK}role=\"doc-noteref\">{number}</a>"
                );
                format!(
                    "<aside{BREAK}epub:type=\"footnote\"{BREAK}role=\"doc-footnote\"{BREAK}id=\"fn{number}\">\n{body}\n</aside>"
                )
            }
            Flavor::Epub2 => {
                let backlink = format!(
                    "<a{BREAK}href=\"{prefix}fnref{number}\"{BREAK}class=\"footnote-back\">{number}</a>.{BREAK}"
                );
                let body = self.note_body_epub2(blocks, &backlink);
                let _ = write!(
                    out,
                    "<a{BREAK}href=\"{prefix}fn{number}\"{BREAK}class=\"footnote-ref\"{BREAK}id=\"fnref{number}\">{number}</a>"
                );
                format!("<div{BREAK}id=\"fn{number}\">\n{body}\n</div>")
            }
            Flavor::Html5 | Flavor::Slides | Flavor::Html4 => {
                let backlink_role = if self.flavor.is_html5_family() {
                    format!("{BREAK}role=\"doc-backlink\"")
                } else {
                    String::new()
                };
                let backlink = format!(
                    "<a{BREAK}href=\"{prefix}fnref{number}\"{BREAK}class=\"footnote-back\"{backlink_role}>\u{21a9}\u{fe0e}</a>"
                );
                let body = self.note_body(blocks, &backlink);
                let ref_role = if self.flavor.is_html5_family() {
                    format!("{BREAK}role=\"doc-noteref\"")
                } else {
                    String::new()
                };
                let _ = write!(
                    out,
                    "<a{BREAK}href=\"{prefix}fn{number}\"{BREAK}class=\"footnote-ref\"{BREAK}id=\"fnref{number}\"{ref_role}><sup>{number}</sup></a>"
                );
                format!("<li{BREAK}id=\"fn{number}\">{body}</li>")
            }
        }
    }

    /// Render a footnote's blocks, appending the backlink inline after the final block's content
    /// when that block is a paragraph (wrapped in `<p>`) or an unwrapped `Plain`; for any other
    /// trailing block the backlink follows on its own line, and a note without blocks gets no
    /// backlink at all. The body is returned as its own value because notes are gathered for a
    /// trailing section.
    fn note_body(&mut self, blocks: &[Block], backlink: &str) -> String {
        let mut body = String::new();
        match blocks.split_last() {
            None => {}
            Some((Block::Para(inlines), rest)) => {
                self.blocks(&mut body, rest);
                append_trailing_newline(&mut body);
                body.push_str("<p>");
                self.inlines(&mut body, inlines);
                body.push_str(backlink);
                body.push_str("</p>");
            }
            Some((Block::Plain(inlines), rest)) => {
                self.blocks(&mut body, rest);
                append_trailing_newline(&mut body);
                self.inlines(&mut body, inlines);
                body.push_str(backlink);
            }
            _ => {
                self.blocks(&mut body, blocks);
                append_trailing_newline(&mut body);
                body.push_str(backlink);
            }
        }
        body
    }

    /// Render an EPUB 2 footnote's blocks, opening the first paragraph (or plain block) with the
    /// numbered back-reference link; any further blocks follow unchanged. A body not beginning
    /// with a paragraph gets the back-reference on a line of its own.
    fn note_body_epub2(&mut self, blocks: &[Block], backlink: &str) -> String {
        let mut body = String::new();
        match blocks.split_first() {
            Some((Block::Para(inlines), rest)) => {
                body.push_str("<p>");
                body.push_str(backlink);
                self.inlines(&mut body, inlines);
                body.push_str("</p>");
                self.note_rest_epub2(&mut body, rest);
            }
            Some((Block::Plain(inlines), rest)) => {
                body.push_str(backlink);
                self.inlines(&mut body, inlines);
                self.note_rest_epub2(&mut body, rest);
            }
            _ => {
                let _ = write!(body, "<p>{}</p>", backlink.trim_end_matches(BREAK));
                self.note_rest_epub2(&mut body, blocks);
            }
        }
        body
    }

    /// Appends the blocks after an EPUB2 note's backlink on a new line, or nothing when they
    /// render empty.
    fn note_rest_epub2(&mut self, body: &mut String, blocks: &[Block]) {
        let mut rest = String::new();
        self.blocks(&mut rest, blocks);
        if !rest.is_empty() {
            body.push('\n');
            body.push_str(&rest);
        }
    }

    pub(super) fn push_footnote_section(&self, out: &mut String) {
        if self.footnotes.is_empty() {
            return;
        }
        match self.flavor {
            Flavor::Html5 | Flavor::Slides => {
                let _ = write!(
                    out,
                    "\n<section{BREAK}id=\"footnotes\"{BREAK}class=\"footnotes footnotes-end-of-document\"{BREAK}role=\"doc-endnotes\">\n<hr />\n<ol>\n"
                );
            }
            Flavor::Html4 => {
                let _ = write!(
                    out,
                    "\n<div{BREAK}class=\"footnotes footnotes-end-of-document\">\n<hr />\n<ol>\n"
                );
            }
            Flavor::Epub3 => {
                let _ = write!(
                    out,
                    "\n<section{BREAK}id=\"footnotes\"{BREAK}class=\"footnotes footnotes-end-of-document\"{BREAK}epub:type=\"footnotes\">\n<hr />\n"
                );
            }
            Flavor::Epub2 => {
                let _ = write!(
                    out,
                    "\n<div{BREAK}class=\"footnotes footnotes-end-of-document\">\n<hr />\n"
                );
            }
        }
        let notes = self.note_order.arrange(self.footnotes.iter().collect());
        for (index, note) in notes.into_iter().enumerate() {
            if index > 0 {
                out.push('\n');
            }
            out.push_str(note);
        }
        let close = match self.flavor {
            Flavor::Html5 | Flavor::Slides => "\n</ol>\n</section>",
            Flavor::Html4 => "\n</ol>\n</div>",
            Flavor::Epub3 => "\n</section>",
            Flavor::Epub2 => "\n</div>",
        };
        out.push_str(close);
    }
}

/// The attributes on a line's anchor. A numbered line's anchor carries none (its number is drawn by
/// the stylesheet); an unnumbered line's anchor is hidden from assistive technology and taken out of
/// the tab order, dropping the `aria-hidden` half in the presentational dialect that lacks it.
#[cfg(feature = "highlight")]
fn source_anchor_attrs(flavor: Flavor, numbered: bool) -> &'static str {
    if numbered {
        ""
    } else if flavor.is_html5_family() {
        " aria-hidden=\"true\" tabindex=\"-1\""
    } else {
        " tabindex=\"-1\""
    }
}

/// Write the style that makes the line counter start at `start`, after `separator`; a first line
/// of 1 needs none.
#[cfg(feature = "highlight")]
fn push_counter_reset(out: &mut String, separator: char, start: i64) {
    if start != 1 {
        let _ = write!(
            out,
            "{separator}style=\"counter-reset: source-line {};\"",
            start.saturating_sub(1)
        );
    }
}

/// Write one classified token: an unclassified run as bare escaped text, any other kind wrapped in a
/// class-tagged span the stylesheet colors.
#[cfg(feature = "highlight")]
fn emit_token(out: &mut String, token: &Token) {
    let class = token.kind.html_class();
    if class.is_empty() {
        escape_attr_into(out, &token.text);
    } else {
        let _ = write!(out, "<span class=\"{class}\">");
        escape_attr_into(out, &token.text);
        out.push_str("</span>");
    }
}
