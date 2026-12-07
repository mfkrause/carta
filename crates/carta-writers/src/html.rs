//! HTML writer: renders the document model to an html5 fragment.
//!
//! Output is a fragment with no trailing newline; the caller appends one.

use std::fmt::Write as _;

use carta_ast::{Attr, Block, Document, Inline};
use carta_core::{Extension, MathMethod, MetaVarStyle, Result, WrapMode, Writer, WriterOptions};

use crate::common::{FILL_COLUMN, NoteOrder, clean_prefix_len, display_width};

mod helpers;
mod raw_markup;
mod render;

#[cfg(feature = "epub")]
pub(crate) use self::helpers::letter_prefix;
use self::helpers::{
    header_tag, render_attr_into, render_class_into, render_id_into, render_keyvals_into,
};

/// Renders a document to an html5 fragment.
#[derive(Debug, Default, Clone, Copy)]
pub struct HtmlWriter;

impl Writer for HtmlWriter {
    fn render_document(&self, document: &Document, options: &WriterOptions) -> Result<String> {
        Ok(render_with_flavor(
            &document.blocks,
            Flavor::Html5,
            Layout::new(options, Placement::Body),
            math_output(options),
            highlighting(options),
            options.extensions.contains(Extension::LiterateHaskell),
            options.section_divs,
        ))
    }

    fn render_meta_inlines(&self, inlines: &[Inline], options: &WriterOptions) -> Result<String> {
        let blocks = vec![Block::Plain(inlines.to_vec())];
        render_meta(blocks, Flavor::Html5, Placement::Inline, options)
    }

    fn render_meta_blocks(&self, blocks: &[Block], options: &WriterOptions) -> Result<String> {
        render_meta(blocks.to_vec(), Flavor::Html5, Placement::Blocks, options)
    }

    fn default_template(&self) -> Option<&'static str> {
        Some(include_str!("templates/default.html"))
    }

    fn meta_var_style(&self) -> MetaVarStyle {
        MetaVarStyle::Web
    }

    fn numbers_sections_in_body(&self) -> bool {
        true
    }
}

/// Renders a document to an html4 fragment. The html4 dialect uses presentational attributes
/// (`align`, `width`) where html5 uses inline `style`, wraps figures in `<div class="float">`
/// rather than `<figure>`, groups footnotes in a `<div>` rather than a `<section>`, drops the
/// ARIA document roles, and emits non-standard attributes by their bare name rather than under a
/// `data-` prefix.
#[derive(Debug, Default, Clone, Copy)]
pub struct Html4Writer;

impl Writer for Html4Writer {
    fn render_document(&self, document: &Document, options: &WriterOptions) -> Result<String> {
        Ok(render_with_flavor(
            &document.blocks,
            Flavor::Html4,
            Layout::new(options, Placement::Body),
            math_output(options),
            highlighting(options),
            options.extensions.contains(Extension::LiterateHaskell),
            options.section_divs,
        ))
    }

    fn render_meta_inlines(&self, inlines: &[Inline], options: &WriterOptions) -> Result<String> {
        let blocks = vec![Block::Plain(inlines.to_vec())];
        render_meta(blocks, Flavor::Html4, Placement::Inline, options)
    }

    fn render_meta_blocks(&self, blocks: &[Block], options: &WriterOptions) -> Result<String> {
        render_meta(blocks.to_vec(), Flavor::Html4, Placement::Blocks, options)
    }

    fn default_template(&self) -> Option<&'static str> {
        Some(include_str!("templates/default.html4"))
    }

    fn meta_var_style(&self) -> MetaVarStyle {
        MetaVarStyle::Web
    }

    fn numbers_sections_in_body(&self) -> bool {
        true
    }
}

/// The HTML dialect a render targets. They differ in a handful of element and attribute choices;
/// every divergence is keyed off this value.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Flavor {
    #[default]
    Html5,
    Html4,
    /// The dialect of an html5 slide deck: identical to [`Flavor::Html5`] except that internal
    /// links carry the deck's in-page navigation prefix on their fragment targets.
    // Constructed only by the slide writer; absent when its feature is sliced out of the build.
    #[cfg_attr(not(feature = "revealjs"), allow(dead_code))]
    Slides,
    /// The XHTML of an EPUB 3 chapter. Follows [`Flavor::Html5`] but wraps each section in a
    /// `<section>` element (hoisting the heading's identifier onto it), and renders footnotes as
    /// `<aside epub:type="footnote">` collected in an `epub:type="footnotes"` section, with the
    /// reference links carrying `epub:type="noteref"`.
    // Constructed only by the EPUB writer; absent when its feature is sliced out of the build.
    #[cfg_attr(not(feature = "epub"), allow(dead_code))]
    Epub3,
    /// The XHTML 1.1 of an EPUB 2 chapter. Follows [`Flavor::Html4`] for its presentational
    /// element and attribute choices, but drops any attribute XHTML 1.1 does not admit, wraps each
    /// section in `<div class="section">`, and renders footnotes as `<div>` items carrying a
    /// leading back-reference link.
    // Constructed only by the EPUB writer; absent when its feature is sliced out of the build.
    #[cfg_attr(not(feature = "epub"), allow(dead_code))]
    Epub2,
}

impl Flavor {
    /// Whether the dialect follows html5's element and attribute choices (as opposed to the
    /// presentational html4 choices).
    fn is_html5_family(self) -> bool {
        matches!(self, Flavor::Html5 | Flavor::Slides | Flavor::Epub3)
    }
}

/// The fragment-target prefix on an internal link. The slide dialect routes links through the deck's
/// in-page navigation, so its fragments are reached as `#/<id>` rather than `#<id>`.
fn fragment_prefix(flavor: Flavor) -> &'static str {
    match flavor {
        Flavor::Slides => "#/",
        Flavor::Html5 | Flavor::Html4 | Flavor::Epub3 | Flavor::Epub2 => "#",
    }
}

/// Drives html5 block rendering across a slide deck's frames, gathering every frame's footnotes into
/// one accumulator so they can be emitted as a single trailing section. Each method returns an
/// unreflowed fragment carrying the break sentinels; the caller assembles the slide structure around
/// the fragments and then calls [`fill_slides`] once over the whole document.
// Used by the slide writer; unreferenced when its feature is sliced out of the build.
#[cfg_attr(not(feature = "revealjs"), allow(dead_code))]
pub(crate) struct SlideRenderer<'a> {
    state: State<'a>,
}

#[cfg_attr(not(feature = "revealjs"), allow(dead_code))]
impl<'a> SlideRenderer<'a> {
    /// A renderer whose notes take their numbers from `note_order`.
    #[must_use]
    pub(crate) fn new(options: &'a WriterOptions, note_order: NoteOrder) -> Self {
        #[cfg_attr(not(feature = "highlight"), allow(unused_mut))]
        let mut state = State {
            flavor: Flavor::Slides,
            math: math_output(options),
            note_order,
            section_divs: options.section_divs,
            ..State::default()
        };
        #[cfg(feature = "highlight")]
        {
            state.highlighter = highlighting(options);
        }
        Self { state }
    }

    /// The open tag of a slide's `<section>`: the header's `id`, then a `class` whose value is the
    /// given class words followed by the header's own classes, then the header's key/value pairs. A
    /// titleless slide passes an empty `attr`, yielding the class words alone.
    #[must_use]
    pub(crate) fn section_open(attr: &Attr, class_words: &[&str]) -> String {
        let mut classes: Vec<carta_ast::Text> =
            class_words.iter().map(|word| (*word).into()).collect();
        classes.extend(carta_core::sections::without_section_class(attr).cloned());
        let mut tag = String::from("<section");
        render_id_into(&mut tag, &attr.id, Flavor::Slides);
        render_class_into(&mut tag, &classes);
        render_keyvals_into(&mut tag, &attr.attributes, Flavor::Slides);
        tag.push('>');
        tag
    }

    /// The open tag of a division that holds slides, and the name of the element it opens: a
    /// `<section>` (without the section class) for a division classed `section`, else a `<div>`.
    #[must_use]
    pub(crate) fn division_open(attr: &Attr) -> (String, &'static str) {
        let section = attr
            .classes
            .iter()
            .any(|class| class == carta_core::sections::SECTION_CLASS);
        let (tag, attr) = if section {
            let attr = Attr {
                id: attr.id.clone(),
                classes: carta_core::sections::without_section_class(attr)
                    .cloned()
                    .collect(),
                attributes: attr.attributes.clone(),
            };
            ("section", std::borrow::Cow::Owned(attr))
        } else {
            ("div", std::borrow::Cow::Borrowed(attr))
        };
        let mut open = format!("<{tag}");
        render_attr_into(&mut open, &attr, AttrOrder::Standard, Flavor::Slides);
        open.push('>');
        (open, tag)
    }

    /// A slide title rendered as its heading element with the header's classes and key/value pairs
    /// but without its `id` (the `id` belongs to the enclosing `<section>`).
    #[must_use]
    pub(crate) fn title(&mut self, level: i64, attr: &Attr, inlines: &[Inline]) -> String {
        let tag = header_tag(level);
        let titleless = Attr {
            id: carta_ast::Text::default(),
            classes: attr.classes.clone(),
            attributes: attr.attributes.clone(),
        };
        let mut out = format!("<{tag}");
        render_attr_into(&mut out, &titleless, AttrOrder::Header, Flavor::Slides);
        out.push('>');
        self.state.inlines(&mut out, inlines);
        let _ = write!(out, "</{tag}>");
        out
    }

    /// A frame body rendered as an html5 fragment; any footnotes it carries join the accumulator.
    #[must_use]
    pub(crate) fn body(&mut self, blocks: &[Block]) -> String {
        let mut out = String::new();
        if self.state.section_divs {
            self.state.blocks(
                &mut out,
                &carta_core::sections::wrap_sections(blocks.to_vec()),
            );
        } else {
            self.state.blocks(&mut out, blocks);
        }
        out
    }

    /// The numbering for rendering the deck again, or `None` when the numbers given are final.
    #[must_use]
    pub(crate) fn note_plan(&self) -> Option<NoteOrder> {
        self.state.note_order.plan(self.state.footnotes.len())
    }

    /// The accumulated footnotes as a trailing `<section>`, or `None` when no note was rendered.
    #[must_use]
    pub(crate) fn footnote_section(&self) -> Option<String> {
        let mut out = String::new();
        self.state.push_footnote_section(&mut out);
        let trimmed = out.trim_start_matches('\n');
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        }
    }
}

/// Resolve the break sentinels in an assembled slide document, filling inline runs to the fill
/// column, and trim the trailing newlines. Counterpart to the per-frame rendering on
/// [`SlideRenderer`].
// Used by the slide writer; unreferenced when its feature is sliced out of the build.
#[cfg_attr(not(feature = "revealjs"), allow(dead_code))]
#[must_use]
pub(crate) fn fill_slides(assembled: &str, wrap: WrapMode, width: usize) -> String {
    let layout = Layout {
        wrap,
        width,
        placement: Placement::Body,
    };
    let mut filled = restore(reflow(assembled, layout));
    filled.truncate(filled.trim_end_matches('\n').len());
    filled
}

/// Render blocks drawn from a slide deck's metadata or its contents list, laid out under
/// `placement`.
#[cfg(feature = "revealjs")]
pub(crate) fn render_slide_metadata(
    blocks: Vec<Block>,
    placement: Placement,
    options: &WriterOptions,
) -> Result<String> {
    render_meta(blocks, Flavor::Slides, placement, options)
}

/// Render metadata blocks under `flavor` for interpolation into a page template, laid out under
/// `placement`.
fn render_meta(
    blocks: Vec<Block>,
    flavor: Flavor,
    placement: Placement,
    options: &WriterOptions,
) -> Result<String> {
    let document = Document {
        blocks,
        ..Document::default()
    };
    carta_core::budget::scope(&document, || {
        Ok(render_with_flavor(
            &document.blocks,
            flavor,
            Layout::new(options, placement),
            math_output(options),
            highlighting(options),
            options.extensions.contains(Extension::LiterateHaskell),
            false,
        ))
    })
}

/// Render a block sequence to an html5 fragment, including the footnote section for any notes the
/// blocks carry, laid out under `wrap` and filled to `width` columns. The fragment carries no
/// trailing newline.
#[cfg(any(feature = "commonmark", feature = "markdown", feature = "gfm"))]
pub(crate) fn render_fragment(blocks: &[Block], wrap: WrapMode, width: usize) -> String {
    let layout = Layout {
        wrap,
        width,
        placement: Placement::Body,
    };
    render_with_flavor(
        blocks,
        Flavor::Html5,
        layout,
        MathOutput::Plain,
        no_highlighting(),
        false,
        false,
    )
}

/// Render a chapter's blocks to the XHTML body fragment of an EPUB page. `epub3` selects the EPUB 3
/// dialect (sectioning `<section>` elements, `<aside>` footnotes); otherwise the EPUB 2 dialect is
/// used. Lines never wrap, matching a container whose pages are read by software, and the math
/// presentation follows the chosen renderer. The fragment carries no trailing newline.
// Used by the EPUB writer; unreferenced when its feature is sliced out of the build.
#[cfg(feature = "epub")]
pub(crate) fn render_epub_chapter(
    blocks: &[Block],
    epub3: bool,
    options: &WriterOptions,
) -> String {
    let flavor = if epub3 { Flavor::Epub3 } else { Flavor::Epub2 };
    let layout = Layout {
        wrap: WrapMode::None,
        width: FILL_COLUMN,
        placement: Placement::Blocks,
    };
    strip_xml_invalid(render_with_flavor(
        blocks,
        flavor,
        layout,
        math_output(options),
        highlighting(options),
        options.extensions.contains(Extension::LiterateHaskell),
        true,
    ))
}

/// Render an inline sequence to a single line of EPUB XHTML. `epub3` selects the EPUB 3 dialect.
/// Under [`Placement::Body`] (a table-of-contents entry) every breakable space is an ordinary space;
/// under [`Placement::Inline`] (a title-page field) a run of them collapses to one.
// Used by the EPUB writer; unreferenced when its feature is sliced out of the build.
#[cfg(feature = "epub")]
pub(crate) fn render_epub_inlines(inlines: &[Inline], epub3: bool, placement: Placement) -> String {
    let flavor = if epub3 { Flavor::Epub3 } else { Flavor::Epub2 };
    let mut state = State {
        flavor,
        ..State::default()
    };
    let mut out = String::new();
    state.inlines(&mut out, inlines);
    let layout = Layout {
        wrap: WrapMode::None,
        width: FILL_COLUMN,
        placement,
    };
    // Restore controls before reflow so XML-invalid characters drop instead of leaking tags.
    strip_xml_invalid(restore(reflow(&out, layout)))
}

/// The shared predicate for characters XML 1.0 permits; an EPUB page is XML, so the same rule that
/// keeps the emitter well-formed governs what may survive in a chapter's rendered text.
#[cfg(feature = "epub")]
use carta_core::container::xml::is_xml_char;

/// Drop characters XML forbids from an EPUB page's text. An EPUB chapter is XML, so a stray control
/// character in the source (which no escaping can represent) is removed rather than emitted into a
/// document no reading system can parse. Most text is already clean, so the input is returned intact
/// unless it actually carries a forbidden character.
#[cfg(feature = "epub")]
fn strip_xml_invalid(text: String) -> String {
    if text.chars().all(is_xml_char) {
        text
    } else {
        text.chars().filter(|&ch| is_xml_char(ch)).collect()
    }
}

/// The syntax-highlighting catalog carried into a render: the shared tokenizer, or `None` to leave
/// code blocks plain. When the feature is compiled out this collapses to the unit type, so every
/// render entry point keeps one signature.
#[cfg(feature = "highlight")]
pub(crate) type Highlighting = Option<std::sync::Arc<carta_highlight::Highlighter>>;
#[cfg(not(feature = "highlight"))]
pub(crate) type Highlighting = ();

/// The highlighter a render draws from the writer options.
#[cfg(feature = "highlight")]
pub(crate) fn highlighting(options: &WriterOptions) -> Highlighting {
    options.highlight.highlighter.clone()
}
#[cfg(not(feature = "highlight"))]
pub(crate) fn highlighting(_options: &WriterOptions) -> Highlighting {}

/// A render that colorizes nothing, for a fragment embedded in another format's output.
// Called only by the fragment entry point, which a feature slice can compile out.
#[cfg(feature = "highlight")]
#[cfg_attr(
    not(any(feature = "commonmark", feature = "gfm", feature = "markdown")),
    allow(dead_code)
)]
fn no_highlighting() -> Highlighting {
    None
}
#[cfg(not(feature = "highlight"))]
#[cfg_attr(
    not(any(feature = "commonmark", feature = "gfm", feature = "markdown")),
    allow(dead_code)
)]
fn no_highlighting() -> Highlighting {}

fn render_with_flavor(
    blocks: &[Block],
    flavor: Flavor,
    layout: Layout,
    math: MathOutput<'_>,
    highlighting: Highlighting,
    literate_code: bool,
    section_divs: bool,
) -> String {
    let mut state = State {
        flavor,
        math,
        literate_code,
        section_divs,
        ..State::default()
    };
    #[cfg(feature = "highlight")]
    {
        state.highlighter = highlighting;
    }
    #[cfg(not(feature = "highlight"))]
    let () = highlighting;
    // EPUB pages arrive already sectioned by the EPUB writer.
    let blocks = match flavor {
        Flavor::Epub2 | Flavor::Epub3 => std::borrow::Cow::Borrowed(blocks),
        Flavor::Html5 | Flavor::Html4 | Flavor::Slides => {
            let merged = carta_core::sections::merge_heading_divs(blocks);
            if section_divs {
                std::borrow::Cow::Owned(carta_core::sections::wrap_sections(merged.into_owned()))
            } else {
                merged
            }
        }
    };
    let mut out = String::new();
    state.blocks(&mut out, &blocks);
    if let Some(plan) = state.note_order.plan(state.footnotes.len()) {
        state = state.restart(plan);
        out.clear();
        state.blocks(&mut out, &blocks);
    }
    state.push_footnote_section(&mut out);
    let mut filled = restore(reflow(&out, layout));
    filled.truncate(filled.trim_end_matches('\n').len());
    filled
}

/// Where a rendered fragment sits on the page, which decides how its break points are laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Placement {
    /// Document content: break points are breakable spaces only under automatic wrapping, and
    /// otherwise each one is kept.
    Body,
    /// Blocks on lines of their own, such as metadata or an EPUB page: break points are always
    /// breakable spaces.
    Blocks,
    /// Inlines interpolated inside a line: break points are always breakable spaces, and the
    /// fragment's own start and end are not line edges.
    Inline,
}

/// How [`reflow`] lays out a fragment's break points.
#[derive(Debug, Clone, Copy)]
struct Layout {
    wrap: WrapMode,
    /// The fill column under [`WrapMode::Auto`].
    width: usize,
    placement: Placement,
}

impl Layout {
    fn new(options: &WriterOptions, placement: Placement) -> Self {
        Layout {
            wrap: options.wrap,
            width: fill_width(options),
            placement,
        }
    }
}

/// The column an html writer fills to: the requested width, or the default when none is set.
pub(crate) fn fill_width(options: &WriterOptions) -> usize {
    options.columns.unwrap_or(FILL_COLUMN)
}

/// Which math markup an HTML writer emits for the chosen renderer.
fn math_output(options: &WriterOptions) -> MathOutput<'_> {
    match &options.math_method {
        MathMethod::Katex(_) => MathOutput::Raw,
        MathMethod::Mathml => MathOutput::Mathml,
        MathMethod::Plain => MathOutput::Plain,
        MathMethod::MathJax(_) => MathOutput::Delimited,
        MathMethod::Webtex(url) => MathOutput::Webtex(url),
    }
}

/// Sentinel marking a breakable inline space while the document is assembled as a flat string.
/// [`reflow`] later turns each into either a single space or a line break to fill to
/// [`FILL_COLUMN`]. A literal `U+0000` from document content is preserved
/// verbatim, so content can legitimately contain this scalar; [`protect_char`] encodes any such
/// occurrence before reflow and [`restore`] decodes it afterwards, keeping the channel unambiguous.
const BREAK: char = '\u{0}';

/// Escape introducer that protects a literal [`BREAK`] (or a literal introducer) appearing in
/// document content from being mistaken for a writer-inserted break during [`reflow`]. `U+0001` is
/// a control scalar the writer never emits structurally; [`protect_char`] encodes and [`restore`]
/// reverses it.
const ESCAPE: char = '\u{1}';

/// Tag following an [`ESCAPE`] introducer that stands for one content `U+0000`. The pair is removed
/// again by [`restore`]; any printable char distinct from [`ESCAPE`] would serve.
const BREAK_TAG: char = '0';

/// Sentinel marking a soft line break from the source, distinct from the breakable space [`BREAK`].
/// [`reflow`] keeps it as a line break when the document preserves its own breaks and otherwise
/// treats it exactly like [`BREAK`]. As with [`BREAK`], a literal `U+0002` from document content is
/// protected by [`protect_char`] and decoded by [`restore`] so the channel stays unambiguous.
const SOFT: char = '\u{2}';

/// Tag following an [`ESCAPE`] introducer that stands for one content `U+0002`, the counterpart of
/// [`BREAK_TAG`] for the [`SOFT`] sentinel.
const SOFT_TAG: char = '2';

/// Sentinel opening a verbatim region (the `<code>` element of a `<pre>` block) that is copied
/// unchanged and weighs nothing: when [`reflow`] decides whether a break point before it wraps, the
/// region counts as zero columns, its own newlines included, while the text after it up to the next
/// break point or newline still counts. A `<pre>` start tag therefore wraps on its attributes and
/// the closing tags that follow the code, however long the code runs. [`OPAQUE_END`] closes the
/// region; [`reflow`] drops both. As with the other sentinels, a literal `U+0003` from document
/// content is protected by [`protect_char`] and decoded by [`restore`].
const OPAQUE: char = '\u{3}';

/// Tag following an [`ESCAPE`] introducer that stands for one content `U+0003`, the counterpart of
/// [`BREAK_TAG`] for the [`OPAQUE`] sentinel.
const OPAQUE_TAG: char = '3';

/// Sentinel closing an [`OPAQUE`] region.
const OPAQUE_END: char = '\u{4}';

/// Tag following an [`ESCAPE`] introducer that stands for one content `U+0004`, the counterpart of
/// [`BREAK_TAG`] for the [`OPAQUE_END`] sentinel.
const OPAQUE_END_TAG: char = '4';

/// Where an attribute set is being rendered, which selects the field order. Most elements emit
/// `id`, then `class`, then key/value pairs; headers emit `class`, then key/value pairs, then `id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AttrOrder {
    Standard,
    Header,
}

/// How math is rendered in an HTML fragment.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum MathOutput<'a> {
    /// Text and inline HTML, with dollar-delimited TeX when conversion is not possible.
    #[default]
    Plain,
    /// The TeX is wrapped in `\(…\)` (inline) or `\[…\]` (display).
    Delimited,
    /// The span carries the bare TeX with no delimiters.
    Raw,
    /// Structured MathML with a TeX source annotation.
    Mathml,
    /// Images from a TeX rendering service.
    Webtex(&'a str),
}

/// Carries the footnote bodies accumulated while rendering, so notes can be collected inline and
/// emitted as a section at the end of the document.
#[derive(Debug, Default)]
#[allow(clippy::struct_excessive_bools)]
struct State<'a> {
    footnotes: Vec<String>,
    note_order: NoteOrder,
    in_anchor: bool,
    flavor: Flavor,
    math: MathOutput<'a>,
    literate_code: bool,
    /// Sequence number of the code block being rendered, incremented for every code block so a
    /// colorized block that names no identifier can synthesize a stable `cbN` one.
    code_block_id: usize,
    /// The tokenizer for colorizing code blocks, or `None` to leave them plain.
    #[cfg(feature = "highlight")]
    highlighter: Highlighting,
    /// Whether the block being rendered sits inside a block other than a division, where headings
    /// open no sections.
    nested: bool,
    /// Whether every heading's section renders as a section element, marked with its level.
    section_divs: bool,
    /// Whether the slide lists being rendered reveal their items one at a time.
    incremental: bool,
}

impl State<'_> {
    /// A state with the same settings and nothing rendered, whose notes take their numbers from
    /// `note_order`.
    fn restart(self, note_order: NoteOrder) -> Self {
        Self {
            note_order,
            flavor: self.flavor,
            math: self.math,
            literate_code: self.literate_code,
            section_divs: self.section_divs,
            #[cfg(feature = "highlight")]
            highlighter: self.highlighter,
            ..Self::default()
        }
    }
}

/// The element an [`Inline::Span`] class selects in place of a generic `<span>`.
#[derive(Clone, Copy)]
struct SpanElement {
    name: &'static str,
    /// A class the element always carries.
    class: Option<&'static str>,
}

/// The element a span class selects, if any.
fn span_element(class: &str) -> Option<SpanElement> {
    let (name, class) = match class {
        "mark" => ("mark", None),
        "kbd" => ("kbd", None),
        "dfn" => ("dfn", None),
        "abbr" => ("abbr", None),
        "underline" => ("u", None),
        "smallcaps" => ("span", Some("smallcaps")),
        _ => return None,
    };
    Some(SpanElement { name, class })
}

/// Serializing a block or inline tree recurses once per nesting level, so a pathologically deep
/// document could exhaust the thread's stack. Before descending into a nested sequence, the writer
/// checks that at least this much stack headroom remains and grows a fresh segment when it does not,
/// bounding depth by available memory rather than by a single stack segment's size.
const STACK_RED_ZONE: usize = 128 * 1024;
/// Size of each stack segment grown on demand once [`STACK_RED_ZONE`] headroom is unavailable.
const STACK_SEGMENT: usize = 32 * 1024 * 1024;

/// Resolve the break sentinels in an assembled fragment under `layout`.
///
/// Break points ([`BREAK`] or [`SOFT`]) are breakable spaces under [`WrapMode::Auto`] and outside
/// [`Placement::Body`]: a run of them collapses to one, which vanishes at the start or end of a
/// line, becomes a newline when [`WrapMode::Preserve`] keeps a [`SOFT`] of the run, and otherwise
/// is a space. Under [`WrapMode::Auto`] content also fills to the layout's width with a greedy
/// fill: a breakable space becomes a newline when keeping the following chunk on the current line
/// would exceed the fill column, where the chunk is the run of literal text up to the next break
/// point or hard newline, skipping any [`OPAQUE`] region. In body content under the other modes
/// every break point is kept: a [`SOFT`] under [`WrapMode::Preserve`] as a newline, anything else
/// as a space. Hard newlines (block structure) always reset the column.
fn reflow(input: &str, layout: Layout) -> String {
    let Layout {
        wrap,
        width,
        placement,
    } = layout;
    let breakable = matches!(wrap, WrapMode::Auto) || placement != Placement::Body;
    let edges = placement != Placement::Inline;
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut column = 0usize;
    let mut at = 0usize;
    let (mut end, mut chunk) = scan_chunk(input, at);
    loop {
        if end > at {
            out.push_str(input.get(at..end).unwrap_or_default());
            column += chunk;
            at = end;
        }
        let Some(byte) = bytes.get(at).copied() else {
            break;
        };
        if byte == b'\n' {
            out.push('\n');
            column = 0;
            at += 1;
        } else if byte == OPAQUE_BYTE {
            let region_end = opaque_end(bytes, at + 1);
            out.push_str(input.get(at + 1..region_end).unwrap_or_default());
            at = (region_end + 1).min(bytes.len());
        } else if byte == OPAQUE_END_BYTE {
            at += 1;
        } else if !breakable {
            if byte == SOFT_BYTE && matches!(wrap, WrapMode::Preserve) {
                out.push('\n');
                column = 0;
            } else {
                out.push(' ');
                column += 1;
            }
            at += 1;
        } else {
            let run = at;
            at = skip_break_points(bytes, at);
            let line_start = out.ends_with('\n') || (edges && out.is_empty());
            let line_end = bytes.get(at) == Some(&b'\n') || (edges && at >= bytes.len());
            let soft = matches!(wrap, WrapMode::Preserve)
                && bytes
                    .get(run..at)
                    .is_some_and(|points| points.contains(&SOFT_BYTE));
            if !(line_start || line_end) {
                if soft
                    || (matches!(wrap, WrapMode::Auto) && column + 1 + measure(input, at) > width)
                {
                    out.push('\n');
                    column = 0;
                } else {
                    out.push(' ');
                    column += 1;
                }
            }
        }
        (end, chunk) = scan_chunk(input, at);
    }
    out
}

/// [`BREAK`] as the single byte it encodes to, for the byte-wise scans [`reflow`] runs.
const BREAK_BYTE: u8 = BREAK as u8;
/// [`SOFT`] as the single byte it encodes to.
const SOFT_BYTE: u8 = SOFT as u8;
/// [`OPAQUE`] as the single byte it encodes to.
const OPAQUE_BYTE: u8 = OPAQUE as u8;
/// [`OPAQUE_END`] as the single byte it encodes to.
const OPAQUE_END_BYTE: u8 = OPAQUE_END as u8;

/// Index of the [`OPAQUE_END`] closing a region whose content starts at `from`, or the input length
/// when none does.
fn opaque_end(bytes: &[u8], from: usize) -> usize {
    let rest = bytes.get(from..).unwrap_or_default();
    rest.iter()
        .position(|byte| *byte == OPAQUE_END_BYTE)
        .map_or(bytes.len(), |offset| from + offset)
}

/// Display width of the text a break point at `from` weighs: everything up to the next break point
/// or newline, with each [`OPAQUE`] region counting zero columns.
fn measure(input: &str, from: usize) -> usize {
    let bytes = input.as_bytes();
    let mut width = 0;
    let mut at = from;
    loop {
        let (end, chunk) = scan_chunk(input, at);
        width += chunk;
        at = match bytes.get(end).copied() {
            Some(OPAQUE_BYTE) => (opaque_end(bytes, end + 1) + 1).min(bytes.len()),
            Some(OPAQUE_END_BYTE) => end + 1,
            _ => return width,
        };
    }
}

/// Index just past the run of consecutive break points starting at `from`.
fn skip_break_points(bytes: &[u8], from: usize) -> usize {
    let rest = bytes.get(from..).unwrap_or_default();
    let run = rest
        .iter()
        .position(|byte| *byte != BREAK_BYTE && *byte != SOFT_BYTE)
        .unwrap_or(rest.len());
    from + run
}

/// End index and display width of the ordinary-text chunk starting at `from`: the run up to the next
/// break point, [`OPAQUE`] or [`OPAQUE_END`] sentinel, or newline. The sentinels are ASCII, so the byte tests can never land
/// inside a multi-byte sequence.
fn scan_chunk(input: &str, from: usize) -> (usize, usize) {
    let bytes = input.as_bytes();
    let rest = bytes.get(from..).unwrap_or_default();
    let end = rest
        .iter()
        .position(|byte| {
            matches!(
                *byte,
                BREAK_BYTE | SOFT_BYTE | OPAQUE_BYTE | OPAQUE_END_BYTE | b'\n'
            )
        })
        .map_or(bytes.len(), |offset| from + offset);
    (end, display_width(input.get(from..end).unwrap_or_default()))
}

/// Escape `&`, `<`, and `>` to their HTML entities, and additionally `"` when `double_quote` and `'`
/// when `single_quote` is set.
fn escape(text: &str, double_quote: bool, single_quote: bool) -> String {
    let mut out = String::with_capacity(text.len());
    escape_into(&mut out, text, double_quote, single_quote);
    out
}

/// Escape `text` directly into `out`, avoiding the throwaway allocation of [`escape`] on the hot
/// text-run path.
fn escape_into(out: &mut String, text: &str, double_quote: bool, single_quote: bool) {
    let is_trigger = |byte: u8| {
        matches!(byte, b'&' | b'<' | b'>' | 0..=4)
            || (double_quote && byte == b'"')
            || (single_quote && byte == b'\'')
    };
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
        escape_char(ch, double_quote, single_quote, out);
        rest = chars.as_str();
    }
}

/// Escape a single character under the [`escape_into`] policy, appending to `out`.
fn escape_char(ch: char, double_quote: bool, single_quote: bool, out: &mut String) {
    match ch {
        '&' => out.push_str("&amp;"),
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        '"' if double_quote => out.push_str("&quot;"),
        '\'' if single_quote => out.push_str("&#39;"),
        _ => protect_char(ch, out),
    }
}

/// Encode the assembly sentinels so a literal occurrence in document content survives [`reflow`]
/// unchanged instead of being read as a writer-inserted break; [`restore`] reverses this after
/// reflow runs. Any other character is copied verbatim.
fn protect_char(ch: char, out: &mut String) {
    match ch {
        ESCAPE => {
            out.push(ESCAPE);
            out.push(ESCAPE);
        }
        BREAK => {
            out.push(ESCAPE);
            out.push(BREAK_TAG);
        }
        SOFT => {
            out.push(ESCAPE);
            out.push(SOFT_TAG);
        }
        OPAQUE => {
            out.push(ESCAPE);
            out.push(OPAQUE_TAG);
        }
        OPAQUE_END => {
            out.push(ESCAPE);
            out.push(OPAQUE_END_TAG);
        }
        other => out.push(other),
    }
}

/// Protect already-escaped or raw content (raw HTML passthrough) that bypasses [`escape`].
fn protect(text: &str) -> String {
    if !text.contains([ESCAPE, BREAK, SOFT, OPAQUE, OPAQUE_END]) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        protect_char(ch, &mut out);
    }
    out
}

/// Reverse [`protect_char`]: collapse each escape sequence left in the reflowed output back to the
/// literal sentinel it stood for. Writer-inserted breaks are already gone (consumed by [`reflow`]),
/// so every remaining introducer marks protected content.
fn restore(text: String) -> String {
    if !text.contains(ESCAPE) {
        return text;
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch != ESCAPE {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some(ESCAPE) | None => out.push(ESCAPE),
            Some(BREAK_TAG) => out.push(BREAK),
            Some(SOFT_TAG) => out.push(SOFT),
            Some(OPAQUE_TAG) => out.push(OPAQUE),
            Some(OPAQUE_END_TAG) => out.push(OPAQUE_END),
            Some(other) => {
                out.push(ESCAPE);
                out.push(other);
            }
        }
    }
    out
}

/// Escape running text and inline code directly into `out`, leaving both quote characters literal.
fn escape_text_into(out: &mut String, text: &str) {
    const ARROWS: [char; 2] = ['\u{2194}', '\u{21a9}'];
    let mut rest = text;
    // Force text presentation of these arrows, which platforms otherwise draw as emoji.
    while let Some(index) = rest.find(ARROWS) {
        let Some((head, tail)) = rest.split_at_checked(index + '\u{2194}'.len_utf8()) else {
            break;
        };
        escape_into(out, head, false, false);
        out.push('\u{fe0e}');
        rest = tail.strip_prefix('\u{fe0e}').unwrap_or(tail);
    }
    escape_into(out, rest, false, false);
}

/// Escape the text of a `Str` into `out` like [`escape_text_into`], turning each lone space into a
/// breakable [`BREAK`]; a run of two or more spaces stays literal.
fn escape_words_into(out: &mut String, text: &str) {
    let mut rest = text;
    while let Some(index) = rest.find(' ') {
        let (head, tail) = rest.split_at_checked(index).unwrap_or((rest, ""));
        escape_text_into(out, head);
        let after = tail.trim_start_matches(' ');
        let run = tail.len() - after.len();
        if run == 1 {
            out.push(BREAK);
        } else {
            out.push_str(tail.get(..run).unwrap_or_default());
        }
        rest = after;
    }
    escape_text_into(out, rest);
}

/// Escape an attribute value, where both quote characters must be entity-encoded. The same policy
/// applies to a `<pre><code>` block's body.
fn escape_attr(text: &str) -> String {
    escape(text, true, true)
}

/// Escape an attribute value directly into `out`, the [`escape_attr`] policy without the intermediate
/// allocation.
fn escape_attr_into(out: &mut String, text: &str) {
    escape_into(out, text, true, true);
}

/// Escape a URL attribute value (`href`, `src`) into `out`. The html4-family dialects percent-encode
/// whitespace, non-ASCII characters, and the ASCII punctuation an html4 URI attribute may not carry
/// raw, before the attribute escaping; html5 dialects only attribute-escape.
fn escape_url_into(out: &mut String, url: &str, flavor: Flavor) {
    if flavor.is_html5_family() || !url.bytes().any(needs_percent_encoding) {
        escape_attr_into(out, url);
        return;
    }
    let mut encoded = String::with_capacity(url.len());
    for byte in url.bytes() {
        if needs_percent_encoding(byte) {
            let _ = write!(encoded, "%{byte:02X}");
        } else {
            encoded.push(char::from(byte));
        }
    }
    escape_attr_into(out, &encoded);
}

/// Whether a URL byte is percent-encoded in an html4-family URI attribute: every byte of a non-ASCII
/// character, ASCII whitespace, the grave accent, and `"<>[]^{|}`.
fn needs_percent_encoding(byte: u8) -> bool {
    !byte.is_ascii()
        || matches!(
            byte,
            b' ' | b'\t'
                | b'\n'
                | 0x0B
                | 0x0C
                | b'\r'
                | b'"'
                | b'<'
                | b'>'
                | b'['
                | b']'
                | b'^'
                | b'`'
                | b'{'
                | b'|'
                | b'}'
        )
}

/// Escape a math span's body and turn its spaces into break points, so a long formula wraps at the
/// fill column the way running text does rather than overflowing the line. With `quotes` set, both
/// quote characters are entity-encoded too, as the formula a script-based math renderer reads back;
/// the dollar-delimited fallback for TeX that cannot be converted leaves them literal.
fn fill_math(text: &str, quotes: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch == ' ' {
            out.push(BREAK);
        } else {
            escape_char(ch, quotes, quotes, &mut out);
        }
    }
    out
}

fn webtex_image(url: &str, text: &str, kind: &carta_ast::MathType) -> String {
    let (class, prefix) = match kind {
        carta_ast::MathType::InlineMath => ("inline", "\\textstyle "),
        carta_ast::MathType::DisplayMath => ("display", "\\displaystyle "),
    };
    let text = text.trim();
    let mut target = escape_attr(url);
    for byte in prefix.bytes().chain(text.bytes()) {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            target.push(char::from(byte));
        } else {
            let _ = write!(target, "%{byte:02X}");
        }
    }
    let text = escape_attr(text);
    format!(
        "<img{BREAK}style=\"vertical-align:middle\"{BREAK}src=\"{target}\"{BREAK}alt=\"{text}\"{BREAK}title=\"{text}\"{BREAK}class=\"math {class}\" />"
    )
}

#[cfg(test)]
mod tests;
