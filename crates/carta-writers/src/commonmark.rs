//! Render `CommonMark` text, using HTML for constructs without native syntax.
//!
//! Output has no trailing newline.

use carta_ast::{
    Attr, Block, Document, Inline, ListAttributes, ListNumberDelim, ListNumberStyle, MathType,
    Target, Text,
};
use carta_core::{Extensions, Result, WrapMode, Writer, WriterOptions};

use crate::common::{
    DEFAULT_TAB_STOP, FILL_COLUMN, NoteOrder, NotesHost, Piece, append_notes_after_closing,
    chomp_breaks, closing_newlines, escape_html_attr, escape_xml, fill, fill_groups,
    fill_paragraph, has_line_break, hold_block_markers, indent_block, indent_code, is_blank_lines,
    is_loose, item_separator, join_after_closing, join_loose_after_closing, normalize_image_attr,
    opens_with_text_lines, ordered_field, ordered_marker, push_after_closing, push_enclosed,
    quote_block, quote_marks, render_html_attr, render_html_fragment_attr, term_lines,
};
use crate::markdown_common::{
    EmojiText, attr_is_empty, atx_heading_marker, autolink, begins_character_reference,
    begins_named_entity, code_span, collapse_html_block, destination, emoji_text,
    escaped_leading_marker, heading_lines, is_autolink_class, is_html_format, is_markdown_format,
    is_word_boundary, longest_backtick_run, math_digit_separator, needs_separator,
    offset_horizontal_rule, opens_with_rule, push_html, push_open_tag, setext_heading,
    verbatim_raw_block, wiki_link,
};

/// Renders a document to `CommonMark` text.
#[derive(Debug, Default, Clone, Copy)]
pub struct CommonmarkWriter;

impl Writer for CommonmarkWriter {
    fn render_document(&self, document: &Document, options: &WriterOptions) -> Result<String> {
        let width = options.columns.unwrap_or(FILL_COLUMN);
        let render = |note_order| {
            let mut state = State {
                wrap: options.wrap,
                width,
                tab_stop: options.tab_stop.unwrap_or(DEFAULT_TAB_STOP),
                extensions: options.extensions,
                note_order,
                ..State::default()
            };
            let body = state.blocks_to_string(&document.blocks, width, false);
            (state, body)
        };
        let (mut state, mut body) = render(NoteOrder::default());
        if let Some(plan) = state.note_order.plan(state.footnotes.len()) {
            (state, body) = render(plan);
        }
        let closing = state.closing_blanks;
        let mut closings = state.footnote_closings;
        closings.resize(state.footnotes.len(), 0);
        let notes: Vec<(String, usize)> = state.footnotes.into_iter().zip(closings).collect();
        let notes = state.note_order.arrange(notes);
        Ok(append_notes_after_closing(body, closing, &notes))
    }

    fn body_ends_with_newline(&self) -> bool {
        true
    }

    // No syntax for a link identifier; an entry carrying one would degrade to raw HTML.
    fn toc_link_anchors(&self) -> bool {
        false
    }
}

/// Carries the footnote bodies accumulated while rendering, so notes can be collected inline and
/// emitted as a section at the end of the document, along with the configured fill width.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug)]
struct State {
    footnotes: Vec<String>,
    note_order: NoteOrder,
    wrap: WrapMode,
    width: usize,
    /// The spaces per tab stop that ordered-list fields, code, and note text are indented with.
    tab_stop: usize,
    extensions: Extensions,
    /// Whether rendering is currently inside a raw-HTML anchor. An anchor cannot contain another
    /// anchor, so a link nested inside one degrades to a `<span>` carrying its attributes.
    in_anchor: bool,
    /// Half-open index ranges into the piece run being built that must wrap as a single atom: a
    /// raw-HTML link fallback, whose opening tag, body, and closing tag fold together rather than
    /// letting the surrounding text wrap between them.
    groups: Vec<(usize, usize)>,
    /// Whether rendering is somewhere inside a list item, where a [`Block::Plain`] runs on into the
    /// block after it instead of standing apart as a paragraph does.
    in_item: bool,
    /// Whether rendering is somewhere inside a list item or a definition, where a space before any
    /// ordered-list marker is held.
    in_list_content: bool,
    /// Whether a hard line break renders as a space: inside a single-line heading, notes included.
    breaks_as_spaces: bool,
    /// Whether the paragraph rendered last opens with the empty line left where its opening space
    /// broke, which any line above it absorbs.
    soft_opening: bool,
    /// How many lines closing the block quote, list, or block sequence rendered last stand for
    /// blank lines, a quote's bare `>` lines included, which merge with the blank line after it.
    closing_blanks: usize,
    /// The [`State::closing_blanks`] of each footnote body, by slot.
    footnote_closings: Vec<usize>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            footnotes: Vec::new(),
            note_order: NoteOrder::default(),
            wrap: WrapMode::default(),
            width: FILL_COLUMN,
            tab_stop: DEFAULT_TAB_STOP,
            extensions: Extensions::empty(),
            in_anchor: false,
            groups: Vec::new(),
            in_item: false,
            in_list_content: false,
            breaks_as_spaces: false,
            soft_opening: false,
            closing_blanks: 0,
            footnote_closings: Vec::new(),
        }
    }
}

impl State {
    /// Render a block sequence, dropping blocks that produce no output. Blocks are separated by a
    /// blank line, except that inside a list item a [`Block::Plain`] is followed by a single newline
    /// and that certain neighbors require an HTML-comment separator (see [`needs_separator`]). This
    /// is the layout used for the document body, blockquotes, divs, list items, and definitions.
    /// When `hang` is set the first non-empty block keeps a space that opens it, so content laid out
    /// under a list marker or block-quote prefix keeps the gap the source put after that prefix,
    /// and an empty opening paragraph stays as an empty first line.
    fn blocks_to_string(&mut self, blocks: &[Block], width: usize, hang: bool) -> String {
        let mut out = String::new();
        let mut previous: Option<&Block> = None;
        let mut first = true;
        let mut dropped_raw_after_plain = false;
        // A skipped empty paragraph still leaves its blank line before the next block.
        let mut skipped_para = false;
        // Blank lines closing `out`, which merge with the blank line of the next separator.
        let mut closing_blanks = 0;
        for block in blocks {
            self.soft_opening = false;
            let text = self.block(block, width, hang && first);
            let soft_opening =
                matches!(block, Block::Plain(_) | Block::Para(_)) && self.soft_opening;
            if hang
                && text.is_empty()
                && previous.is_none()
                && matches!(block, Block::Plain(_) | Block::Para(_))
            {
                previous = Some(block);
                first = false;
                continue;
            }
            if text.is_empty() {
                // A dropped raw block leaves a plain paragraph joined to what follows by a newline.
                dropped_raw_after_plain |= matches!(block, Block::RawBlock(..))
                    && matches!(previous, Some(Block::Plain(_)));
                skipped_para |= previous.is_some() && matches!(block, Block::Para(_));
                continue;
            }
            if is_blank_lines(&text) {
                if previous.is_some() {
                    for _ in closing_blanks..text.len() {
                        out.push('\n');
                    }
                    closing_blanks = closing_blanks.max(text.len());
                    skipped_para = true;
                }
                continue;
            }
            let mut text = text.as_str();
            if let Some(previous) = previous {
                let separator = if needs_separator(previous, block) {
                    "\n\n<!-- -->\n\n"
                } else if skipped_para || matches!(block, Block::HorizontalRule) {
                    "\n\n"
                } else if dropped_raw_after_plain
                    || (matches!(previous, Block::Plain(_))
                        && (self.in_item || matches!(block, Block::RawBlock(..))))
                {
                    "\n"
                } else {
                    "\n\n"
                };
                // Leading empty lines merge into a blank line above.
                if soft_opening {
                    text = text.strip_prefix('\n').unwrap_or(text);
                } else if separator.ends_with("\n\n") && opens_with_text_lines(block) {
                    text = text.trim_start_matches('\n');
                }
                if separator.bytes().all(|byte| byte == b'\n') {
                    push_after_closing(&mut out, closing_blanks, separator, "");
                } else {
                    out.push_str(separator);
                }
            }
            dropped_raw_after_plain = false;
            skipped_para = false;
            out.push_str(text);
            closing_blanks = self.block_closing(block, text);
            previous = Some(block);
            first = false;
        }
        self.closing_blanks = closing_blanks;
        out
    }

    /// The count of blank lines closing `text`, which `block` has just rendered to.
    fn block_closing(&self, block: &Block, text: &str) -> usize {
        match block {
            Block::BlockQuote(_)
            | Block::BulletList(_)
            | Block::OrderedList(..)
            | Block::DefinitionList(_) => closing_newlines(text).max(self.closing_blanks),
            _ => closing_newlines(text),
        }
    }

    /// Render a list item's blocks, which run on as [`Self::blocks_to_string`] describes, together
    /// with everything nested inside them.
    fn item_to_string(&mut self, blocks: &[Block], width: usize) -> String {
        let outer = std::mem::replace(&mut self.in_item, true);
        let outer_content = std::mem::replace(&mut self.in_list_content, true);
        let body = self.blocks_to_string(blocks, width, true);
        self.in_item = outer;
        self.in_list_content = outer_content;
        body
    }

    fn block(&mut self, block: &Block, width: usize, hang: bool) -> String {
        match block {
            Block::Plain(inlines) | Block::Para(inlines) => {
                let pieces = self.laid_pieces(inlines, true);
                let (text, soft_opening) = fill_paragraph(&pieces, width, hang, self.wrap);
                self.soft_opening = soft_opening;
                text
            }
            Block::Header(level, _, inlines) => self.header(*level, inlines),
            Block::CodeBlock(attr, text) => code_block(attr, text, self.tab_stop),
            Block::RawBlock(format, text) => {
                if is_html_format(format) {
                    collapse_html_block(text)
                } else if is_markdown_format(format, true) {
                    verbatim_raw_block(text)
                } else {
                    String::new()
                }
            }
            Block::BlockQuote(blocks) => {
                let body = self.blocks_to_string(blocks, width.saturating_sub(2), true);
                let closing_blanks = closing_newlines(&body).max(self.closing_blanks);
                let quoted = quote_block(&offset_horizontal_rule(blocks, body));
                self.closing_blanks = closing_blanks;
                quoted
            }
            Block::BulletList(items) => self.bullet_list(items, width),
            Block::OrderedList(attrs, items) => self.ordered_list(attrs, items, width),
            Block::DefinitionList(items) => self.definition_list(items, width),
            Block::HorizontalRule => "-".repeat(self.width),
            Block::Div(attr, blocks) => {
                let mut tag = Vec::new();
                push_open_tag(&mut tag, &format!("<div{}>", render_html_attr(attr)));
                let open = fill(&tag, width, self.wrap);
                let mut body = self.blocks_to_string(blocks, width, false);
                if blocks.first().is_some_and(opens_with_text_lines) {
                    body = body.trim_start_matches('\n').to_owned();
                }
                let mut out = format!("{open}\n\n{body}");
                if body.is_empty() {
                    out.push_str("</div>");
                } else {
                    let closing = closing_newlines(&out).max(self.closing_blanks);
                    push_after_closing(&mut out, closing, "\n\n", "</div>");
                }
                out
            }
            Block::LineBlock(lines) => {
                // The breaks between lines are the block's own, even inside a heading's note.
                let outer = std::mem::take(&mut self.breaks_as_spaces);
                let body = self.block(&Block::Para(lines.join(&Inline::LineBreak)), width, hang);
                self.breaks_as_spaces = outer;
                body
            }
            Block::Figure(..) => {
                crate::html::render_fragment(std::slice::from_ref(block), self.wrap, self.width)
            }
            Block::Table(_) => collapse_html_block(&crate::html::render_fragment(
                std::slice::from_ref(block),
                self.wrap,
                self.width,
            )),
        }
    }

    fn bullet_list(&mut self, items: &[Vec<Block>], width: usize) -> String {
        let loose = is_loose(items);
        let body_width = width.saturating_sub(2);
        let rendered: Vec<(String, usize)> = items
            .iter()
            .map(|item| {
                let rendered = self.item_to_string(item, body_width);
                let body = offset_horizontal_rule(item, rendered);
                let text = indent_block(&body, "- ", "  ");
                let closing = closing_newlines(&text).max(self.closing_blanks);
                (text, closing)
            })
            .collect();
        self.join_items(&rendered, item_separator(loose))
    }

    /// Join rendered list items or definition groups, each paired with its
    /// [`State::closing_blanks`], and leave the last one's count as the joined text's.
    fn join_items(&mut self, parts: &[(String, usize)], separator: &str) -> String {
        self.closing_blanks = parts.last().map_or(0, |(_, closing)| *closing);
        join_after_closing(parts, separator)
    }

    fn ordered_list(
        &mut self,
        attrs: &ListAttributes,
        items: &[Vec<Block>],
        width: usize,
    ) -> String {
        let loose = is_loose(items);
        let delim = match attrs.delim {
            ListNumberDelim::OneParen | ListNumberDelim::TwoParens => ListNumberDelim::OneParen,
            ListNumberDelim::Period | ListNumberDelim::DefaultDelim => ListNumberDelim::Period,
        };
        let rendered: Vec<(String, usize)> = items
            .iter()
            .enumerate()
            .map(|(offset, item)| {
                let marker = ordered_marker(attrs.start, offset, ListNumberStyle::Decimal, delim);
                let field = ordered_field(&marker, self.tab_stop);
                let rendered = self.item_to_string(item, width.saturating_sub(field));
                let body = offset_horizontal_rule(item, rendered);
                let first = format!("{marker:<field$}");
                let rest = " ".repeat(field);
                let text = indent_block(&body, &first, &rest);
                let closing = closing_newlines(&text).max(self.closing_blanks);
                (text, closing)
            })
            .collect();
        self.join_items(&rendered, item_separator(loose))
    }

    fn definition_list(
        &mut self,
        items: &[(Vec<Inline>, Vec<Vec<Block>>)],
        width: usize,
    ) -> String {
        let groups: Vec<(String, usize)> = items
            .iter()
            .map(|(term, definitions)| {
                let term_line = self.term_line(term);
                // Each block stands alone, with no separator between neighbors.
                let mut bodies: Vec<(&Block, String, usize)> = definitions
                    .iter()
                    .flatten()
                    .map(|block| {
                        let outer = std::mem::replace(&mut self.in_list_content, true);
                        let body = self.blocks_to_string(std::slice::from_ref(block), width, false);
                        self.in_list_content = outer;
                        let body = if opens_with_text_lines(block) {
                            body.trim_start_matches('\n').to_owned()
                        } else {
                            body
                        };
                        (block, body, self.closing_blanks)
                    })
                    .collect();
                let opens_empty = bodies.first().is_some_and(|(_, body, _)| body.is_empty());
                bodies.retain(|(_, body, _)| !body.is_empty());
                let mut body = String::new();
                let mut closing = 0;
                let mut previous: Option<&Block> = None;
                for (block, text, text_closing) in bodies {
                    if let Some(previous) = previous {
                        if needs_separator(previous, block) {
                            push_after_closing(&mut body, closing, "\n\n", "<!-- -->");
                            closing = 0;
                        }
                        push_after_closing(&mut body, closing, "\n\n", &text);
                    } else {
                        body = text;
                    }
                    closing = text_closing;
                    previous = Some(block);
                }
                let leads_with_rule = definitions
                    .first()
                    .is_some_and(|first| matches!(first.first(), Some(Block::HorizontalRule)));
                let group = if body.is_empty() {
                    closing = 0;
                    format!("{term_line}  ")
                } else if opens_empty || leads_with_rule {
                    format!("{term_line}  \n\n{body}")
                } else {
                    format!("{term_line}  \n{body}")
                };
                (group, closing)
            })
            .collect();
        self.join_items(&groups, "\n\n")
    }

    /// Render a definition-list term, collapsing breakable breaks to spaces but keeping a forced
    /// line break as an actual newline, so a term that spans lines stays split across them. Under
    /// [`WrapMode::Preserve`] a soft break stays a newline too.
    fn term_line(&mut self, inlines: &[Inline]) -> String {
        let (mut pieces, _groups) = self.pieces(inlines, true);
        chomp_breaks(&mut pieces);
        term_lines(&pieces, self.wrap == WrapMode::Preserve)
    }

    /// Render a heading. Text that holds a hard line break keeps it, and at level one or two takes
    /// the setext form; otherwise a hard break becomes a space.
    fn header(&mut self, level: i64, inlines: &[Inline]) -> String {
        let multiline = !self.breaks_as_spaces && has_line_break(inlines);
        let outer = std::mem::replace(&mut self.breaks_as_spaces, !multiline);
        let text = self.heading_text(inlines);
        self.breaks_as_spaces = outer;
        if multiline && level <= 2 {
            setext_heading(level, &text, "")
        } else {
            format!("{} {text}", atx_heading_marker(level))
        }
    }

    /// A heading's text, unwrapped except inside atomic groups: each break piece is a newline, and
    /// trailing newlines drop.
    fn heading_text(&mut self, inlines: &[Inline]) -> String {
        let pieces = self.laid_pieces(inlines, false);
        heading_lines(&pieces)
    }

    /// Build the inline pieces with each atomic group already laid out as one literal: an embedded
    /// html fragment is filled to the configured column on its own, wherever it lands.
    fn laid_pieces(&mut self, inlines: &[Inline], line_start: bool) -> Vec<Piece> {
        let (pieces, groups) = self.pieces(inlines, line_start);
        if groups.is_empty() {
            return pieces;
        }
        let mut laid = Vec::with_capacity(pieces.len());
        let mut position = 0;
        while let Some(piece) = pieces.get(position) {
            if let Some(&(_, end)) = groups.iter().find(|(start, _)| *start == position) {
                laid.push(Piece::text(fill(
                    pieces.get(position..end).unwrap_or_default(),
                    self.width,
                    self.wrap,
                )));
                position = end;
                continue;
            }
            laid.push(piece.clone());
            position += 1;
        }
        laid
    }

    /// Build the inline pieces and the atomic-group ranges recorded while building them. A footnote
    /// renders its own body mid-build (calling back into here), so the in-progress ranges are set
    /// aside and restored around the nested build rather than cleared.
    fn pieces(
        &mut self,
        inlines: &[Inline],
        line_start: bool,
    ) -> (Vec<Piece>, Vec<(usize, usize)>) {
        let saved = std::mem::take(&mut self.groups);
        let mut out = Vec::new();
        self.extend_pieces(inlines, &mut out, line_start);
        hold_block_markers(
            &mut out,
            false,
            self.in_list_content,
            self.wrap == WrapMode::Preserve,
        );
        let groups = std::mem::replace(&mut self.groups, saved);
        (out, groups)
    }

    /// Append the inline sequence's pieces to `out`. With `line_start`, a first [`Inline::Str`] that
    /// would read as a list marker is written escaped. A `Str` ending in `!` immediately before a
    /// link or span is escaped so the pair is not re-read as an image marker.
    fn extend_pieces(&mut self, inlines: &[Inline], out: &mut Vec<Piece>, line_start: bool) {
        for (position, inline) in inlines.iter().enumerate() {
            let next = inlines.get(position + 1);
            if let Inline::Str(text) = inline {
                let break_follows = matches!(next, None | Some(Inline::Space | Inline::SoftBreak));
                if line_start
                    && position == 0
                    && let Some(escaped) = escaped_leading_marker(text, break_follows)
                {
                    out.push(Piece::text(escaped));
                    continue;
                }
                if let Some(prefix) = text.strip_suffix('!')
                    && matches!(next, Some(Inline::Link(..) | Inline::Span(..)))
                {
                    out.push(Piece::text(format!("{}\\!", escape_str(prefix))));
                    continue;
                }
            }
            self.inline(inline, out);
            if let Some(separator) = math_digit_separator(inline, next) {
                self.inline(&separator, out);
            }
        }
    }

    fn inline(&mut self, inline: &Inline, out: &mut Vec<Piece>) {
        if self.in_anchor && self.anchor_inline(inline, out) {
            return;
        }
        match inline {
            Inline::Str(text) => out.push(Piece::text(escape_str(text))),
            Inline::Emph(inlines) => match inlines.as_slice() {
                [Inline::Emph(inner)] => self.extend_pieces(inner, out, false),
                _ => self.wrap_markup("*", inlines, out),
            },
            Inline::Strong(inlines) => self.wrap_markup("**", inlines, out),
            Inline::Underline(inlines) => self.wrap_tag("u", inlines, out),
            Inline::Strikeout(inlines) => self.wrap_tag("s", inlines, out),
            Inline::Superscript(inlines) => self.wrap_tag("sup", inlines, out),
            Inline::Subscript(inlines) => self.wrap_tag("sub", inlines, out),
            Inline::SmallCaps(inlines) => {
                push_html(out, "<span class=\"smallcaps\">", self.in_anchor);
                self.extend_pieces(inlines, out, false);
                out.push(Piece::text("</span>"));
            }
            Inline::Quoted(kind, inlines) => {
                let (open, close) = quote_marks(kind);
                out.push(Piece::text(open.to_string()));
                self.extend_pieces(inlines, out, false);
                out.push(Piece::text(close.to_string()));
            }
            Inline::Cite(_, inlines) => self.extend_pieces(inlines, out, false),
            Inline::Code(_, text) => out.push(Piece::text(code_span(text))),
            Inline::Space => out.push(Piece::Space),
            Inline::SoftBreak => out.push(Piece::Soft),
            Inline::LineBreak if self.breaks_as_spaces => out.push(Piece::Space),
            Inline::LineBreak => {
                out.push(Piece::text("\\"));
                out.push(Piece::Hard);
            }
            Inline::Math(MathType::DisplayMath, tex) => {
                // Paragraph-edge breaks are trimmed after inline rendering.
                out.push(Piece::Hard);
                self.math_content(&MathType::DisplayMath, tex, out);
                out.push(Piece::Hard);
            }
            Inline::Math(kind @ MathType::InlineMath, tex) => {
                self.math_content(kind, tex, out);
            }
            Inline::RawInline(format, text) => {
                if is_html_format(format) || is_markdown_format(format, true) {
                    out.push(Piece::text(text.clone()));
                }
            }
            Inline::Link(attr, inlines, target) => self.link(attr, inlines, target, out),
            Inline::Image(attr, inlines, target) => self.image(attr, inlines, target, out),
            Inline::Span(attr, inlines) => {
                if attr_is_empty(attr) {
                    self.extend_pieces(inlines, out, false);
                } else if let Some(emoji) = emoji_text(attr, inlines, self.extensions) {
                    match emoji {
                        EmojiText::Shortcode(code) => out.push(Piece::text(code)),
                        EmojiText::Glyph(glyph) => self.inline(glyph, out),
                    }
                } else {
                    if self.in_anchor {
                        let tag = format!("<span{}>", render_html_fragment_attr(attr));
                        push_html(out, &tag, true);
                    } else {
                        push_open_tag(out, &format!("<span{}>", render_html_attr(attr)));
                    }
                    self.extend_pieces(inlines, out, false);
                    out.push(Piece::text("</span>"));
                }
            }
            Inline::Note(blocks) => {
                let outer = std::mem::take(&mut self.in_list_content);
                let marker = self.record_note(blocks);
                self.in_list_content = outer;
                out.push(Piece::text(marker));
            }
        }
    }

    /// Push the rendered pieces of a math node's content: the converted inline tree when the
    /// expression linearizes, nothing when it is empty, otherwise the verbatim source wrapped in the
    /// kind's `$`/`$$` delimiters and routed through the running-text path so its literal text is
    /// escaped. Inline source has its edge whitespace trimmed before wrapping (interior whitespace
    /// is kept); display source is wrapped as written.
    fn math_content(&mut self, kind: &MathType, tex: &str, out: &mut Vec<Piece>) {
        match crate::math::to_inlines(tex) {
            Some(inlines) => {
                for converted in &inlines {
                    self.inline(converted, out);
                }
            }
            None if tex.trim().is_empty() => {}
            None => {
                let (delim, body) = match kind {
                    MathType::DisplayMath => ("$$", tex),
                    MathType::InlineMath => ("$", tex.trim()),
                };
                let fallback = Inline::Str(format!("{delim}{body}{delim}").into());
                self.inline(&fallback, out);
            }
        }
    }

    /// Render the nodes an anchor body spells as html rather than markdown, reporting whether the
    /// node was one of them. Markdown delimiters carry no meaning between `<a>` tags.
    fn anchor_inline(&mut self, inline: &Inline, out: &mut Vec<Piece>) -> bool {
        match inline {
            Inline::Str(text) => push_anchor_words(out, text),
            Inline::Emph(inlines) => self.anchor_tag("em", inlines, out),
            Inline::Strong(inlines) => self.anchor_tag("strong", inlines, out),
            Inline::Strikeout(inlines) => self.anchor_tag("del", inlines, out),
            Inline::Code(_, text) => out.push(Piece::text(format!(
                "<code>{}</code>",
                escape_xml(text, false)
            ))),
            Inline::Cite(citations, inlines) => {
                let keys: Vec<&str> = citations.iter().map(|cite| cite.id.as_str()).collect();
                push_html(
                    out,
                    &format!(
                        "<span class=\"citation\" data-cites=\"{}\">",
                        escape_html_attr(&keys.join(" "))
                    ),
                    true,
                );
                self.extend_pieces(inlines, out, false);
                out.push(Piece::text("</span>"));
            }
            Inline::LineBreak => {
                out.push(Piece::text("<br />"));
                out.push(Piece::Hard);
            }
            _ => return false,
        }
        true
    }

    /// An html element wrapping anchor-body content, kept even when that content is empty.
    fn anchor_tag(&mut self, tag: &str, inlines: &[Inline], out: &mut Vec<Piece>) {
        out.push(Piece::text(format!("<{tag}>")));
        self.extend_pieces(inlines, out, false);
        out.push(Piece::text(format!("</{tag}>")));
    }

    /// Wrap `inlines` in `marker`s. Spaces and breaks at either edge move outside the markers,
    /// which would not delimit anything beside them; content that is all space keeps empty markers
    /// after its spaces.
    fn wrap_markup(&mut self, marker: &str, inlines: &[Inline], out: &mut Vec<Piece>) {
        if inlines.is_empty() {
            return;
        }
        let start = out.len();
        let first_group = self.groups.len();
        self.extend_pieces(inlines, out, false);
        // A space held inside the markup stays inside them.
        if let Some(body) = out.get_mut(start..) {
            hold_block_markers(
                body,
                false,
                self.in_list_content,
                self.wrap == WrapMode::Preserve,
            );
        }
        let body = out.split_off(start);
        push_enclosed(out, body, marker, marker);
        for (open, close) in self.groups.iter_mut().skip(first_group) {
            *open += 1;
            *close += 1;
        }
    }

    fn wrap_tag(&mut self, tag: &str, inlines: &[Inline], out: &mut Vec<Piece>) {
        if inlines.is_empty() {
            return;
        }
        out.push(Piece::text(format!("<{tag}>")));
        self.extend_pieces(inlines, out, false);
        out.push(Piece::text(format!("</{tag}>")));
    }

    fn link(&mut self, attr: &Attr, inlines: &[Inline], target: &Target, out: &mut Vec<Piece>) {
        if self.in_anchor {
            push_html(
                out,
                &format!("<span{}>", render_html_fragment_attr(attr)),
                true,
            );
            self.extend_pieces(inlines, out, false);
            out.push(Piece::text("</span>"));
            return;
        }
        if let Some(link) = wiki_link(attr, inlines, target, self.extensions) {
            out.push(Piece::text(link));
            return;
        }
        if (attr_is_empty(attr) || is_autolink_class(attr))
            && let Some(autolink) = autolink(inlines, target)
        {
            out.push(Piece::text(autolink));
            return;
        }
        if attr_is_empty(attr) {
            out.push(Piece::text("["));
            self.extend_pieces(inlines, out, false);
            out.push(Piece::text(format!("]({})", destination(target))));
        } else {
            let start = out.len();
            push_html(
                out,
                &format!(
                    "<a href=\"{}\"{}{}>",
                    escape_html_attr(&target.url),
                    render_html_fragment_attr(attr),
                    title_attr(&target.title)
                ),
                true,
            );
            self.in_anchor = true;
            self.extend_pieces(inlines, out, false);
            self.in_anchor = false;
            out.push(Piece::text("</a>"));
            self.groups.push((start, out.len()));
        }
    }

    fn image(&mut self, attr: &Attr, inlines: &[Inline], target: &Target, out: &mut Vec<Piece>) {
        if attr_is_empty(attr) && !self.in_anchor {
            out.push(Piece::text("!["));
            if !matches!(inlines, [Inline::Str(text)] if text == target.url) {
                self.extend_pieces(inlines, out, false);
            }
            out.push(Piece::text(format!("]({})", destination(target))));
            return;
        }
        let alt_attr = if inlines.is_empty() {
            String::new()
        } else {
            format!(" alt=\"{}\"", escape_html_attr(&alt_text(inlines)))
        };
        let start = out.len();
        push_html(
            out,
            &format!(
                "<img src=\"{}\"{}{}{alt_attr} />",
                escape_html_attr(&target.url),
                title_attr(&target.title),
                render_html_fragment_attr(&normalize_image_attr(attr)),
            ),
            true,
        );
        // Keep each raw image tag in one wrap atom; linked images use the link atom.
        if !self.in_anchor {
            self.groups.push((start, out.len()));
        }
    }
}

impl NotesHost for State {
    fn notes(&mut self) -> &mut Vec<String> {
        &mut self.footnotes
    }

    fn note_order(&mut self) -> &mut NoteOrder {
        &mut self.note_order
    }

    fn render_block(&mut self, block: &Block, width: usize) -> String {
        self.block(block, width, false)
    }

    fn render_offset_paragraph(
        &mut self,
        inlines: &[Inline],
        width: usize,
        initial: usize,
    ) -> String {
        let pieces = self.laid_pieces(inlines, true);
        fill_groups(&pieces, &[], width, initial, false, self.wrap)
    }

    fn base_width(&self) -> usize {
        self.width
    }

    fn tab_stop(&self) -> usize {
        self.tab_stop
    }

    fn note_opens_apart(&self, blocks: &[Block]) -> bool {
        opens_with_rule(blocks)
    }

    fn record_note(&mut self, blocks: &[Block]) -> String {
        let index = self.notes().len();
        let marker = self.numbered_note(blocks);
        if self.footnote_closings.len() <= index {
            self.footnote_closings.resize(index + 1, 0);
        }
        if let Some(slot) = self.footnote_closings.get_mut(index) {
            *slot = self.closing_blanks;
        }
        marker
    }

    fn offset_note_body(&mut self, blocks: &[Block], initial: usize) -> String {
        let width = self.base_width();
        let rendered = blocks
            .iter()
            .enumerate()
            .map(|(position, block)| {
                let text = if position == 0 {
                    self.note_block_offset(block, width, initial)
                } else {
                    self.render_block(block, width)
                };
                let closing = self.block_closing(block, &text);
                (block, text, closing)
            })
            .collect();
        let (body, closing) = join_loose_after_closing(rendered);
        self.closing_blanks = closing;
        body
    }
}

/// Push the text of a `Str` in an anchor body as escaped html, where a lone space may break the
/// line and a run of two or more spaces stays literal.
fn push_anchor_words(out: &mut Vec<Piece>, text: &str) {
    let mut word = String::new();
    let mut rest = text;
    while let Some(index) = rest.find(' ') {
        let (head, tail) = rest.split_at_checked(index).unwrap_or((rest, ""));
        word.push_str(&escape_xml(head, false));
        let after = tail.trim_start_matches(' ');
        let run = tail.len() - after.len();
        if run == 1 {
            if !word.is_empty() {
                out.push(Piece::text(std::mem::take(&mut word)));
            }
            out.push(Piece::Space);
        } else {
            word.push_str(tail.get(..run).unwrap_or_default());
        }
        rest = after;
    }
    word.push_str(&escape_xml(rest, false));
    if !word.is_empty() {
        out.push(Piece::text(word));
    }
}

/// A code block: indented one tab stop when it carries no attributes, otherwise a backtick-fenced
/// block whose info string is the first class (`CommonMark` cannot express an id or further classes).
fn code_block(attr: &Attr, text: &str, tab_stop: usize) -> String {
    if attr_is_empty(attr) {
        return indent_code(text, tab_stop);
    }
    let body = text.strip_suffix('\n').unwrap_or(text);
    let fence = "`".repeat(backtick_fence_len(body));
    // Any first class, even an empty one, is written after a space.
    let open = match attr.classes.first() {
        Some(class) => format!("{fence} {class}"),
        None => fence.clone(),
    };
    // A lone newline still occupies one empty content line.
    if text.is_empty() {
        format!("{open}\n{fence}")
    } else {
        format!("{open}\n{body}\n{fence}")
    }
}

/// The backtick run length for a fenced code block: longer than the longest backtick run in the
/// content, and at least three.
fn backtick_fence_len(text: &str) -> usize {
    (longest_backtick_run(text) + 1).max(3)
}

/// The plain-text projection of an inline sequence, used for an image's `alt` attribute.
fn alt_text(inlines: &[Inline]) -> String {
    crate::common::plain_text_with_quotes(inlines)
}

fn title_attr(title: &Text) -> String {
    if title.is_empty() {
        String::new()
    } else {
        format!(" title=\"{}\"", escape_html_attr(title))
    }
}

/// Escape the `CommonMark`-significant characters of running text. The characters that can open inline
/// markup (`` ` ``, `*`, `[`, `]`, `<`, `>`) are escaped everywhere; a leading `#` is escaped so it
/// cannot open an ATX heading; an `&` that opens a valid numeric character reference is escaped so it
/// is not re-read as one; `_` is escaped only at a word boundary, where it could flank emphasis. A `!`
/// directly before a `[` is escaped (leaving the `[` bare) so the pair is not read as an image marker.
/// A backslash that ends the text or precedes a non-alphanumeric character is written as `\\`, so it
/// cannot escape what follows; the next character keeps its own escaping.
fn escape_str(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prev: Option<char> = None;
    let mut iter = text.char_indices().peekable();
    while let Some((offset, ch)) = iter.next() {
        let next = iter.peek().map(|&(_, following)| following);
        let tail = || text.get(offset..).unwrap_or_default();
        match ch {
            '#' if offset == 0 => out.push_str("\\#"),
            '!' if next == Some('[') => out.push_str("\\!"),
            '[' if prev == Some('!') => out.push('['),
            '`' | '*' | '[' | ']' | '<' | '>' => {
                out.push('\\');
                out.push(ch);
            }
            '&' if begins_character_reference(tail()) => out.push_str("\\&"),
            '&' if begins_named_entity(tail()) => out.push_str("\\&"),
            '_' if is_word_boundary(prev, next) => out.push_str("\\_"),
            '\\' if next.is_some_and(char::is_alphanumeric) => out.push('\\'),
            '\\' => out.push_str("\\\\"),
            other => out.push(other),
        }
        prev = Some(ch);
    }
    out
}

#[cfg(test)]
mod tests;
