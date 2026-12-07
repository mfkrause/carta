//! Render Markdown dialects with their selected extensions.

use std::collections::BTreeMap;

use carta_ast::{
    Attr, Block, Caption, Document, Format, Inline, ListAttributes, ListNumberDelim,
    ListNumberStyle, MathType,
};
use carta_core::{Extension, Extensions, Result, WrapMode, Writer, WriterOptions, budget, presets};

use crate::common::{
    BlockText, DEFAULT_TAB_STOP, FILL_COLUMN, NoteOrder, NotesHost, Piece,
    append_notes_after_closing, chomp_breaks, closing_newlines, fill, fill_hang, fill_into,
    fill_offset, fill_paragraph, has_line_break, indent_block, indent_code, is_columnless_table,
    is_literate_code, is_loose, item_separator, literate_tracks, note_label_gap,
    offset_quoted_table, ordered_field, ordered_marker, pad_marker, quote_block, render_html_attr,
    term_lines,
};
use crate::markdown_common::{
    BlockLayout, Joined, Lead, atx_heading_marker, bare_definition_list, collapse_html_block,
    html_div, is_html_format, is_markdown_format, join_blocks, needs_separator, push_open_tag,
    setext_heading, verbatim_raw_block,
};

use self::helpers::{
    caption_blocks_as_inlines, checkbox_state, collapse_trailing_newline, colon_fence_len,
    div_opener, extended_code_info, fence_run_len, github_code_info, header_attr_implicit,
    is_tex_format, nested_div_count, single_paragraph, strip_checkbox,
};
use self::yaml::yaml_metadata_block;

mod helpers;
mod inlines;
mod raw_html;
mod tables;
mod yaml;

/// The rendering configuration shared by every entry point and exposed to sibling writers that embed
/// markdown (the outline writer renders note text through this engine). The active [`Extensions`]
/// set decides which constructs have native syntax versus a fallback. `cmark` marks the `CommonMark`
/// writer family (`gfm`, `commonmark_x`) as opposed to the `markdown`-dialect family (`markdown` and
/// the sparse dialects): the two families share nearly identical extension sets but differ in a handful
/// of constructs no extension can distinguish: a div with no fenced-div syntax can wrap in raw
/// HTML for the former and renders its contents transparently for the latter; an ordered list with no
/// `fancy_lists`/`startnum` keeps its delimiter and start number for the former and collapses to
/// `1.` for the latter; a hard line break writes `\` for the former and two trailing spaces for the
/// latter. The flag also selects a fenced div's braced `{.class}` shorthand over the bare `class`
/// form. `notebook` marks the markdown cells of a notebook. `tab_stop` sets the indentation of
/// ordered-list fields, indented code, and note text.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MarkdownConfig {
    extensions: Extensions,
    cmark: bool,
    notebook: bool,
    tab_stop: usize,
}

impl MarkdownConfig {
    /// The full-featured markdown dialect, used when a sibling writer embeds markdown text.
    #[cfg(feature = "opml")]
    pub(crate) fn extended() -> Self {
        Self {
            extensions: presets::MARKDOWN,
            cmark: false,
            notebook: false,
            tab_stop: DEFAULT_TAB_STOP,
        }
    }

    /// A `markdown` dialect for the markdown cells of a notebook.
    #[cfg(feature = "ipynb")]
    pub(crate) fn notebook(extensions: Extensions, tab_stop: usize) -> Self {
        Self {
            extensions,
            cmark: false,
            notebook: true,
            tab_stop,
        }
    }

    fn has(self, ext: Extension) -> bool {
        self.extensions.contains(ext)
    }

    /// Whether a reader splits a pipe-table row into cells before it reads inline markup, so a `|`
    /// inside code or a link must be escaped too. Notebook renderers follow the `CommonMark`
    /// family here; a `markdown` dialect reads a code span as one unit.
    fn cells_split_first(self) -> bool {
        self.cmark || self.notebook
    }

    /// Whether spans (underline, small caps, the generic `Span`) have native bracketed-span syntax
    /// available, as opposed to an HTML `<span>` fallback.
    fn span_syntax(self) -> bool {
        self.has(Extension::BracketedSpans) || self.has(Extension::NativeSpans)
    }

    /// The marker a hard line break is written with: a trailing `\` for the `CommonMark` family and
    /// any `markdown` dialect with `escaped_line_breaks`, two trailing spaces otherwise.
    fn hard_break(self) -> &'static str {
        if self.cmark || self.has(Extension::EscapedLineBreaks) {
            "\\"
        } else {
            "  "
        }
    }
}

/// Render a document with a markdown-family writer. The active extension set is the one the caller
/// selected through the format spec; when the caller supplied none (a direct writer invocation
/// rather than a `convert` that seeds the target's own extensions) the writer's `default` dialect
/// set is used. `cmark` selects the `CommonMark` writer family's behaviors (see [`MarkdownConfig`]).
fn render_dialect(
    document: &Document,
    options: &WriterOptions,
    default: Extensions,
    cmark: bool,
) -> String {
    let extensions = if options.extensions.is_empty() {
        default
    } else {
        options.extensions
    };
    let config = MarkdownConfig {
        extensions,
        cmark,
        notebook: false,
        tab_stop: options.tab_stop.unwrap_or(DEFAULT_TAB_STOP),
    };
    render_document(
        document,
        config,
        options.columns.unwrap_or(FILL_COLUMN),
        options.wrap,
    )
}

/// Renders a document to the full-featured markdown dialect.
#[derive(Debug, Default, Clone, Copy)]
pub struct MarkdownWriter;

impl Writer for MarkdownWriter {
    fn render_document(&self, document: &Document, options: &WriterOptions) -> Result<String> {
        Ok(render_dialect(document, options, presets::MARKDOWN, false))
    }

    fn default_template(&self) -> Option<&'static str> {
        Some(include_str!("templates/default.markdown"))
    }

    fn title_block(&self, document: &Document, options: &WriterOptions) -> Result<Option<String>> {
        yaml_metadata_block(self, document, options)
    }

    fn body_ends_with_newline(&self) -> bool {
        true
    }
}

/// Renders a document to the GitHub-flavored markdown dialect.
#[derive(Debug, Default, Clone, Copy)]
pub struct GfmWriter;

impl Writer for GfmWriter {
    fn render_document(&self, document: &Document, options: &WriterOptions) -> Result<String> {
        Ok(render_dialect(document, options, presets::GFM, true))
    }

    fn default_template(&self) -> Option<&'static str> {
        Some(include_str!("templates/default.gfm"))
    }

    fn title_block(&self, document: &Document, options: &WriterOptions) -> Result<Option<String>> {
        yaml_metadata_block(self, document, options)
    }

    fn body_ends_with_newline(&self) -> bool {
        true
    }

    fn toc_link_anchors(&self) -> bool {
        false
    }
}

/// Renders a document to the `CommonMark` dialect with a broad set of inline and block extensions
/// enabled. Like the full markdown dialect it emits native syntax for spans, sub/superscript,
/// definition lists, and fenced divs, differing chiefly in that a fenced div always carries a braced
/// attribute block rather than the bare single-class shorthand.
#[derive(Debug, Default, Clone, Copy)]
pub struct CommonmarkXWriter;

impl Writer for CommonmarkXWriter {
    fn render_document(&self, document: &Document, options: &WriterOptions) -> Result<String> {
        Ok(render_dialect(
            document,
            options,
            presets::COMMONMARK_X,
            true,
        ))
    }

    fn default_template(&self) -> Option<&'static str> {
        Some(include_str!("templates/default.markdown"))
    }

    fn title_block(&self, document: &Document, options: &WriterOptions) -> Result<Option<String>> {
        yaml_metadata_block(self, document, options)
    }

    fn body_ends_with_newline(&self) -> bool {
        true
    }
}

/// Renders a document to the legacy GitHub Markdown dialect (`markdown_github`): backtick-fenced
/// code, pipe tables, strikeout, and task lists, with everything outside that set (spans,
/// sub/superscript, definition lists, fenced divs, math) falling back to HTML or indented forms.
#[derive(Debug, Default, Clone, Copy)]
pub struct MarkdownGithubWriter;

impl Writer for MarkdownGithubWriter {
    fn render_document(&self, document: &Document, options: &WriterOptions) -> Result<String> {
        Ok(render_dialect(
            document,
            options,
            presets::MARKDOWN_GITHUB,
            false,
        ))
    }

    fn default_template(&self) -> Option<&'static str> {
        Some(include_str!("templates/default.markdown"))
    }

    fn body_ends_with_newline(&self) -> bool {
        true
    }

    fn toc_link_anchors(&self) -> bool {
        false
    }
}

/// Renders a document to the PHP Markdown Extra dialect (`markdown_phpextra`): tilde-fenced code,
/// pipe tables, definition lists, footnotes, and header/link attributes, with everything outside
/// that set (strikeout, spans, sub/superscript, math, fenced divs) falling back to HTML or
/// indented forms. Its code fences use tildes since the dialect lacks backtick code blocks.
#[derive(Debug, Default, Clone, Copy)]
pub struct MarkdownPhpextraWriter;

impl Writer for MarkdownPhpextraWriter {
    fn render_document(&self, document: &Document, options: &WriterOptions) -> Result<String> {
        Ok(render_dialect(
            document,
            options,
            presets::MARKDOWN_PHPEXTRA,
            false,
        ))
    }

    fn default_template(&self) -> Option<&'static str> {
        Some(include_str!("templates/default.markdown"))
    }

    fn body_ends_with_newline(&self) -> bool {
        true
    }
}

/// Renders a document to the `MultiMarkdown` dialect (`markdown_mmd`): backtick-fenced code, pipe
/// tables, definition lists, footnotes, sub/superscript, and dollar math, with everything outside
/// that set (strikeout, spans, header attributes, fenced divs) falling back to HTML or indented
/// forms.
#[derive(Debug, Default, Clone, Copy)]
pub struct MarkdownMmdWriter;

impl Writer for MarkdownMmdWriter {
    fn render_document(&self, document: &Document, options: &WriterOptions) -> Result<String> {
        Ok(render_dialect(
            document,
            options,
            presets::MARKDOWN_MMD,
            false,
        ))
    }

    fn default_template(&self) -> Option<&'static str> {
        Some(include_str!("templates/default.markdown"))
    }

    fn body_ends_with_newline(&self) -> bool {
        true
    }

    fn toc_link_anchors(&self) -> bool {
        false
    }
}

/// Renders a document to the original Markdown dialect (`markdown_strict`): the sparsest `markdown`
/// dialect, with only raw HTML beyond plain Markdown. Code blocks indent, tables and strikeout and
/// sub/superscript fall back to HTML, task-list checkboxes keep their raw glyphs, and every other
/// richer construct degrades to its plainest form.
#[derive(Debug, Default, Clone, Copy)]
pub struct MarkdownStrictWriter;

impl Writer for MarkdownStrictWriter {
    fn render_document(&self, document: &Document, options: &WriterOptions) -> Result<String> {
        Ok(render_dialect(
            document,
            options,
            presets::MARKDOWN_STRICT,
            false,
        ))
    }

    fn default_template(&self) -> Option<&'static str> {
        Some(include_str!("templates/default.markdown"))
    }

    fn body_ends_with_newline(&self) -> bool {
        true
    }

    fn toc_link_anchors(&self) -> bool {
        false
    }
}

fn render_document(
    document: &Document,
    config: MarkdownConfig,
    width: usize,
    wrap: WrapMode,
) -> String {
    render_blocks_with_notes(&document.blocks, config, width, wrap)
}

/// Render `blocks` and append the footnote section, numbering nested notes after the others.
fn render_blocks_with_notes(
    blocks: &[Block],
    config: MarkdownConfig,
    width: usize,
    wrap: WrapMode,
) -> String {
    let render = |note_order| {
        let mut state = State::new(config, width, wrap);
        state.note_order = note_order;
        let body = state.blocks_to_string(blocks, width, 0);
        (state, body)
    };
    let (mut state, mut body) = render(NoteOrder::default());
    if let Some(plan) = state.note_order.plan(state.footnotes.len()) {
        (state, body) = render(plan);
    }
    let notes = state.note_order.arrange(state.footnotes);
    append_notes_after_closing(body.into(), notes)
}

/// Render a block sequence as a markdown fragment, accumulating footnotes for a trailing section.
/// The fragment ends with its text: trailing whitespace is dropped. Exposed so a writer embedding
/// markdown text can render a block list through this engine.
#[cfg(any(feature = "opml", feature = "ipynb"))]
pub(crate) fn render_blocks(
    blocks: &[Block],
    config: MarkdownConfig,
    width: usize,
    wrap: WrapMode,
) -> String {
    render_blocks_with_notes(blocks, config, width, wrap)
        .trim_end()
        .to_owned()
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug)]
struct State {
    config: MarkdownConfig,
    wrap: WrapMode,
    width: usize,
    footnotes: Vec<BlockText>,
    note_order: NoteOrder,
    small_caps: bool,
    /// Whether rendering is inside a super- or subscript written in a `markdown` dialect's own
    /// syntax, where a bare space would end the script and is written `\ ` instead.
    script: bool,
    /// Whether rendering is inside a pipe-table cell, whose every `|` is escaped once the cell is
    /// laid out.
    pipe_cell: bool,
    /// Whether a hard line break renders as a space: inside a single-line heading, notes included.
    breaks_as_spaces: bool,
    table_measurements: BTreeMap<(usize, usize, bool), [Vec<usize>; 2]>,
    /// Whether rendering is somewhere inside a list item, a definition, or a table cell, where a
    /// [`Block::Plain`] runs on into the block after it instead of standing apart as a paragraph
    /// does.
    in_item: bool,
    /// Whether rendering is somewhere inside a list item (not a definition or table cell).
    in_list_item: bool,
    /// Whether rendering is somewhere inside a list item or a definition, table cells included,
    /// where a space before any ordered-list marker is held.
    in_list_content: bool,
    /// Whether the next block opens content hung under a list marker or quote prefix, where a
    /// space that opens its paragraph stays between the prefix and the first word.
    hang: bool,
    /// The closing count of the note body recorded last, which a single-paragraph list item
    /// holding notes takes as its own.
    note_closing: usize,
}

impl State {
    fn new(config: MarkdownConfig, width: usize, wrap: WrapMode) -> Self {
        Self {
            config,
            wrap,
            width,
            footnotes: Vec::new(),
            note_order: NoteOrder::default(),
            small_caps: false,
            script: false,
            pipe_cell: false,
            breaks_as_spaces: false,
            table_measurements: BTreeMap::new(),
            in_item: false,
            in_list_item: false,
            in_list_content: false,
            hang: false,
            note_closing: 0,
        }
    }

    /// Render a list item's, definition's, or table cell's blocks, which run on as
    /// [`Self::blocks_to_string`] describes, together with everything nested inside them.
    fn item_to_string(&mut self, blocks: &[Block], width: usize, initial: usize) -> Joined {
        let outer = std::mem::replace(&mut self.in_item, true);
        let outer_list = std::mem::take(&mut self.in_list_item);
        let body = self.blocks_to_string(blocks, width, initial);
        self.in_item = outer;
        self.in_list_item = outer_list;
        body
    }

    /// Render a note's blocks as a sequence of their own, whatever container holds the note. A
    /// paragraph that opens the note starts `initial` columns in, after the note's marker.
    fn note_blocks(&mut self, blocks: &[Block], width: usize, initial: usize) -> Joined {
        let opens_paragraph = matches!(blocks.first(), Some(Block::Plain(_) | Block::Para(_)));
        let in_item = std::mem::take(&mut self.in_item);
        let in_list_item = std::mem::take(&mut self.in_list_item);
        let in_list_content = std::mem::take(&mut self.in_list_content);
        let hang = std::mem::take(&mut self.hang);
        let body = self.blocks_to_string(blocks, width, if opens_paragraph { initial } else { 0 });
        self.in_item = in_item;
        self.in_list_item = in_list_item;
        self.in_list_content = in_list_content;
        self.hang = hang;
        body
    }

    /// Render a list item's blocks as [`Self::item_to_string`] does, inside a list item.
    fn list_item_to_string(&mut self, blocks: &[Block], width: usize, initial: usize) -> Joined {
        let outer = std::mem::replace(&mut self.in_item, true);
        let outer_list = std::mem::replace(&mut self.in_list_item, true);
        let outer_content = std::mem::replace(&mut self.in_list_content, true);
        let body = self.blocks_to_string(blocks, width, initial);
        self.in_item = outer;
        self.in_list_item = outer_list;
        self.in_list_content = outer_content;
        body
    }

    /// Render a block sequence as [`join_blocks`] does. Content hung after a marker or prefix
    /// (`hang`, or an `initial` offset) keeps an empty opening paragraph as an empty first line;
    /// elsewhere [`Joined::opened_empty`] reports one to the caller.
    fn blocks_to_string(&mut self, blocks: &[Block], width: usize, initial: usize) -> Joined {
        let hang = std::mem::take(&mut self.hang);
        join_blocks(self, blocks, width, Lead { hang, initial })
    }

    fn block(&mut self, block: &Block, width: usize) -> BlockText {
        let hang = std::mem::take(&mut self.hang);
        match block {
            Block::Plain(inlines) | Block::Para(inlines) => {
                let pieces = self.paragraph_pieces(inlines);
                let keep_leading = hang
                    && matches!(pieces.first(), Some(Piece::Space | Piece::Soft))
                    && !self.opens_on_break(std::slice::from_ref(block));
                let (text, soft_opening) = fill_paragraph(&pieces, width, keep_leading, self.wrap);
                BlockText {
                    soft_opening,
                    ..BlockText::new(text)
                }
            }
            Block::Header(level, attr, inlines) => {
                BlockText::new(self.header(*level, attr, inlines))
            }
            Block::CodeBlock(attr, text) => BlockText::new(self.code_block(attr, text)),
            Block::RawBlock(format, text) => {
                let text = self.raw_block(format, text);
                // A raw block's own closing newlines do not merge with the separator after it.
                if self.config.cmark {
                    BlockText::new(text)
                } else {
                    BlockText {
                        text,
                        ..BlockText::default()
                    }
                }
            }
            Block::BlockQuote(blocks) => self.block_quote(blocks, width, 0),
            Block::BulletList(items) => self.bullet_list(items, width),
            Block::OrderedList(attrs, items) => self.ordered_list(attrs, items, width),
            Block::DefinitionList(items) => {
                let list = self.definition_list(items, width);
                BlockText::closed_by(list.text, list.closing)
            }
            Block::HorizontalRule => BlockText::new("-".repeat(self.width)),
            Block::Div(attr, blocks) => self.div(attr, blocks, width, hang),
            Block::LineBlock(lines) => BlockText::new(self.line_block(lines, width)),
            Block::Figure(attr, caption, blocks) => {
                BlockText::new(self.figure(attr, caption, blocks, width))
            }
            Block::Table(table) => BlockText::new(self.table(table, width)),
        }
    }

    fn block_quote(&mut self, blocks: &[Block], width: usize, initial: usize) -> BlockText {
        let margin = if self.config.has(Extension::LiterateHaskell) {
            3
        } else {
            2
        };
        self.hang = initial == 0;
        let body = self.blocks_to_string(blocks, width.saturating_sub(margin), initial);
        let closing = closing_newlines(&body.text).max(body.closing);
        let quoted = quote_block(&self.offset_opening(blocks, body.text));
        if self.config.has(Extension::LiterateHaskell) {
            BlockText::closed_by(indent_block(&quoted, " ", " "), closing)
        } else {
            BlockText::closed_by(quoted, closing)
        }
    }

    /// Render a heading. A `CommonMark` heading whose text holds a hard line break keeps it, and
    /// at level one or two takes the setext form; elsewhere a hard break becomes a space.
    fn header(&mut self, level: i64, attr: &Attr, inlines: &[Inline]) -> String {
        let hashes = self.heading_marker(level);
        let hashes = if self.config.has(Extension::LiterateHaskell) {
            hashes.replace('#', "=")
        } else {
            hashes
        };
        let multiline = self.config.cmark && !self.breaks_as_spaces && has_line_break(inlines);
        let outer = std::mem::replace(&mut self.breaks_as_spaces, !multiline);
        let text = self.heading_text(inlines);
        self.breaks_as_spaces = outer;
        let slug: Option<fn(&str) -> String> = if self.config.has(Extension::GfmAutoIdentifiers) {
            Some(carta_ast::slug_gfm)
        } else if self.config.has(Extension::AutoIdentifiers) {
            Some(carta_ast::slug)
        } else {
            None
        };
        let implicit = header_attr_implicit(attr, inlines, slug);
        let suffix = if self.config.has(Extension::MmdHeaderIdentifiers) {
            // MultiMarkdown writes only a trailing `[id]`; classes/key-values drop, auto-regenerable ids are omitted.
            if implicit {
                String::new()
            } else {
                format!(" [{}]", attr.id)
            }
        } else if !self.config.has(Extension::HeaderAttributes) || implicit {
            String::new()
        } else {
            format!(" {}", attr_braces(attr))
        };
        if multiline && level <= 2 {
            setext_heading(level, &text, &suffix)
        } else if self.config.has(Extension::LiterateHaskell) {
            format!("{hashes} {text}{suffix} {hashes}")
        } else {
            format!("{hashes} {text}{suffix}")
        }
    }

    /// The `#` run that opens a heading. The `CommonMark` family has no heading below level six.
    /// The `markdown` dialects read a longer run as a deeper heading, so they keep the level.
    fn heading_marker(&self, level: i64) -> String {
        if self.config.cmark {
            return atx_heading_marker(level);
        }
        let level = usize::try_from(level.max(1)).unwrap_or(usize::MAX);
        budget::charge(level);
        if budget::exhausted() {
            return String::new();
        }
        "#".repeat(level)
    }

    /// The info string of a fenced code block with these attributes, or `None` where the block is
    /// indented instead.
    fn code_info(&self, attr: &Attr) -> Option<String> {
        if !self.config.has(Extension::BacktickCodeBlocks)
            && !self.config.has(Extension::FencedCodeBlocks)
        {
            return None;
        }
        if self.config.has(Extension::FencedCodeAttributes) {
            extended_code_info(attr)
        } else {
            github_code_info(attr)
        }
    }

    fn code_block(&mut self, attr: &Attr, text: &str) -> String {
        let literate = self.config.has(Extension::LiterateHaskell) && is_literate_code(attr);
        if literate && attr.id.is_empty() && attr.attributes.is_empty() && attr.classes.len() == 2 {
            return literate_tracks(text);
        }
        let body = if literate {
            text
        } else {
            text.strip_suffix('\n').unwrap_or(text)
        };
        let Some(info) = self.code_info(attr) else {
            return indent_code(text, self.config.tab_stop);
        };
        let fence_char = if self.config.has(Extension::BacktickCodeBlocks) {
            '`'
        } else {
            '~'
        };
        let fence = fence_char
            .to_string()
            .repeat(fence_run_len(body, fence_char));
        // A lone newline still occupies one empty content line.
        if text.is_empty() {
            format!("{fence}{info}\n{fence}")
        } else {
            format!("{fence}{info}\n{body}\n{fence}")
        }
    }

    /// Whether the dialect embeds raw HTML or TeX of `format` as it is.
    fn raw_block_native(&self, format: &Format) -> bool {
        if is_html_format(format) {
            self.config.has(Extension::RawHtml)
        } else if is_tex_format(format) {
            self.config.has(Extension::RawTex)
        } else {
            false
        }
    }

    /// Whether a raw block of `format` is written in a `raw_attribute` fence, which the next block
    /// follows on the next line.
    fn raw_block_fenced(&self, format: &Format) -> bool {
        !is_markdown_format(format, self.config.cmark)
            && !self.raw_block_native(format)
            && self.config.has(Extension::RawAttribute)
    }

    /// Whether a raw block of `format` is left out of the output.
    fn raw_block_dropped(&self, format: &Format) -> bool {
        !is_markdown_format(format, self.config.cmark)
            && !self.raw_block_native(format)
            && !self.config.has(Extension::RawAttribute)
    }

    /// Whether a div is written with markup of its own (a fence or an HTML wrapper) rather than
    /// as its bare content.
    fn div_marked(&self) -> bool {
        self.config.has(Extension::FencedDivs) || self.div_wrapped()
    }

    /// Whether a div is written as an HTML `<div>` wrapper.
    fn div_wrapped(&self) -> bool {
        !self.config.has(Extension::FencedDivs)
            && self.config.has(Extension::RawHtml)
            && (self.config.cmark
                || self.config.has(Extension::NativeDivs)
                || self.config.has(Extension::MarkdownInHtmlBlocks)
                || self.config.has(Extension::MarkdownAttribute))
    }

    fn raw_block(&mut self, format: &Format, text: &str) -> String {
        if is_markdown_format(format, self.config.cmark) {
            return verbatim_raw_block(text);
        }
        if self.raw_block_native(format) {
            if self.config.cmark && is_html_format(format) {
                return collapse_html_block(text);
            }
            if is_html_format(format)
                && self.config.has(Extension::MarkdownAttribute)
                && let Some(marked) = raw_html::mark_markdown_content(text)
            {
                return collapse_trailing_newline(&marked);
            }
            return collapse_trailing_newline(text);
        }
        // Other raw formats require `raw_attribute` fences; otherwise omit them.
        if !self.config.has(Extension::RawAttribute) {
            return String::new();
        }
        let body = collapse_trailing_newline(text);
        let fence = "`".repeat(fence_run_len(&body, '`'));
        if text.is_empty() {
            format!("{fence}{{={}}}\n{fence}", format.0)
        } else {
            format!("{fence}{{={}}}\n{body}\n{fence}", format.0)
        }
    }

    /// Render a div. Where the dialect has no div syntax its content stands in its place, so a
    /// `hang` (see [`State::hang`]) carries on to that content.
    fn div(&mut self, attr: &Attr, blocks: &[Block], width: usize, hang: bool) -> BlockText {
        self.hang = hang && !self.div_marked();
        let body = self.blocks_to_string(blocks, width, 0);
        if !self.config.has(Extension::FencedDivs) {
            // HTML-aware dialects wrap divs; `markdown_attribute` adds `data-markdown="1"`.
            if self.div_wrapped() {
                let marker = self.config.has(Extension::MarkdownAttribute);
                let open = fill(&div_tag_pieces(attr, marker), width, self.wrap);
                return BlockText::new(html_div(&open, blocks, &body));
            }
            return BlockText::closed_by(body.text, body.closing);
        }
        let fence = ":".repeat(colon_fence_len(&body.text).max(3 + nested_div_count(blocks)));
        let opener = div_opener(attr, self.config.cmark);
        // The fence drops the blank lines closing the content, though not a contentless block's.
        let text = if body.closes_on_empty_line {
            body.text.as_str()
        } else {
            body.text.trim_end_matches('\n')
        };
        // Empty lines opening a paragraph merge into the fence line; a code block keeps its own.
        let text = if matches!(
            blocks.first(),
            Some(Block::Para(_) | Block::Plain(_) | Block::LineBlock(_))
        ) {
            text.trim_start_matches('\n')
        } else {
            text
        };
        BlockText::new(if text.is_empty() {
            format!("{fence}{opener}\n{fence}")
        } else if body.opened_empty || self.opens_apart(blocks) {
            format!("{fence}{opener}\n\n{text}\n{fence}")
        } else {
            format!("{fence}{opener}\n{text}\n{fence}")
        })
    }

    fn line_block(&mut self, lines: &[Vec<Inline>], width: usize) -> String {
        if !self.config.has(Extension::LineBlocks) {
            // The breaks between lines are the block's own, even inside a heading's note.
            let outer = std::mem::take(&mut self.breaks_as_spaces);
            let pieces = self.paragraph_pieces(&lines.join(&Inline::LineBreak));
            self.breaks_as_spaces = outer;
            return fill_hang(&pieces, width, self.wrap);
        }
        let rendered: Vec<String> = lines
            .iter()
            .map(|line| {
                let body = fill_hang(&self.pieces(line), width.saturating_sub(2), self.wrap);
                indent_block(&body, "| ", "  ")
            })
            .collect();
        rendered.join("\n")
    }

    fn bullet_list(&mut self, items: &[Vec<Block>], width: usize) -> BlockText {
        if self.config.has(Extension::TaskLists)
            && let Some(rendered) = self.task_list(items, width)
        {
            return rendered;
        }
        let loose = is_loose(items);
        let (first, rest) = self.bullet_fields();
        let body_width = width.saturating_sub(rest.len());
        let rendered = items
            .iter()
            .map(|item| self.list_item(item, body_width, &first, &rest))
            .collect();
        let list = BlockText::join(rendered, item_separator(loose));
        BlockText::closed_by(list.text, list.closing)
    }

    /// The first-line marker and continuation indent of a bullet item. Under `four_space_rule` both
    /// fill a tab stop of at least two columns.
    fn bullet_fields(&self) -> (String, String) {
        if self.config.has(Extension::FourSpaceRule) {
            let field = self.config.tab_stop.max(2);
            (pad_marker("-", field), " ".repeat(field))
        } else {
            ("- ".to_owned(), "  ".to_owned())
        }
    }

    /// Render one list item's body under its marker. A single-paragraph item is filled straight
    /// into the item buffer with the marker prefixes; any other item keeps the render-then-indent
    /// path.
    fn list_item(
        &mut self,
        item: &[Block],
        body_width: usize,
        first: &str,
        rest: &str,
    ) -> BlockText {
        let initial = first.len().saturating_sub(rest.len());
        if let Some(inlines) = single_paragraph(item)
            && !self.opens_on_break(item)
        {
            self.note_closing = 0;
            let outer = std::mem::replace(&mut self.in_list_content, true);
            let pieces = self.paragraph_pieces(inlines);
            self.in_list_content = outer;
            let text = if initial > 0 {
                let body = fill_offset(&pieces, body_width, initial, self.wrap);
                indent_block(&body, first, rest)
            } else if matches!(pieces.first(), Some(Piece::Space | Piece::Soft)) {
                let (body, _) = fill_paragraph(&pieces, body_width, true, self.wrap);
                indent_block(&body, first, rest)
            } else {
                let mut out = String::new();
                fill_into(&mut out, &pieces, body_width, self.wrap, first, rest);
                out
            };
            return BlockText {
                text,
                closing: self.note_closing,
                soft_opening: false,
            };
        }
        self.hang = initial == 0;
        let body = self.list_item_to_string(item, body_width, initial);
        let text = indent_block(&self.offset_opening(item, body.text), first, rest);
        BlockText::closed_by(text, body.closing)
    }

    /// Whether a container's content opens with a block that stays a blank line below the
    /// container's own marker: a horizontal rule, a definition list written in its own syntax, or
    /// a table with no columns.
    fn opens_apart(&self, blocks: &[Block]) -> bool {
        match self.opening_block(blocks) {
            Some(Block::HorizontalRule) => true,
            Some(Block::DefinitionList(_)) => self.config.has(Extension::DefinitionLists),
            Some(block) => self.native_tables() && is_columnless_table(block),
            None => false,
        }
    }

    /// The block that opens a rendered sequence, looking past dropped raw blocks and into divs
    /// that carry no markup of their own.
    fn opening_block<'a>(&self, blocks: &'a [Block]) -> Option<&'a Block> {
        let first = blocks.iter().find(
            |block| !matches!(block, Block::RawBlock(format, _) if self.raw_block_dropped(format)),
        );
        match first {
            Some(Block::Div(_, children)) if !self.div_marked() => self.opening_block(children),
            _ => first,
        }
    }

    /// Whether a container's content opens with display math set on a line of its own, which
    /// leaves the container's first line empty.
    fn opens_on_break(&self, blocks: &[Block]) -> bool {
        let Some(Block::Plain(inlines) | Block::Para(inlines)) = blocks.first() else {
            return false;
        };
        self.display_math_breaks()
            && matches!(
                inlines
                    .iter()
                    .find(|inline| !matches!(inline, Inline::Space | Inline::SoftBreak)),
                Some(Inline::Math(MathType::DisplayMath, _))
            )
    }

    /// Push a rendered body onto its own lines below the marker when [`Self::opens_apart`] or
    /// [`Self::opens_on_break`] holds, and seat an opening table against the marker.
    fn offset_opening(&self, blocks: &[Block], body: String) -> String {
        if body.is_empty() {
            body
        } else if self.opens_apart(blocks) {
            format!("\n\n{body}")
        } else if self.opens_on_break(blocks) {
            format!("\n{body}")
        } else {
            offset_quoted_table(self.opening_block(blocks), body)
        }
    }

    /// A bullet list every item of which begins with a checkbox glyph renders as a task list. Each
    /// item's leading glyph and the space after it are replaced with the `[ ]`/`[x]` marker.
    fn task_list(&mut self, items: &[Vec<Block>], width: usize) -> Option<BlockText> {
        let marks: Option<Vec<bool>> = items.iter().map(|item| checkbox_state(item)).collect();
        let marks = marks?;
        let loose = is_loose(items);
        let (bullet, rest) = self.bullet_fields();
        let body_width = width.saturating_sub(rest.len());
        let rendered = items
            .iter()
            .zip(marks)
            .map(|(item, checked)| {
                let stripped = strip_checkbox(item);
                let body = self.list_item_to_string(&stripped, body_width, 4);
                let marker = format!("{bullet}[{}] ", if checked { 'x' } else { ' ' });
                BlockText::closed_by(indent_block(&body.text, &marker, &rest), body.closing)
            })
            .collect();
        let list = BlockText::join(rendered, item_separator(loose));
        Some(BlockText::closed_by(list.text, list.closing))
    }

    fn ordered_list(
        &mut self,
        attrs: &ListAttributes,
        items: &[Vec<Block>],
        width: usize,
    ) -> BlockText {
        let loose = is_loose(items);
        let (style, delim) = self.ordered_marks(attrs);
        let start = self.ordered_start(attrs);
        let rendered = items
            .iter()
            .enumerate()
            .map(|(offset, item)| {
                let marker = ordered_marker(start, offset, style, delim);
                let first_field = ordered_field(&marker, self.config.tab_stop);
                let field = if self.config.has(Extension::FourSpaceRule) {
                    self.config.tab_stop
                } else {
                    first_field
                };
                let first = format!("{marker:<first_field$}");
                let rest = " ".repeat(field);
                self.list_item(item, width.saturating_sub(field), &first, &rest)
            })
            .collect();
        let list = BlockText::join(rendered, item_separator(loose));
        BlockText::closed_by(list.text, list.closing)
    }

    /// The numeral style and delimiter to render an ordered list with. With the fancy-list extension
    /// the source style and delimiter are kept. Without it the `CommonMark` family still collapses the
    /// style to decimal but keeps a closing-parenthesis delimiter; the `markdown` dialects have
    /// no rich-list syntax at all and collapse every list to a decimal period (`1.`).
    fn ordered_marks(&self, attrs: &ListAttributes) -> (ListNumberStyle, ListNumberDelim) {
        if self.config.has(Extension::FancyLists) {
            return (attrs.style, attrs.delim);
        }
        if self.config.cmark {
            let delim = match attrs.delim {
                ListNumberDelim::OneParen | ListNumberDelim::TwoParens => ListNumberDelim::OneParen,
                ListNumberDelim::Period | ListNumberDelim::DefaultDelim => ListNumberDelim::Period,
            };
            return (ListNumberStyle::Decimal, delim);
        }
        (ListNumberStyle::Decimal, ListNumberDelim::Period)
    }

    /// The first ordered-list number. The `CommonMark` family and the `startnum` extension honor the
    /// source list's start number; the other `markdown` dialects renumber from 1.
    fn ordered_start(&self, attrs: &ListAttributes) -> i64 {
        if self.config.cmark || self.config.has(Extension::Startnum) {
            attrs.start
        } else {
            1
        }
    }

    fn definition_list(
        &mut self,
        items: &[(Vec<Inline>, Vec<Vec<Block>>)],
        width: usize,
    ) -> BlockText {
        if !self.config.has(Extension::DefinitionLists) {
            return bare_definition_list(self, items, width);
        }
        let groups = items
            .iter()
            .map(|(term, definitions)| self.definition_group(term, definitions, width))
            .collect();
        BlockText::join(groups, "\n\n")
    }

    /// One term and its definitions in definition-list syntax: the term on its own line, then each
    /// definition introduced by `:` with a two-column hanging indent. The group is tight, with no
    /// blank line between its parts, when its first definition opens with a [`Block::Plain`]. An
    /// empty term contributes no line.
    fn definition_group(
        &mut self,
        term: &[Inline],
        definitions: &[Vec<Block>],
        width: usize,
    ) -> BlockText {
        let term_line = self.term_line(term);
        let tight = matches!(
            definitions.first().and_then(|blocks| blocks.first()),
            Some(Block::Plain(_))
        );
        let bodies = definitions
            .iter()
            .map(|definition| {
                let (first, rest) = if self.config.has(Extension::FourSpaceRule) {
                    let field = self.config.tab_stop.max(2);
                    (pad_marker(":", field), " ".repeat(field))
                } else {
                    (": ".to_owned(), "  ".to_owned())
                };
                self.hang = true;
                let outer = std::mem::replace(&mut self.in_list_content, true);
                let body = self.item_to_string(definition, width.saturating_sub(rest.len()), 0);
                self.in_list_content = outer;
                let body_text = self.offset_opening(definition, body.text);
                BlockText::closed_by(indent_block(&body_text, &first, &rest), body.closing)
            })
            .collect();
        let separator = if tight { "\n" } else { "\n\n" };
        let definitions = BlockText::join(bodies, separator);
        let text = if term_line.is_empty() {
            definitions.text
        } else if definitions.text.is_empty() {
            term_line
        } else {
            format!("{term_line}{separator}{}", definitions.text)
        };
        BlockText {
            text,
            closing: definitions.closing,
            soft_opening: false,
        }
    }

    /// Render a definition term without wrapping it, keeping each forced break as a line end. A soft
    /// break is a space, since the term syntax holds a single line, except that the `CommonMark`
    /// family's term spans lines and keeps a soft break as a line end under [`WrapMode::Preserve`].
    fn term_line(&mut self, term: &[Inline]) -> String {
        let pieces = self.paragraph_pieces(term);
        term_lines(
            &pieces,
            self.config.cmark && self.wrap == WrapMode::Preserve,
        )
    }

    fn figure(&mut self, attr: &Attr, caption: &Caption, blocks: &[Block], width: usize) -> String {
        if self.config.has(Extension::ImplicitFigures)
            && let Some(rendered) = self.implicit_figure(attr, caption, blocks, width)
        {
            return rendered;
        }
        if !self.config.has(Extension::RawHtml) {
            let body = self.blocks_to_string(blocks, width, 0).text;
            let caption = self.blocks_to_string(&caption.long, width, 0).text;
            return match (body.is_empty(), caption.is_empty()) {
                (true, _) => caption,
                (_, true) => body,
                _ => format!("{body}\n\n{caption}"),
            };
        }
        crate::html::render_fragment(
            &[Block::Figure(
                Box::new(attr.clone()),
                Box::new(caption.clone()),
                blocks.to_vec(),
            )],
            self.wrap,
            self.width,
        )
    }

    /// A figure renders as a paragraph holding a bare image when it carries at most an identifier
    /// and its body is a single image, without an identifier of its own, in a `Plain` block. The
    /// image takes the figure's identifier. The visible text is the caption; the image's alt text,
    /// when non-empty and not already equal to the caption, is preserved as an `alt` attribute.
    /// Returns `None` when the shorthand does not apply or the dialect cannot write the image's
    /// attributes, so the caller can fall back to an HTML figure.
    fn implicit_figure(
        &mut self,
        attr: &Attr,
        caption: &Caption,
        blocks: &[Block],
        width: usize,
    ) -> Option<String> {
        if !attr.classes.is_empty() || !attr.attributes.is_empty() {
            return None;
        }
        let [Block::Plain(inlines)] = blocks else {
            return None;
        };
        let [Inline::Image(image_attr, alt, target)] = inlines.as_slice() else {
            return None;
        };
        if !image_attr.id.is_empty() {
            return None;
        }
        let caption_inlines = caption_blocks_as_inlines(&caption.long)?;
        let alt_text = crate::common::plain_text_with_quotes(alt);
        let mut image_attr = image_attr.clone();
        image_attr.id.clone_from(&attr.id);
        if !alt_text.is_empty()
            && alt_text != crate::common::plain_text_with_quotes(&caption_inlines)
        {
            image_attr
                .attributes
                .insert(0, ("alt".into(), alt_text.into()));
        }
        if self.image_renders_as_html(&image_attr) {
            return None;
        }
        let mut out = Vec::new();
        self.image(&image_attr, &caption_inlines, target, &mut out);
        Some(fill(&out, width, self.wrap))
    }
}

impl BlockLayout for State {
    fn sequence_block(&mut self, block: &Block, width: usize, lead: Lead) -> BlockText {
        self.hang = lead.hang;
        let part = if lead.initial > 0 {
            match block {
                Block::BlockQuote(children) => self.block_quote(children, width, lead.initial),
                _ => self.note_block_offset(block, width, lead.initial),
            }
        } else {
            self.block(block, width)
        };
        self.hang = false;
        part
    }

    fn definition_block(&mut self, block: &Block, width: usize) -> Joined {
        let outer = std::mem::replace(&mut self.in_list_content, true);
        let body = self.blocks_to_string(std::slice::from_ref(block), width, 0);
        self.in_list_content = outer;
        body
    }

    fn definition_term(&mut self, term: &[Inline]) -> String {
        let mut pieces = self.paragraph_pieces(term);
        chomp_breaks(&mut pieces);
        term_lines(&pieces, self.wrap == WrapMode::Preserve)
    }

    fn in_item(&self) -> bool {
        self.in_item
    }

    /// Whether an HTML comment must separate two blocks: [`needs_separator`], judging a code block
    /// by whether it is written indented.
    fn needs_separator(&self, previous: &Block, block: &Block) -> bool {
        match (previous, block) {
            (
                Block::BulletList(_) | Block::OrderedList(..) | Block::DefinitionList(_),
                Block::CodeBlock(attr, _),
            ) => {
                let literate = self.config.has(Extension::LiterateHaskell)
                    && is_literate_code(attr)
                    && attr.id.is_empty()
                    && attr.attributes.is_empty()
                    && attr.classes.len() == 2;
                !literate && self.code_info(attr).is_none()
            }
            _ => needs_separator(previous, block),
        }
    }

    /// Whether a block keeps a blank line above it even after a [`Block::Plain`] it would otherwise
    /// run on from: a horizontal rule, a definition list, or, in a list item, a fenced div.
    fn stands_apart(&self, block: &Block) -> bool {
        self.opens_apart(std::slice::from_ref(block))
            || (matches!(block, Block::Div(..))
                && self.in_list_item
                && self.config.has(Extension::FencedDivs))
    }

    /// A raw block written in a `raw_attribute` fence is followed on the next line, and outside
    /// the `CommonMark` family a raw block not ending in a newline runs on into a raw or plain
    /// block after it.
    fn runs_on(&self, previous: &Block, block: &Block) -> bool {
        matches!(previous, Block::RawBlock(format, _) if self.raw_block_fenced(format))
            || (!self.config.cmark
                && matches!(previous, Block::RawBlock(_, text) if !text.ends_with('\n'))
                && matches!(block, Block::RawBlock(..) | Block::Plain(_)))
    }

    /// Raw output and the comment separator leave a blank line above only in the `CommonMark`
    /// family.
    fn blank_above(&self, previous: &Block, separator: &str) -> bool {
        if self.config.cmark {
            separator != "\n"
        } else {
            separator == "\n\n" && !matches!(previous, Block::RawBlock(..))
        }
    }

    fn definition_opens_apart(&self, definition: &[Block]) -> bool {
        self.opens_apart(definition)
    }
}

impl State {
    /// Record a footnote in `[^n]:` syntax and return its `[^n]` marker.
    fn footnote(&mut self, blocks: &[Block]) -> String {
        let index = self.notes().len();
        self.notes().push(BlockText::default());
        let number = self.note_order.reserve(index);
        let marker = format!("[^{number}]");
        let label = format!("{marker}:");
        let gap = note_label_gap(number, self.config.tab_stop);
        let outer = self.note_order.enter(index);
        let body = self.note_body(blocks, label.len() + gap);
        self.note_order.leave(outer);
        let starts_inline = matches!(blocks.first(), Some(Block::Plain(_) | Block::Para(_)));
        let text = if starts_inline {
            format!("{label}{}{}", " ".repeat(gap), body.text)
        } else if body.text.is_empty() {
            label
        } else {
            let separator = if self.opens_apart(blocks) {
                "\n\n"
            } else {
                "\n"
            };
            let indent = " ".repeat(self.config.tab_stop);
            format!(
                "{label}{separator}{}",
                indent_block(&body.text, &indent, &indent)
            )
        };
        if let Some(slot) = self.notes().get_mut(index) {
            *slot = BlockText {
                text,
                closing: body.closing,
                soft_opening: false,
            };
        }
        marker
    }
}

impl NotesHost for State {
    fn notes(&mut self) -> &mut Vec<BlockText> {
        &mut self.footnotes
    }

    fn note_order(&mut self) -> &mut NoteOrder {
        &mut self.note_order
    }

    fn render_block(&mut self, block: &Block, width: usize) -> BlockText {
        self.block(block, width)
    }

    fn render_offset_paragraph(
        &mut self,
        inlines: &[Inline],
        width: usize,
        initial: usize,
    ) -> String {
        let pieces = self.paragraph_pieces(inlines);
        fill_offset(&pieces, width, initial, self.wrap)
    }

    fn base_width(&self) -> usize {
        self.width
    }

    fn tab_stop(&self) -> usize {
        self.config.tab_stop
    }

    fn note_opens_apart(&self, blocks: &[Block]) -> bool {
        self.opens_apart(blocks)
    }

    fn record_note(&mut self, blocks: &[Block]) -> String {
        let index = self.notes().len();
        // Without `footnotes` there is no `[^n]` syntax; notes degrade to the numbered `[n]` form.
        let marker = if self.config.has(Extension::Footnotes) {
            self.footnote(blocks)
        } else {
            self.numbered_note(blocks)
        };
        self.note_closing = self.footnotes.get(index).map_or(0, |note| note.closing);
        marker
    }

    fn offset_note_body(&mut self, blocks: &[Block], initial: usize) -> BlockText {
        self.note_blocks(blocks, self.width, initial).into()
    }

    fn note_body(&mut self, blocks: &[Block], initial: usize) -> BlockText {
        let tab_stop = self.config.tab_stop;
        let width = self.base_width().saturating_sub(tab_stop);
        let starts_inline = matches!(blocks.first(), Some(Block::Plain(_) | Block::Para(_)));
        let body = self.note_blocks(blocks, width, initial.saturating_sub(tab_stop));
        if starts_inline {
            BlockText {
                text: indent_block(&body.text, "", &" ".repeat(tab_stop)),
                closing: body.closing,
                soft_opening: false,
            }
        } else {
            body.into()
        }
    }
}

/// The pieces of an HTML `<div>` opening tag, which may fold between attributes. With `marker` a
/// `data-markdown="1"` attribute follows the identifier and classes.
fn div_tag_pieces(attr: &Attr, marker: bool) -> Vec<Piece> {
    let identity = Attr {
        attributes: Vec::new(),
        ..attr.clone()
    };
    let rest = Attr {
        attributes: attr.attributes.clone(),
        ..Attr::default()
    };
    let data = if marker { " data-markdown=\"1\"" } else { "" };
    let mut pieces = Vec::new();
    push_open_tag(
        &mut pieces,
        &format!(
            "<div{}{data}{}>",
            render_html_attr(&identity),
            render_html_attr(&rest)
        ),
    );
    pieces
}

/// The attribute block of a header, table, div, or code block: `{#id .class key="val"}` with the
/// braces.
fn attr_braces(attr: &Attr) -> String {
    format!("{{{}}}", attr_parts(attr).join(" "))
}

/// Append the attribute block that follows inline markup. In running text it may fold between
/// two attributes, never inside one.
fn push_attr_braces(out: &mut Vec<Piece>, attr: &Attr) {
    let parts = attr_parts(attr);
    let Some(last) = parts.len().checked_sub(1) else {
        out.push(Piece::text("{}"));
        return;
    };
    for (index, part) in parts.into_iter().enumerate() {
        if index > 0 {
            out.push(Piece::Space);
        }
        let open = if index == 0 { "{" } else { "" };
        let close = if index == last { "}" } else { "" };
        out.push(Piece::text(format!("{open}{part}{close}")));
    }
}

/// The parts of an attribute block: id, then classes, then key/value pairs. Unlike HTML attributes,
/// unknown keys are emitted verbatim.
fn attr_parts(attr: &Attr) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    if !attr.id.is_empty() {
        parts.push(format!("#{}", escape_attr_text(&attr.id)));
    }
    for class in &attr.classes {
        if class.is_empty() {
            continue;
        }
        parts.push(format!(".{}", escape_attr_text(class)));
    }
    for (key, value) in &attr.attributes {
        parts.push(format!(
            "{}=\"{}\"",
            escape_attr_text(key),
            escape_attr_text(value)
        ));
    }
    parts
}

/// Backslash-escape the quotes and backslashes of an attribute's id, class, key, or value.
fn escape_attr_text(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(test)]
mod escaping_tests;

#[cfg(test)]
mod tests;
