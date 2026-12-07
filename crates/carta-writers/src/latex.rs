//! Render a LaTeX document fragment without a trailing newline.

use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::sync::LazyLock;

use carta_ast::{
    Attr, Block, Caption, Document, Inline, ListAttributes, ListNumberDelim, ListNumberStyle,
};
use carta_core::sections::{
    SectionOpening, division_opening, merges_into_section, opening_heading_level, section_opening,
};
use carta_core::{
    Extension, MetaVarStyle, Result, TocStyle, TopLevelDivision, WrapMode, Writer, WriterOptions,
};
#[cfg(feature = "highlight")]
use carta_highlight::Highlighter;

use crate::common::{
    FILL_COLUMN, Piece, attribute_value, checkbox_state, list_is_tight, numeral,
    plain_text_with_quotes, strip_checkbox, wrap_delim,
};

mod code;
mod escaping;
mod inline;
mod tables;

use self::code::code_block;
use self::escaping::{EscapeMode, escape_smart, is_passthrough_format};
use self::inline::{DeferredNote, InlineLayout, push_inlines, trim_number};
use self::tables::render_table;

/// Renders a document to a LaTeX fragment.
#[derive(Debug, Default, Clone, Copy)]
pub struct LatexWriter;

/// Insert the image-sizing definition shared by the article and slide templates.
pub(crate) fn with_image_bounds(template: &str) -> String {
    template.replace(
        "${image-bounds}$",
        r"\newcommand{\pandocbounded}[1]{%
  \begingroup
  \setbox0=\hbox{#1}%
  \ifdim\wd0>\linewidth
    \setbox0=\hbox{\resizebox{\linewidth}{!}{\box0}}%
  \fi
  \ifdim\dimexpr\ht0+\dp0\relax>0.9\textheight
    \resizebox*{!}{0.9\textheight}{\box0}%
  \else
    \box0
  \fi
  \endgroup
}",
    )
}

impl Writer for LatexWriter {
    fn render_document(&self, document: &Document, options: &WriterOptions) -> Result<String> {
        let context =
            Context::new(options, Dialect::Article).with_division(options.top_level_division, true);
        let body = render_run(
            &document.blocks,
            options.columns.unwrap_or(FILL_COLUMN),
            context,
        );
        Ok(body.text.trim_end_matches('\n').to_owned())
    }

    fn default_template(&self) -> Option<&'static str> {
        static TEMPLATE: LazyLock<String> =
            LazyLock::new(|| with_image_bounds(include_str!("templates/default.latex")));
        Some(&TEMPLATE)
    }

    fn meta_var_style(&self) -> MetaVarStyle {
        MetaVarStyle::Pdf
    }

    fn toc_style(&self) -> TocStyle {
        TocStyle::Native
    }

    fn numbers_sections_natively(&self) -> bool {
        true
    }
}

/// Slides use presentation links, footnotes, lists, and tables.
/// `incremental` adds `[<+->]` overlays to lists; `level` is the deck's slide level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dialect {
    Article,
    Slide { incremental: bool, level: i64 },
}

impl Dialect {
    /// The slide dialect for a deck whose frames open at heading `level`, with item overlays
    /// disabled, the default for frame content.
    pub(crate) fn slide(level: i64) -> Dialect {
        Dialect::Slide {
            incremental: false,
            level,
        }
    }

    fn is_slide(self) -> bool {
        matches!(self, Dialect::Slide { .. })
    }

    /// The same dialect with its incremental overlay set to `incremental`; a no-op for the article
    /// dialect, which has no overlays.
    pub(crate) fn with_incremental(self, incremental: bool) -> Dialect {
        match self {
            Dialect::Article => Dialect::Article,
            Dialect::Slide { level, .. } => Dialect::Slide { incremental, level },
        }
    }
}

/// The settings content renders under: those of the document, and those the enclosing constructs
/// set.
#[derive(Clone, Copy)]
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct Context<'a> {
    dialect: Dialect,
    wrap: WrapMode,
    /// Typographic punctuation is spelled with its ASCII forms.
    smart: bool,
    /// How many ordered lists enclose the content.
    enum_depth: usize,
    #[cfg(feature = "highlight")]
    highlighter: Option<&'a Highlighter>,
    #[cfg(feature = "highlight")]
    idiomatic: bool,
    in_table: bool,
    stacked_lines: bool,
    /// Inside a block other than a division, where a division's heading opens no section.
    nested: bool,
    /// Inside a block quote, where a sectioning command needs a line to start from.
    quoted: bool,
    /// Inside a caption, a moving argument where inline code needs `\protect`.
    in_caption: bool,
    /// Inside a footnote, where a code block needs the `Verbatim` environment.
    in_note: bool,
    /// Inside a figure, where a nested figure cannot open a float of its own.
    in_figure: bool,
    literate_code: bool,
    /// The footnote texts that follow the enclosing note, slide table or figure, whose marks stay
    /// in place.
    deferred_notes: Option<&'a RefCell<Vec<DeferredNote>>>,
    /// Set while the first block of a definition list item renders, where each list starts with
    /// `\hfill` so it opens below the term. A nested definition list clears it.
    definition_start: Option<&'a Cell<bool>>,
    /// How many sectioning commands above `\section` the top heading level opens.
    division_shift: i64,
    /// Whether a heading that would open a chapter opens a part, for a class without chapters.
    chapter_as_part: bool,
}

impl<'a> Context<'a> {
    /// The context of a document in `dialect`, drawn from the writer options.
    pub(crate) fn new(options: &'a WriterOptions, dialect: Dialect) -> Self {
        Context {
            dialect,
            wrap: options.wrap,
            smart: options.extensions.contains(Extension::Smart),
            enum_depth: 0,
            #[cfg(feature = "highlight")]
            highlighter: options.highlight.highlighter.as_deref(),
            #[cfg(feature = "highlight")]
            idiomatic: options.highlight.idiomatic,
            in_table: false,
            stacked_lines: false,
            nested: false,
            quoted: false,
            in_caption: false,
            in_note: false,
            in_figure: false,
            literate_code: options.extensions.contains(Extension::LiterateHaskell),
            deferred_notes: None,
            definition_start: None,
            division_shift: 0,
            chapter_as_part: false,
        }
    }

    /// The same context with the top heading level opening `division`. A class without chapters
    /// (`chapters` false) opens parts for both larger divisions, the levels below keeping their
    /// commands.
    pub(crate) fn with_division(mut self, division: TopLevelDivision, chapters: bool) -> Self {
        self.division_shift = match division {
            TopLevelDivision::Default | TopLevelDivision::Section => 0,
            TopLevelDivision::Part if chapters => 2,
            TopLevelDivision::Chapter | TopLevelDivision::Part => 1,
        };
        self.chapter_as_part = !chapters && self.division_shift > 0;
        self
    }

    /// The same context with the slide dialect's incremental overlay set to `incremental`.
    fn with_incremental(mut self, incremental: bool) -> Self {
        self.dialect = self.dialect.with_incremental(incremental);
        self
    }

    fn with_enum_depth(mut self, enum_depth: usize) -> Self {
        self.enum_depth = enum_depth;
        self
    }

    fn table_content(mut self) -> Self {
        self.in_table = true;
        self
    }

    fn caption(mut self) -> Self {
        self.in_caption = true;
        self
    }

    fn note(mut self) -> Self {
        self.in_note = true;
        self
    }

    fn nested(mut self) -> Self {
        self.nested = true;
        self
    }

    fn quoted(mut self) -> Self {
        self.quoted = true;
        self
    }

    fn figure_content(mut self) -> Self {
        self.in_figure = true;
        self
    }
}

/// Render the content of a frame or of a division inside one (see [`slide_body_into`]).
pub(crate) fn render_slide_body(blocks: &[Block], width: usize, context: Context<'_>) -> BlockRun {
    BlockRun::collect(|run| {
        slide_body_into(run, blocks, width, context, 0);
    })
}

/// Append frame content whose lines sit `indent` columns in. Each heading opens a section (see
/// [`slide_section_into`]) that holds the blocks up to the next heading at its level or above; a
/// section division holds its own blocks. Other blocks render in place.
fn slide_body_into(
    run: &mut RunWriter<'_>,
    blocks: &[Block],
    width: usize,
    context: Context<'_>,
    indent: usize,
) {
    let mut rest = blocks;
    while let Some((block, tail)) = rest.split_first() {
        rest = tail;
        let Some(open) = section_opening(block) else {
            push_block(run, block, width, context, indent);
            continue;
        };
        let body = open.body.unwrap_or_else(|| {
            let end = tail
                .iter()
                .position(|next| {
                    opening_heading_level(next).is_some_and(|level| level <= open.level)
                })
                .unwrap_or(tail.len());
            let (body, after) = tail.split_at(end);
            rest = after;
            body
        });
        slide_section_into(run, &open, body, width, context, indent);
    }
}

/// Append a section inside a frame, whose lines sit `indent` columns in. Frames cannot nest, so a
/// section at or below the slide level becomes a `block` environment holding its blocks; a section
/// above it keeps its sectioning command, its blocks following in place.
fn slide_section_into(
    run: &mut RunWriter<'_>,
    open: &SectionOpening<'_>,
    body: &[Block],
    width: usize,
    context: Context<'_>,
    indent: usize,
) {
    if let Dialect::Slide { level, .. } = context.dialect
        && open.level < level
    {
        let heading = Attr {
            id: open.section.id.clone(),
            ..open.heading.clone()
        };
        let text = header(open.level, &heading, open.title, width, context.nested());
        run.push(&BlockRun::printed(indent_list_body(&text, indent)));
        slide_body_into(run, body, width, context, indent);
        return;
    }
    run.open(false);
    let title = render_titled_open("\\begin{block}{", open.title, width, context);
    run.out.push_str(&indent_list_body(&title, indent));
    let pad = " ".repeat(indent);
    if !open.section.id.is_empty() {
        let _ = write!(run.out, "\n{pad}{}", phantom_label(&open.section.id));
    }
    run.out.push('\n');
    let mut inner = RunWriter::new(run.out);
    carta_core::with_stack(|| {
        slide_body_into(&mut inner, body, width, context, indent);
    });
    if inner.printed {
        let close = if inner.blank_after { "\n\n" } else { "\n" };
        run.out.push_str(close);
    }
    let _ = write!(run.out, "{pad}\\end{{block}}");
}

/// Render a section heading above a presentation's slide level.
pub(crate) fn render_heading(
    level: i64,
    attr: &Attr,
    inlines: &[Inline],
    width: usize,
    context: Context<'_>,
) -> String {
    header(level, attr, inlines, width, context)
}

/// Render a titled environment opening: a `prefix` literal (such as `\begin{frame}{`), the title
/// inlines, and a closing `}`, all reflowed as one unit so the title wraps at the fill column with
/// the prefix counted against the first line. The closing brace glues to the final word.
pub(crate) fn render_titled_open(
    prefix: &str,
    inlines: &[Inline],
    width: usize,
    context: Context<'_>,
) -> String {
    let mut pieces = InlineLayout::default();
    pieces.push(Piece::text(prefix.to_owned()));
    pieces.append(inline_pieces(inlines, width, context));
    pieces.push(Piece::text("}"));
    pieces.render(width, context.wrap)
}

/// The anchor markup for an element carrying an identifier, exposed for slide-level scaffolding.
pub(crate) fn anchor(id: &str) -> String {
    phantom_label(id)
}

/// A rendered block sequence. A block holding only spaces prints nothing yet still claims the blank
/// line that separates blocks: `blank_before` and `blank_after` record such a claim before the first
/// or after the last printed block, and a sequence that prints nothing carries it in both.
#[derive(Default)]
pub(crate) struct BlockRun {
    pub(crate) text: String,
    pub(crate) blank_before: bool,
    pub(crate) blank_after: bool,
}

impl BlockRun {
    fn printed(text: String) -> Self {
        Self {
            text,
            ..Self::default()
        }
    }

    fn blank() -> Self {
        Self {
            text: String::new(),
            blank_before: true,
            blank_after: true,
        }
    }

    /// Collect the blocks that `write` appends into one sequence.
    fn collect(write: impl FnOnce(&mut RunWriter<'_>)) -> Self {
        let mut text = String::new();
        let mut run = RunWriter::new(&mut text);
        write(&mut run);
        let (printed, blank_before, blank_after) = (run.printed, run.blank_before, run.blank_after);
        if printed && blank_before {
            text.remove(0);
        }
        Self {
            text,
            blank_before,
            blank_after,
        }
    }

    /// Append `next` after a blank line, merging the blank-line claims that meet between them.
    fn extend(&mut self, next: BlockRun) {
        if next.text.is_empty() {
            self.blank_before |= self.text.is_empty() && next.blank_before;
            self.blank_after |= next.blank_after;
            return;
        }
        if self.text.is_empty() {
            self.blank_before |= next.blank_before;
            self.text = next.text;
        } else {
            self.text.push_str("\n\n");
            self.text.push_str(&next.text);
        }
        self.blank_after = next.blank_after;
    }

    /// The sequence as text, opening or closing on an empty line where a blank-line claim sits at
    /// that end; empty when nothing prints.
    pub(crate) fn into_text(self) -> String {
        if self.text.is_empty() {
            return self.text;
        }
        let mut out = String::with_capacity(self.text.len() + 2);
        if self.blank_before {
            out.push('\n');
        }
        out.push_str(&self.text);
        if self.blank_after {
            out.push('\n');
        }
        out
    }
}

/// Render a block sequence with a blank line between blocks, dropping those that produce no output.
pub(crate) fn render_blocks(blocks: &[Block], width: usize, context: Context<'_>) -> String {
    render_run(blocks, width, context).into_text()
}

fn render_run(blocks: &[Block], width: usize, context: Context<'_>) -> BlockRun {
    let mut run = BlockRun::default();
    for block in blocks {
        run.extend(block_run(block, width, context));
    }
    run
}

fn block_run(block: &Block, width: usize, context: Context<'_>) -> BlockRun {
    let context = if matches!(block, Block::Div(..)) {
        context
    } else {
        context.nested()
    };
    let text = match block {
        Block::Plain(inlines) | Block::Para(inlines) => {
            let layout = inline_pieces(inlines, width, context);
            let text = layout.render(width, context.wrap);
            if text.is_empty() && layout.has_space() {
                return BlockRun::blank();
            }
            text
        }
        Block::LineBlock(lines) => {
            let text = line_block(lines, width, context);
            if text.is_empty()
                && lines
                    .iter()
                    .any(|line| inline_pieces(line, width, context).has_space())
            {
                return BlockRun::blank();
            }
            text
        }
        Block::Div(attr, blocks) => {
            return div(attr, blocks, width, context);
        }
        Block::Header(level, attr, inlines) => header(*level, attr, inlines, width, context),
        Block::CodeBlock(attr, text) => {
            let mut rendered = code_block(attr, text, context);
            if context.in_table {
                rendered.push('\n');
            }
            rendered
        }
        Block::RawBlock(format, text) => {
            if is_passthrough_format(&format.0, context.dialect) {
                text.strip_suffix('\n').unwrap_or(text).to_owned()
            } else {
                String::new()
            }
        }
        Block::BlockQuote(blocks) => block_quote(blocks, width, context),
        Block::BulletList(items) => {
            let mut text = String::new();
            bullet_list(&mut text, items, width, context, 0);
            text
        }
        Block::OrderedList(attrs, items) => {
            let mut text = String::new();
            ordered_list(&mut text, attrs, items, width, context, 0);
            text
        }
        Block::DefinitionList(items) => definition_list(items, width, context),
        Block::HorizontalRule => {
            "\\begin{center}\\rule{0.5\\linewidth}{0.5pt}\\end{center}".to_owned()
        }
        Block::Figure(attr, caption, blocks) => figure(attr, caption, blocks, width, context),
        Block::Table(table) => render_table(table, width, context),
    };
    BlockRun::printed(text)
}

/// The sectioning commands from the outermost down; a level-one heading opens `\section` unless a
/// larger top-level division shifts it up.
const SECTIONING_COMMANDS: [&str; 7] = [
    "part",
    "chapter",
    "section",
    "subsection",
    "subsubsection",
    "paragraph",
    "subparagraph",
];

/// The sectioning command a heading at `level` opens, `None` outside the command hierarchy.
fn sectioning_command(level: i64, context: Context<'_>) -> Option<&'static str> {
    let index = level.checked_add(1)?.checked_sub(context.division_shift)?;
    let command = *SECTIONING_COMMANDS.get(usize::try_from(index).ok()?)?;
    if context.chapter_as_part && command == "chapter" {
        Some("part")
    } else {
        Some(command)
    }
}

fn header(
    level: i64,
    attr: &Attr,
    inlines: &[Inline],
    width: usize,
    context: Context<'_>,
) -> String {
    let Some((layout, toc)) = heading_layout(level, attr, inlines, width, context) else {
        return inlines_to_string(inlines, width, context);
    };
    let heading = layout.render(width, context.wrap);
    let rendered = match toc {
        Some(toc) => format!("{heading}\n{}", toc.render(width, context.wrap)),
        None => heading,
    };
    // A sectioning command cannot open a quote's paragraph without an empty box before it.
    if context.quoted {
        format!("\\mbox{{}}%\n{rendered}")
    } else {
        rendered
    }
}

/// The sectioning command of a heading, with its label, laid out as inline pieces, and for an
/// unnumbered heading the `\addcontentsline` that follows it. `None` when no sectioning command
/// exists for the level.
fn heading_layout(
    level: i64,
    attr: &Attr,
    inlines: &[Inline],
    width: usize,
    context: Context<'_>,
) -> Option<(InlineLayout, Option<InlineLayout>)> {
    let command = sectioning_command(level, context)?;
    let unnumbered = attr.classes.iter().any(|class| class == "unnumbered");
    let star = if unnumbered { "*" } else { "" };
    let inner = inline_pieces_in(inlines, width, true, context);

    let mut layout = InlineLayout::default();
    layout.push(Piece::text(format!("\\{command}{star}")));
    if let Some(short) = short_title(inlines, width, context) {
        layout.push(Piece::text("["));
        layout.append(short);
        layout.push(Piece::text("]"));
    }
    layout.push(Piece::text("{"));
    let pdf = escape_smart(
        &plain_text_with_quotes(inlines),
        EscapeMode::Text,
        context.smart,
    );
    // A heading whose markup reads the same as its bookmark text needs no separate bookmark string.
    let unwrapped = if context.wrap == WrapMode::Preserve {
        WrapMode::Preserve
    } else {
        WrapMode::None
    };
    if inner.render(width, unwrapped) == *pdf {
        layout.append(inner.clone());
    } else {
        layout.push(Piece::text("\\texorpdfstring{"));
        layout.append(inner.clone());
        layout.push(Piece::text(format!("}}{{{pdf}}}")));
    }
    layout.push(Piece::text("}"));
    if !attr.id.is_empty() {
        layout.push(Piece::text(format!(
            "\\label{{{}}}",
            escaping::cross_reference_label(&attr.id)
        )));
    }
    let toc = unnumbered.then(|| {
        let mut toc = InlineLayout::default();
        toc.push(Piece::text(format!(
            "\\addcontentsline{{toc}}{{{command}}}{{"
        )));
        toc.append(inner);
        toc.push(Piece::text("}"));
        toc
    });
    Some((layout, toc))
}

/// The blocks a footnote's text flows through: a leading division that renders nothing of its own
/// gives way to its blocks, and one that hands its identifier to its heading to that heading, so
/// the first line counts the note's opening.
fn note_flow<'a>(blocks: &'a [Block], context: Context<'_>) -> Vec<std::borrow::Cow<'a, Block>> {
    use std::borrow::Cow;
    let Some((Block::Div(attr, inner), rest)) = blocks.split_first() else {
        return blocks.iter().map(Cow::Borrowed).collect();
    };
    let slide_region = context.dialect.is_slide()
        && (has_class(attr, "columns")
            || has_class(attr, "incremental")
            || has_class(attr, "nonincremental"));
    let mut flow = if slide_region {
        return blocks.iter().map(Cow::Borrowed).collect();
    } else if attr.id.is_empty() {
        note_flow(inner, context)
    } else if let Some((Block::Header(level, heading, inlines), after)) = inner.split_first()
        && hands_id_to_heading(attr, heading, inner, context)
    {
        let heading = Attr {
            id: attr.id.clone(),
            ..heading.as_ref().clone()
        };
        let mut flow = vec![Cow::Owned(Block::Header(
            *level,
            Box::new(heading),
            inlines.clone(),
        ))];
        flow.extend(after.iter().map(Cow::Borrowed));
        flow
    } else {
        return blocks.iter().map(Cow::Borrowed).collect();
    };
    flow.extend(rest.iter().map(Cow::Borrowed));
    flow
}

/// Render a `Div` (see [`div_into`]).
fn div(attr: &Attr, blocks: &[Block], width: usize, context: Context<'_>) -> BlockRun {
    BlockRun::collect(|run| {
        div_into(run, attr, blocks, width, context, 0);
    })
}

/// Append a `Div` whose lines sit `indent` columns in. A plain div emits its body under an optional
/// anchor; in the slide dialect a few recognized classes map to presentation constructs: a column
/// layout (`columns` with `column` children), and incremental regions (`incremental` /
/// `nonincremental`) that toggle whether the lists inside reveal their items one at a time. A slide
/// section division renders as a section inside the frame, and any other division in a frame's own
/// run holds frame content.
fn div_into(
    run: &mut RunWriter<'_>,
    attr: &Attr,
    blocks: &[Block],
    width: usize,
    context: Context<'_>,
    indent: usize,
) {
    if context.dialect.is_slide() {
        if has_class(attr, "columns") {
            let text = columns(attr, blocks, width, context);
            run.push(&BlockRun::printed(indent_list_body(&text, indent)));
            return;
        }
        let incremental = if has_class(attr, "incremental") {
            Some(true)
        } else if has_class(attr, "nonincremental") {
            Some(false)
        } else {
            None
        };
        if let Some(incremental) = incremental {
            slide_body_into(
                run,
                blocks,
                width,
                context.with_incremental(incremental),
                indent,
            );
            return;
        }
        if let Some(open) = division_opening(attr, blocks) {
            let body = open.body.unwrap_or_default();
            slide_section_into(run, &open, body, width, context, indent);
            return;
        }
    }
    // Inside another block a division's blocks are ordinary content, not frame content.
    let slide_body = context.dialect.is_slide() && !context.nested;
    if !slide_body
        && let Some((Block::Header(level, heading, inlines), rest)) = blocks.split_first()
        && hands_id_to_heading(attr, heading, blocks, context)
    {
        let heading = Attr {
            id: attr.id.clone(),
            ..heading.as_ref().clone()
        };
        let text = header(*level, &heading, inlines, width, context);
        run.push(&BlockRun::printed(indent_list_body(&text, indent)));
        for block in rest {
            push_block(run, block, width, context, indent);
        }
        return;
    }
    let body_into = |body: &mut RunWriter<'_>| {
        if slide_body {
            slide_body_into(body, blocks, width, context, indent);
        } else {
            for block in blocks {
                push_block(body, block, width, context, indent);
            }
        }
    };
    if attr.id.is_empty() {
        body_into(run);
        return;
    }
    run.open(false);
    let pad = " ".repeat(indent);
    let _ = write!(run.out, "{pad}{}", phantom_label(&attr.id));
    let label_end = run.out.len();
    run.out.push('\n');
    let body_start = run.out.len();
    let mut body = RunWriter::new(run.out);
    body_into(&mut body);
    let (printed, blank_after) = (body.printed, body.blank_after);
    if printed {
        while run.out.len() > body_start && run.out.ends_with('\n') {
            run.out.pop();
        }
    } else {
        run.out.truncate(label_end);
    }
    run.blank_after = printed && blank_after;
}

/// Whether a division's identifier labels its opening heading instead of an anchor of its own. At the
/// top level that takes a division that becomes the heading's section; inside other blocks, any
/// division led by a heading without an identifier.
fn hands_id_to_heading(
    attr: &Attr,
    heading: &Attr,
    blocks: &[Block],
    context: Context<'_>,
) -> bool {
    !attr.id.is_empty()
        && if context.nested {
            heading.id.is_empty()
        } else {
            merges_into_section(attr, blocks)
        }
}

/// Render a `columns` div as a `columns` environment whose `column` children become sized `column`
/// boxes. The environment's vertical alignment comes from the div's `align` attribute (`top`→`T`,
/// `bottom`→`b`, `center`→`c`, defaulting to `T`); a `totalwidth` attribute is carried through.
fn columns(attr: &Attr, blocks: &[Block], width: usize, context: Context<'_>) -> String {
    let align = match attribute_value(attr, "align") {
        Some("bottom") => "b",
        Some("center") => "c",
        _ => "T",
    };
    let total = attribute_value(attr, "totalwidth")
        .map(|value| format!(",totalwidth={value}"))
        .unwrap_or_default();
    let mut lines = Vec::new();
    if !attr.id.is_empty() {
        lines.push(phantom_label(&attr.id));
    }
    lines.push(format!("\\begin{{columns}}[{align}{total}]"));
    let boxes: Vec<String> = blocks
        .iter()
        .filter_map(|block| match block {
            Block::Div(column_attr, column_blocks) if has_class(column_attr, "column") => {
                Some(column(column_attr, column_blocks, width, context))
            }
            _ => None,
        })
        .collect();
    lines.push(boxes.join("\n\n"));
    lines.push("\\end{columns}".to_owned());
    lines.join("\n")
}

/// Render a single `column` div as a sized `column` box. Its fraction comes from a `width=NN%`
/// attribute, defaulting to `0.48` of the line width.
fn column(attr: &Attr, blocks: &[Block], width: usize, context: Context<'_>) -> String {
    let fraction = attribute_value(attr, "width")
        .and_then(parse_percent)
        .unwrap_or(0.48);
    let mut lines = Vec::new();
    if !attr.id.is_empty() {
        lines.push(phantom_label(&attr.id));
    }
    lines.push(format!(
        "\\begin{{column}}{{{}\\linewidth}}",
        trim_number(fraction)
    ));
    let body = render_slide_body(blocks, width, context).into_text();
    if !body.is_empty() {
        lines.push(body);
    }
    lines.push("\\end{column}".to_owned());
    lines.join("\n")
}

/// Parse a percentage attribute (`50%`) to its fraction (`0.5`); `None` when it is not a percentage.
fn parse_percent(value: &str) -> Option<f64> {
    let number = value.strip_suffix('%')?;
    number
        .trim()
        .parse::<f64>()
        .ok()
        .map(|percent| percent / 100.0)
}

fn has_class(attr: &Attr, class: &str) -> bool {
    attr.classes.iter().any(|candidate| candidate == class)
}

/// The anchor markup emitted for an element carrying an identifier outside a movable argument.
fn phantom_label(id: &str) -> String {
    format!(
        "\\protect\\phantomsection\\label{{{}}}",
        escaping::cross_reference_label(id)
    )
}

/// The anchor markup for an identifier inside a heading. A `\label` placed in a section's movable
/// argument can resolve to the wrong location, so an empty `\hypertarget` names the spot instead.
fn header_anchor(id: &str) -> String {
    format!(
        "\\protect\\hypertarget{{{}}}{{}}",
        escaping::cross_reference_label(id)
    )
}

/// Rewrite an identifier into a single token safe as a `\label`/`\hypertarget` name: ASCII
/// alphanumerics and `_-+=:;.` are kept, every other character becomes `ux` followed by its
/// lowercase hexadecimal code point.
fn to_label(id: &str) -> String {
    let mut label = String::with_capacity(id.len());
    for ch in id.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '+' | '=' | ':' | ';' | '.') {
            label.push(ch);
        } else {
            label.push_str("ux");
            let _ = write!(label, "{:x}", ch as u32);
        }
    }
    label
}

/// The overlay specification appended to a list environment: `[<+->]` inside an incremental slide
/// region so items reveal one at a time, empty otherwise.
fn overlay(dialect: Dialect) -> &'static str {
    if matches!(
        dialect,
        Dialect::Slide {
            incremental: true,
            ..
        }
    ) {
        "[<+->]"
    } else {
        ""
    }
}

/// Render a block quote. In the slide dialect a quote whose sole content is a single list is the
/// idiom for toggling that list's incremental overlay: the quote wrapper is dropped and the list
/// renders with the surrounding incremental state flipped. Any other quote keeps its `quote`
/// environment, with the incremental overlay suppressed inside it.
fn block_quote(blocks: &[Block], width: usize, context: Context<'_>) -> String {
    let mut out = String::new();
    quote_into(&mut RunWriter::new(&mut out), blocks, width, context, 0);
    out
}

/// Append a block quote (see [`block_quote`]) whose lines sit `indent` columns in.
fn quote_into(
    run: &mut RunWriter<'_>,
    blocks: &[Block],
    width: usize,
    context: Context<'_>,
    indent: usize,
) {
    if let (Dialect::Slide { incremental, .. }, [list]) = (context.dialect, blocks)
        && matches!(
            list,
            Block::BulletList(_) | Block::OrderedList(_, _) | Block::DefinitionList(_)
        )
    {
        push_block(
            run,
            list,
            width,
            context.with_incremental(!incremental),
            indent,
        );
        return;
    }
    run.open(false);
    let pad = " ".repeat(indent);
    let _ = writeln!(run.out, "{pad}\\begin{{quote}}");
    let mut body = RunWriter::new(run.out);
    for block in blocks {
        push_block(
            &mut body,
            block,
            width,
            context.with_incremental(false).quoted(),
            indent,
        );
    }
    if body.printed {
        let close = if body.blank_after { "\n\n" } else { "\n" };
        run.out.push_str(close);
    }
    let _ = write!(run.out, "{pad}\\end{{quote}}");
}

/// Append one block of a run whose lines sit `indent` columns in. Lists, quotes, definition lists,
/// figures and divisions lay out their own lines in place, so no enclosing item copies or indents
/// them again.
fn push_block(
    run: &mut RunWriter<'_>,
    block: &Block,
    width: usize,
    context: Context<'_>,
    indent: usize,
) {
    carta_core::with_stack(|| match block {
        Block::BulletList(items) => {
            run.open(false);
            bullet_list(run.out, items, width, context.nested(), indent);
        }
        Block::OrderedList(attrs, items) => {
            run.open(false);
            ordered_list(run.out, attrs, items, width, context.nested(), indent);
        }
        Block::BlockQuote(blocks) => quote_into(run, blocks, width, context.nested(), indent),
        Block::DefinitionList(items) => {
            definition_list_into(run, items, width, context.nested(), indent);
        }
        Block::Figure(attr, caption, blocks) => {
            figure_into(run, attr, caption, blocks, width, context.nested(), indent);
        }
        Block::Div(attr, blocks) => div_into(run, attr, blocks, width, context, indent),
        _ => {
            let mut next = block_run(block, width, context);
            if indent > 0 {
                next.text = indent_list_body(&next.text, indent);
            }
            run.push(&next);
        }
    });
}

/// Append a bullet list whose lines sit `indent` columns in.
fn bullet_list(
    out: &mut String,
    items: &[Vec<Block>],
    width: usize,
    context: Context<'_>,
    indent: usize,
) {
    let pad = " ".repeat(indent);
    open_below_term(out, &pad, context);
    let _ = write!(out, "{pad}\\begin{{itemize}}{}", overlay(context.dialect));
    if list_is_tight(items) {
        let _ = write!(out, "\n{pad}\\tightlist");
    }
    for item in items {
        let checked = checkbox_state(item);
        let stripped = checked.map(|_| strip_checkbox(item));
        let marker = match checked {
            Some(false) => "\\item[$\\square$]",
            Some(true) => "\\item[$\\boxtimes$]",
            None => "\\item",
        };
        out.push('\n');
        list_item(
            out,
            stripped.as_deref().unwrap_or(item),
            marker,
            width,
            context,
            indent,
        );
    }
    let _ = write!(out, "\n{pad}\\end{{itemize}}");
}

/// Append an ordered list whose lines sit `indent` columns in.
fn ordered_list(
    out: &mut String,
    attrs: &ListAttributes,
    items: &[Vec<Block>],
    width: usize,
    context: Context<'_>,
    indent: usize,
) {
    let depth = context.enum_depth + 1;
    let counter = enum_counter(depth);
    let pad = " ".repeat(indent);
    open_below_term(out, &pad, context);
    let _ = write!(out, "{pad}\\begin{{enumerate}}{}", overlay(context.dialect));
    let label = match context.dialect {
        Dialect::Article => label_definition(attrs, counter),
        Dialect::Slide { .. } => label_template(attrs),
    };
    if let Some(label) = label {
        let _ = write!(out, "\n{pad}{label}");
    }
    if attrs.start != 1 {
        let _ = write!(
            out,
            "\n{pad}\\setcounter{{{counter}}}{{{}}}",
            attrs.start.saturating_sub(1)
        );
    }
    if list_is_tight(items) {
        let _ = write!(out, "\n{pad}\\tightlist");
    }
    for item in items {
        out.push('\n');
        list_item(
            out,
            item,
            "\\item",
            width,
            context.with_enum_depth(depth),
            indent,
        );
    }
    let _ = write!(out, "\n{pad}\\end{{enumerate}}");
}

/// Start a list on the line below a definition term when it renders within the definition's first
/// block.
fn open_below_term(out: &mut String, pad: &str, context: Context<'_>) {
    if context.definition_start.is_some_and(Cell::get) {
        let _ = writeln!(out, "{pad}\\hfill");
    }
}

/// Indent each non-empty line of `body` by `indent` columns, leaving literal code environments and
/// the anchor lines that label them at the margin.
fn indent_list_body(body: &str, indent: usize) -> String {
    indent_outside_literals(body, indent, true)
}

/// The code environments whose lines stay at the margin, as opening and closing commands.
const LITERAL_ENVIRONMENTS: [(&str, &str); 5] = [
    ("\\begin{code}", "\\end{code}"),
    ("\\begin{verbatim}", "\\end{verbatim}"),
    ("\\begin{Verbatim}", "\\end{Verbatim}"),
    ("\\begin{lstlisting}", "\\end{lstlisting}"),
    ("\\begin{Shaded}", "\\end{Shaded}"),
];

/// Whether the last line of `body` closes a code environment.
pub(crate) fn ends_with_literal(body: &str) -> bool {
    let last = body.rsplit('\n').next().unwrap_or_default().trim_start();
    LITERAL_ENVIRONMENTS
        .iter()
        .any(|(_, close)| last.starts_with(close))
}

/// Indent like [`indent_list_body`], leaving the first line alone unless `first_line` is set.
pub(crate) fn indent_outside_literals(body: &str, indent: usize, first_line: bool) -> String {
    let opens_literal = |line: &str| {
        let trimmed = line.trim_start();
        LITERAL_ENVIRONMENTS
            .iter()
            .find_map(|(open, close)| trimmed.starts_with(open).then_some(*close))
    };
    let pad = " ".repeat(indent);
    let mut closing = None;
    let mut out = String::new();
    let mut lines = body.split('\n').peekable();
    let mut first = true;
    while let Some(line) = lines.next() {
        if !first {
            out.push('\n');
        }
        let padded = first_line || !first;
        first = false;
        let trimmed = line.trim_start();
        if closing.is_none() {
            closing = opens_literal(line);
        }
        // A code block's anchor line belongs to the literal block it labels.
        let anchors_literal = trimmed.starts_with("\\protect\\phantomsection\\label{")
            && trimmed.ends_with("}%")
            && lines
                .peek()
                .is_some_and(|next| opens_literal(next).is_some());
        if closing.is_none() && !anchors_literal && !line.is_empty() && padded {
            out.push_str(&pad);
        }
        out.push_str(line);
        if closing.is_some_and(|close| trimmed.starts_with(close)) {
            closing = None;
        }
    }
    out
}

/// Append a list item whose marker sits `indent` columns in, its body two columns further in outside
/// literal code environments.
fn list_item(
    out: &mut String,
    item: &[Block],
    marker: &str,
    width: usize,
    context: Context<'_>,
    indent: usize,
) {
    let width = width.saturating_sub(2);
    let inner = indent + 2;
    out.extend(std::iter::repeat_n(' ', indent));
    out.push_str(marker);
    let marker_end = out.len();
    if matches!(item.first(), Some(Block::Header(..))) {
        // A heading cannot open the item's first paragraph, so the item opens on a space.
        out.push_str(" ~");
    }
    out.push('\n');
    let body_start = out.len();
    let mut run = RunWriter::new(out);
    for block in item {
        push_block(&mut run, block, width, context, inner);
    }
    while out.len() > body_start && out.ends_with('\n') {
        out.pop();
    }
    if out.len() == body_start {
        out.truncate(marker_end);
    }
}

/// Appends blocks to a buffer the way [`BlockRun::extend`] joins them, for a caller that trims the
/// closing line breaks itself.
struct RunWriter<'a> {
    out: &'a mut String,
    printed: bool,
    /// Whether a blank-line claim opens the run, written out once a block prints.
    blank_before: bool,
    /// Whether a blank-line claim follows the last printed block.
    blank_after: bool,
}

impl<'a> RunWriter<'a> {
    fn new(out: &'a mut String) -> Self {
        Self {
            out,
            printed: false,
            blank_before: false,
            blank_after: false,
        }
    }

    /// Separate a block that prints from what precedes it.
    fn open(&mut self, blank_before: bool) {
        if self.printed {
            self.out.push_str("\n\n");
        } else if self.blank_before || blank_before {
            self.out.push('\n');
            self.blank_before = true;
        }
        self.printed = true;
        self.blank_after = false;
    }

    fn push(&mut self, run: &BlockRun) {
        if run.text.is_empty() {
            self.blank_before |= !self.printed && run.blank_before;
            self.blank_after |= run.blank_after;
        } else {
            self.open(run.blank_before);
            self.out.push_str(&run.text);
            self.blank_after = run.blank_after;
        }
    }
}

fn definition_list(
    items: &[(Vec<Inline>, Vec<Vec<Block>>)],
    width: usize,
    context: Context<'_>,
) -> String {
    let mut out = String::new();
    definition_list_into(&mut RunWriter::new(&mut out), items, width, context, 0);
    out
}

/// Append a definition list whose lines sit `indent` columns in.
fn definition_list_into(
    run: &mut RunWriter<'_>,
    items: &[(Vec<Inline>, Vec<Vec<Block>>)],
    width: usize,
    context: Context<'_>,
    indent: usize,
) {
    run.open(false);
    let pad = " ".repeat(indent);
    let fresh = Cell::new(false);
    let in_first_block = context.definition_start.unwrap_or(&fresh);
    let mut context: Context<'_> = context;
    context.definition_start = Some(in_first_block);
    let _ = write!(
        run.out,
        "{pad}\\begin{{description}}{}",
        overlay(context.dialect)
    );
    if is_tight_definitions(items) {
        let _ = write!(run.out, "\n{pad}\\tightlist");
    }
    for (term, definitions) in items {
        let internal_link = term.iter().any(
            |inline| matches!(inline, Inline::Link(_, _, target) if target.url.starts_with('#')),
        );
        // Braces keep an internal link's optional argument out of the item label's brackets.
        let (open, close) = if internal_link {
            ("\\item[{", "}]")
        } else {
            ("\\item[", "]")
        };
        let mut label = InlineLayout::default();
        label.push(Piece::text(open));
        label.append(inline_pieces(term, width, context));
        label.push(Piece::text(close));
        let mut header = label.render(width, context.wrap);
        if matches!(
            definitions.first().and_then(|blocks| blocks.first()),
            Some(Block::CodeBlock(..) | Block::Header(..))
        ) {
            header.push_str(" ~ ");
        }
        run.out.push('\n');
        run.out.push_str(&indent_list_body(&header, indent));
        let header_end = run.out.len();
        run.out.push('\n');
        let mut body = RunWriter::new(run.out);
        for (index, block) in definitions.iter().flatten().enumerate() {
            in_first_block.set(index == 0);
            push_block(&mut body, block, width, context, indent);
        }
        in_first_block.set(false);
        let (printed, blank_after) = (body.printed, body.blank_after);
        if !printed {
            run.out.truncate(header_end);
            continue;
        }
        if blank_after {
            run.out.push('\n');
        }
    }
    let _ = write!(run.out, "\n{pad}\\end{{description}}");
}

/// Render a line block, breaking each line with `\\`. An empty line needs a placeholder so the break
/// has content to act on: while only empty lines have been seen it is `\hfill\break` (which both fills
/// the line and breaks it, so no `\\` follows); once real content has appeared it is `\strut`, which
/// gives the otherwise-blank line its height ahead of the `\\`. A trailing empty line contributes
/// nothing beyond the break already closing the previous line. A line whose own content opens on a
/// non-breaking space takes the same strut ahead of it.
fn line_block(lines: &[Vec<Inline>], width: usize, context: Context<'_>) -> String {
    let mut out = String::new();
    let mut only_empty_so_far = true;
    for (index, line) in lines.iter().enumerate() {
        let is_last = index + 1 == lines.len();
        if !line.is_empty() {
            let mut pieces = inline_pieces(line, width, context);
            if !is_last {
                if line_needs_strut(line, context.dialect) {
                    pieces.push(Piece::text("\\strut "));
                }
                pieces.push(Piece::text("\\\\"));
            }
            let rendered = pieces.render(width, context.wrap);
            // A line opening on a non-breaking space carries no glyph to set its height.
            if !only_empty_so_far && rendered.starts_with('~') {
                out.push_str("\\strut ");
            }
            out.push_str(&rendered);
            only_empty_so_far = false;
        } else if is_last {
        } else if only_empty_so_far {
            out.push_str("\\hfill\\break");
        } else {
            out.push_str("\\strut \\\\");
        }
        if !is_last {
            out.push('\n');
        }
    }
    out
}

fn line_needs_strut(line: &[Inline], dialect: Dialect) -> bool {
    let mut pending = vec![line];
    while let Some(inlines) = pending.pop() {
        for inline in inlines {
            match inline {
                Inline::Code(..) | Inline::Space | Inline::SoftBreak => {}
                Inline::Emph(content)
                | Inline::Strong(content)
                | Inline::Underline(content)
                | Inline::Strikeout(content)
                | Inline::Superscript(content)
                | Inline::Subscript(content)
                | Inline::SmallCaps(content)
                | Inline::Quoted(_, content)
                | Inline::Cite(_, content)
                | Inline::Link(_, content, _)
                | Inline::Span(_, content) => pending.push(content),
                Inline::RawInline(format, _) if !is_passthrough_format(&format.0, dialect) => {}
                _ => return false,
            }
        }
    }
    true
}

fn figure(
    attr: &Attr,
    caption: &Caption,
    blocks: &[Block],
    width: usize,
    context: Context<'_>,
) -> String {
    let mut out = String::new();
    figure_into(
        &mut RunWriter::new(&mut out),
        attr,
        caption,
        blocks,
        width,
        context,
        0,
    );
    out
}

/// Append a figure whose lines sit `indent` columns in.
fn figure_into(
    run: &mut RunWriter<'_>,
    attr: &Attr,
    caption: &Caption,
    blocks: &[Block],
    width: usize,
    context: Context<'_>,
    indent: usize,
) {
    run.open(false);
    let pad = " ".repeat(indent);
    let float = !context.in_figure;
    if float {
        let _ = writeln!(run.out, "{pad}\\begin{{figure}}");
    }
    let _ = writeln!(run.out, "{pad}\\centering");
    let mut body = RunWriter::new(run.out);
    let body_context = context.figure_content();
    for block in blocks {
        push_block(&mut body, block, width, body_context, indent);
    }
    if body.printed {
        let close = if body.blank_after { "\n\n" } else { "\n" };
        run.out.push_str(close);
    }
    // A float's caption cannot hold a footnote, so its texts follow the figure.
    let notes = RefCell::new(Vec::new());
    let mut context = context.caption();
    context.deferred_notes = Some(&notes);
    let mut pieces = InlineLayout::default();
    pieces.push(Piece::text("\\caption"));
    if let Some(short) = short_caption(caption, width, context) {
        pieces.push(Piece::text("["));
        pieces.append(short);
        pieces.push(Piece::text("]"));
    }
    pieces.push(Piece::text("{"));
    pieces.append(inline_pieces(
        &crate::common::caption_inlines(&caption.long),
        width,
        context,
    ));
    let mut close = String::from("}");
    if !attr.id.is_empty() {
        let _ = write!(
            close,
            "\\label{{{}}}",
            escaping::cross_reference_label(&attr.id)
        );
    }
    pieces.push(Piece::text(close));
    let mut tail = pieces.render(width, context.wrap);
    if float {
        tail.push_str("\n\\end{figure}");
    }
    if let Some(texts) = inline::footnote_texts(&notes.into_inner(), "\n") {
        let _ = write!(tail, "\n{texts}");
    }
    run.out.push_str(&indent_list_body(&tail, indent));
}

/// The bracketed short form of a caption: its own short text, or else its text without footnotes
/// when it holds any, since a list of figures or tables cannot take a note.
fn short_caption(caption: &Caption, width: usize, context: Context<'_>) -> Option<InlineLayout> {
    let short = if let Some(short) = &caption.short {
        short.clone()
    } else {
        let mut text = crate::common::caption_inlines(&caption.long);
        if !drop_notes(&mut text) {
            return None;
        }
        text
    };
    Some(inline_pieces(&short, width, context))
}

/// Remove every footnote from `inlines` and the inlines nested in them, returning whether any was
/// removed.
fn drop_notes(inlines: &mut Vec<Inline>) -> bool {
    carta_core::with_stack(|| {
        let count = inlines.len();
        inlines.retain(|inline| !matches!(inline, Inline::Note(_)));
        let mut dropped = inlines.len() != count;
        for inline in inlines.iter_mut() {
            if let Inline::Emph(inner)
            | Inline::Strong(inner)
            | Inline::Underline(inner)
            | Inline::Strikeout(inner)
            | Inline::Superscript(inner)
            | Inline::Subscript(inner)
            | Inline::SmallCaps(inner)
            | Inline::Quoted(_, inner)
            | Inline::Cite(_, inner)
            | Inline::Link(_, inner, _)
            | Inline::Span(_, inner) = inline
            {
                dropped |= drop_notes(inner);
            }
        }
        dropped
    })
}

/// The leading `\def\labelenum…` an ordered list carries, or `None` when both numeral style and
/// delimiter are the renderer defaults (where the built-in label suffices).
fn label_definition(attrs: &ListAttributes, counter: &str) -> Option<String> {
    if matches!(attrs.style, ListNumberStyle::DefaultStyle)
        && matches!(attrs.delim, ListNumberDelim::DefaultDelim)
    {
        return None;
    }
    let numeral = numeral_command(attrs.style, counter);
    let label = wrap_delim(&numeral, attrs.delim);
    Some(format!("\\def\\label{counter}{{{label}}}"))
}

/// The `[…]` template line stating an ordered list's label inside a slide `enumerate`, or `None`
/// for the two spellings of the plain default, `(DefaultStyle, DefaultDelim)` and
/// `(Decimal, Period)`, where the environment's built-in `1.` label already applies. The template
/// renders the first numeral in the list's style, wrapped in its delimiter.
fn label_template(attrs: &ListAttributes) -> Option<String> {
    let is_default = matches!(attrs.style, ListNumberStyle::DefaultStyle)
        && matches!(attrs.delim, ListNumberDelim::DefaultDelim);
    let is_plain_decimal = matches!(attrs.style, ListNumberStyle::Decimal)
        && matches!(attrs.delim, ListNumberDelim::Period);
    if is_default || is_plain_decimal {
        return None;
    }
    let first = numeral(1, attrs.style);
    Some(format!("[{}]", wrap_delim(&first, attrs.delim)))
}

fn numeral_command(style: ListNumberStyle, counter: &str) -> String {
    let command = match style {
        ListNumberStyle::DefaultStyle | ListNumberStyle::Decimal | ListNumberStyle::Example => {
            "arabic"
        }
        ListNumberStyle::LowerAlpha => "alph",
        ListNumberStyle::UpperAlpha => "Alph",
        ListNumberStyle::LowerRoman => "roman",
        ListNumberStyle::UpperRoman => "Roman",
    };
    format!("\\{command}{{{counter}}}")
}

/// The LaTeX enumerate counter name for a nesting depth (`enumi`, `enumii`, …), capped at the four
/// levels LaTeX provides.
fn enum_counter(depth: usize) -> &'static str {
    match depth {
        0 | 1 => "enumi",
        2 => "enumii",
        3 => "enumiii",
        _ => "enumiv",
    }
}

fn is_tight_definitions(items: &[(Vec<Inline>, Vec<Vec<Block>>)]) -> bool {
    items
        .iter()
        .all(|(_, definitions)| list_is_tight(definitions))
}

/// The optional running-head argument for a heading. When the heading carries an inline that cannot
/// survive a section's movable argument (a footnote, an image, or an element with an identifier
/// anchor), those inlines are dropped and the remainder rendered as a short title. `None` when the
/// heading carries no such inline and so needs no short title.
fn short_title(inlines: &[Inline], width: usize, context: Context<'_>) -> Option<InlineLayout> {
    let visible: Vec<Inline> = inlines
        .iter()
        .filter(|inline| !contains_fragile(inline))
        .cloned()
        .collect();
    if visible.len() == inlines.len() || visible.is_empty() {
        return None;
    }
    Some(inline_pieces_in(&visible, width, true, context))
}

/// Whether an inline expands to a construct invalid in a heading's movable short-title argument: a
/// footnote, an image, or an element (itself or a descendant) carrying an identifier anchor.
fn contains_fragile(inline: &Inline) -> bool {
    match inline {
        Inline::Note(_) | Inline::Image(..) => true,
        Inline::Span(attr, inlines) => !attr.id.is_empty() || inlines.iter().any(contains_fragile),
        Inline::Emph(inlines)
        | Inline::Strong(inlines)
        | Inline::Underline(inlines)
        | Inline::Strikeout(inlines)
        | Inline::Superscript(inlines)
        | Inline::Subscript(inlines)
        | Inline::SmallCaps(inlines)
        | Inline::Quoted(_, inlines)
        | Inline::Cite(_, inlines)
        | Inline::Link(_, inlines, _) => inlines.iter().any(contains_fragile),
        _ => false,
    }
}

fn inlines_to_string(inlines: &[Inline], width: usize, context: Context<'_>) -> String {
    inline_pieces(inlines, width, context).render(width, context.wrap)
}

fn inline_pieces(inlines: &[Inline], width: usize, context: Context<'_>) -> InlineLayout {
    inline_pieces_in(inlines, width, false, context)
}

/// Render an inline list to pieces. `in_header` is set while rendering a heading's content, where an
/// identifier anchor is emitted as a `\hypertarget` rather than a `\phantomsection\label`.
fn inline_pieces_in(
    inlines: &[Inline],
    width: usize,
    in_header: bool,
    context: Context<'_>,
) -> InlineLayout {
    let mut out = InlineLayout::default();
    push_inlines(inlines, &mut out, width, in_header, false, context);
    out
}

#[cfg(test)]
mod tests;
