#![cfg_attr(docsrs, feature(doc_cfg))]
#![warn(missing_docs)]
// A document reaches the host only through `carta_core::HostAccess`.
#![warn(clippy::disallowed_methods)]
//! Conversion traits, options, and errors shared by readers and writers.

use std::fmt;
use std::io;
use std::sync::Arc;

use carta_ast::{Block, Document, Inline};

pub mod budget;
#[cfg(any(feature = "container", feature = "xml"))]
#[cfg_attr(docsrs, doc(cfg(any(feature = "container", feature = "xml"))))]
pub mod container;
pub mod extensions;
mod host;
pub mod media;
pub mod sections;
pub mod stack;
#[cfg(feature = "template")]
#[cfg_attr(docsrs, doc(cfg(feature = "template")))]
pub mod template;
pub mod walk;
mod wide_breaks;
pub mod width;

pub use extensions::{Extension, Extensions, presets};
pub use host::{Fetcher, HostAccess};
pub use media::{MediaBag, MediaItem};
pub use stack::{DEEP_STACK, DeepStack, on_deep_stack, with_stack};
pub use wide_breaks::{drop_document_wide_breaks, drop_metadata_wide_breaks};

/// The error type returned across the conversion pipeline.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// JSON input or output could not be (de)serialized.
    #[cfg(feature = "serde")]
    #[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    /// An I/O operation failed.
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    /// Input handed to a text reader was not valid UTF-8.
    #[error("input is not valid UTF-8: {0}")]
    InvalidUtf8(#[from] std::str::Utf8Error),
    /// A text-only API was asked for a format whose output is binary; use the byte-capable API.
    #[error("format '{0}' converts binary data; use the byte-capable API (convert)")]
    BinaryFormat(String),
    /// The named format is not recognized.
    #[error("unsupported format: {0}")]
    UnsupportedFormat(String),
    /// The named format is recognized but not compiled into this build.
    #[error("format '{0}' is recognized but not enabled in this build")]
    FormatNotEnabled(String),
    /// A `+`/`-` toggle named an extension that is not modeled.
    #[error("unknown extension: {0}")]
    UnknownExtension(String),
    /// A modeled extension does not apply to the given format.
    #[error(
        "The extension '{extension}' is not supported for {format}.\nUse --list-extensions={format} to list supported extensions."
    )]
    UnsupportedExtension {
        /// The extension the format does not support.
        extension: String,
        /// The format that does not support the extension.
        format: String,
    },
    /// Document metadata could not be parsed.
    #[error("invalid document metadata: {0}")]
    InvalidMetadata(String),
    /// A standalone template failed to parse or render.
    #[error("template error: {0}")]
    Template(String),
    /// The document holds content the target format cannot represent.
    #[error("cannot represent this content in the target format: {0}")]
    Unrepresentable(String),
    /// Rendering the document would produce output out of all proportion to its size, which only
    /// nesting a self-multiplying construct (a table inside a table cell) can cause.
    #[error("rendering this document would produce output far larger than the document itself")]
    OutputTooLarge,
    /// Building or reading a container archive failed.
    #[error("container error: {0}")]
    Container(String),
    /// The selected PDF compiler is not installed or is absent from PATH.
    #[error("PDF engine '{0}' was not found; install it to generate PDF")]
    PdfEngineNotFound(String),
    /// An external PDF engine failed to produce a document.
    #[error("PDF error: {0}")]
    Pdf(String),
    /// A document filter failed to run or returned an unusable result.
    #[error("filter error: {0}")]
    Filter(String),
    /// A syntax-highlighting style or definition could not be resolved.
    #[cfg(feature = "highlight")]
    #[cfg_attr(docsrs, doc(cfg(feature = "highlight")))]
    #[error("syntax highlighting error: {0}")]
    Highlight(String),
}

#[cfg(feature = "template")]
impl From<template::TemplateError> for Error {
    fn from(error: template::TemplateError) -> Self {
        Error::Template(error.to_string())
    }
}

/// A `Result` whose error is [`Error`].
pub type Result<T> = std::result::Result<T, Error>;

/// Options controlling a [`Reader`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ReaderOptions {
    /// Format extensions to enable. Strict-CommonMark readers ignore this (the empty preset).
    pub extensions: Extensions,
    /// Column grid a tab advances to in the formats that expand tabs. Zero leaves tabs as written.
    pub tab_stop: usize,
    /// Source line width used to express table column widths as fractions.
    pub columns: usize,
    /// When set, an open paragraph is greedy: a following line that would otherwise open a block (a
    /// blockquote, heading, list, thematic break, fenced div, or footnote definition) is folded
    /// into the paragraph as a lazy continuation instead. Only a blank line, a fenced code block, or
    /// an HTML block ends the paragraph. Unset, every such line interrupts the paragraph.
    pub greedy_paragraphs: bool,
    /// The directory the input was named under, as written. A format whose sources refer to
    /// companion files (included sources, imported modules, image paths) resolves them against it;
    /// unset, such references are left exactly as written.
    pub source_dir: Option<std::path::PathBuf>,
    /// Directories for concatenated text sources, keyed by their starting UTF-8 byte offsets.
    /// Each entry applies until the next offset. An empty path selects the working directory.
    /// Readers that resolve companion files use these entries instead of `source_dir`.
    pub source_dirs: std::collections::BTreeMap<usize, std::path::PathBuf>,
    /// Source filenames keyed by starting UTF-8 byte offset. Readers use these names to identify
    /// recursive includes. Standard input has no entry.
    pub source_paths: std::collections::BTreeMap<usize, std::path::PathBuf>,
    /// Directories searched, in order, for a file the input names that is not found beside the
    /// source: a data file, or in some formats an included source. Empty searches the working
    /// directory.
    pub resource_path: Vec<std::path::PathBuf>,
    /// What the files and URLs named by the input may reach on the host.
    pub host: HostAccess,
}

impl Default for ReaderOptions {
    fn default() -> Self {
        Self {
            extensions: Extensions::default(),
            tab_stop: 4,
            columns: 72,
            greedy_paragraphs: false,
            source_dir: None,
            source_dirs: std::collections::BTreeMap::new(),
            source_paths: std::collections::BTreeMap::new(),
            resource_path: Vec::new(),
            host: HostAccess::default(),
        }
    }
}

/// The part of a reader's input that one source file supplied.
#[derive(Debug, Clone, Copy)]
pub struct SourceFile<'a> {
    /// The text the file supplied.
    pub text: &'a str,
    /// The directory the file was named under. An empty path is the working directory.
    pub directory: Option<&'a std::path::Path>,
    /// The file's name. Standard input has none.
    pub path: Option<&'a std::path::Path>,
}

impl ReaderOptions {
    /// Splits `input` into the parts its source files supplied, in order. Input from one source,
    /// or with offsets that do not fit it, is a single part.
    #[must_use]
    pub fn source_files<'a>(&'a self, input: &'a str) -> Vec<SourceFile<'a>> {
        let path = |start| {
            self.source_paths
                .get(start)
                .map(std::path::PathBuf::as_path)
        };
        let directory = self.source_dirs.get(&0).or(self.source_dir.as_ref());
        let whole = SourceFile {
            text: input,
            directory: directory.map(std::path::PathBuf::as_path),
            path: self.source_paths.keys().next().and_then(path),
        };
        if self.source_dirs.len() < 2 || !self.source_dirs.contains_key(&0) {
            return vec![whole];
        }
        let mut files = Vec::new();
        let mut starts = self.source_dirs.iter().peekable();
        while let Some((start, directory)) = starts.next() {
            let end = starts.peek().map_or(input.len(), |&(&end, _)| end);
            let Some(text) = input.get(*start..end) else {
                return vec![whole];
            };
            files.push(SourceFile {
                text,
                directory: Some(directory),
                path: path(start),
            });
        }
        files
    }
}

/// How math is presented by the HTML family of formats.
/// Plain output uses text and inline HTML; script renderers retain TeX.
/// MathML embeds structured math without a script loader.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum MathMethod {
    /// Render math as text and inline HTML, retaining unsupported TeX with dollar delimiters.
    /// The default.
    #[default]
    Plain,
    /// MathJax, loaded from the given script URL. The markup keeps the `\(…\)` / `\[…\]` delimiters.
    MathJax(String),
    /// KaTeX, loaded from the given asset base URL (the directory holding `katex.min.js` and its
    /// stylesheet). The span carries bare TeX without delimiters.
    Katex(String),
    /// Presentation MathML with a TeX source annotation.
    Mathml,
    /// Images from the given service URL, followed by percent-encoded TeX.
    Webtex(String),
}

/// How a writer supplies a table of contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TocStyle {
    /// The contents are rendered as a nested list and placed in the `toc` template variable. The
    /// default.
    #[default]
    List,
    /// The format assembles its own contents from a directive in its template, so only a boolean
    /// `toc` flag is exposed and no list is generated.
    Native,
}

/// The division a format with a named sectioning hierarchy gives the document's top heading level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TopLevelDivision {
    /// The format's own choice, a section wherever the choice is offered.
    #[default]
    Default,
    /// Top-level headings open sections.
    Section,
    /// Top-level headings open chapters, the level below them sections.
    Chapter,
    /// Top-level headings open parts, then chapters, then sections.
    Part,
}

impl TopLevelDivision {
    /// The division names the outermost heading levels take, shallowest first. A level past the end
    /// of the list opens a section.
    #[must_use]
    pub fn outer_divisions(self) -> &'static [&'static str] {
        match self {
            Self::Default | Self::Section => &[],
            Self::Chapter => &["chapter"],
            Self::Part => &["part", "chapter"],
        }
    }
}

/// Opens a line that a template must leave at column zero, however far the slot the value lands in
/// is indented. A writer marks the lines of a construct whose own layout is its content (verbatim
/// text, say) and the template rendering strips the mark along with the indentation before it.
/// Document text cannot carry the character: escaping drops it in every format that marks lines.
pub const FLUSH_LINE: char = '\u{0}';

/// A metadata string as inline text: its words as [`Inline::Str`], each run of spaces, tabs, and line
/// breaks between them as one [`Inline::Space`], or [`Inline::SoftBreak`] when the run breaks a line.
#[must_use]
pub fn meta_string_inlines(text: &str) -> Vec<Inline> {
    let mut inlines = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let gap = rest.len() - rest.trim_start_matches(is_word_gap).len();
        if gap > 0 {
            let (run, after) = rest.split_at(gap);
            inlines.push(if run.contains(['\n', '\r']) {
                Inline::SoftBreak
            } else {
                Inline::Space
            });
            rest = after;
        }
        let word = rest.find(is_word_gap).unwrap_or(rest.len());
        let (word, after) = rest.split_at(word);
        if !word.is_empty() {
            inlines.push(Inline::Str(word.into()));
        }
        rest = after;
    }
    inlines
}

fn is_word_gap(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r')
}

/// How a body meets the template text around it: the blank lines it opens with before its first
/// line, which a template shows only between text (such a blank line separates text before it
/// from text after it, swallowing the template's line ends in between, and only ends the current
/// line when nothing follows), and how its last line ends. The default opens at the first line
/// and ends in a blank line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BodyOpening {
    /// Whether blocks rendering nothing open the body, their blank line taking the place of one
    /// line end that the template text before the body ends with.
    pub gap: bool,
    /// How many empty lines follow the gap before the body's first line. Each shows the blank
    /// line pending before it, then leaves one pending after it.
    pub empty_lines: usize,
    /// The marks (a quote's `>`, say) of a blank line the first block opens with, when no gap or
    /// empty line comes first. It shows only after text, and only where no blank line is.
    pub marked_line: Option<String>,
    /// Line ends of the body's own that open it wherever it starts, before the blank line that
    /// separates them from its text.
    pub hard_lines: usize,
    /// How the body's last line ends.
    pub ending: BodyEnding,
}

/// How the last line of a body meets the template text after it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BodyEnding {
    /// A blank line, which the template's line ends after the body merge into and which the end
    /// of the document drops.
    #[default]
    Blank,
    /// The body's own line end: every template line end after it shows.
    Line,
    /// A blank line that merges like [`BodyEnding::Blank`] but stays at the end of the document.
    Soft,
    /// Only the end of a line holding text, and no blank line.
    Break,
}

/// How a text writer lays out the lines of a paragraph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WrapMode {
    /// Reflow inline content, breaking lines to keep them within the fill column. A soft line break
    /// in the source is just inter-word space and is re-flowed like any other.
    #[default]
    Auto,
    /// Never break a paragraph: each one is a single line, with soft breaks rendered as spaces. Lines
    /// run as long as their content (only an explicit hard break starts a new line).
    None,
    /// Keep the source's own line breaks: a soft break stays a line break and content is not
    /// reflowed, but lines are not wrapped to a column either.
    Preserve,
}

/// Options for the EPUB container writer. Ignored by every other writer. The default is an empty
/// book: no cover, no embedded fonts, the built-in stylesheet only, and chapters split at the top
/// heading level.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct EpubOptions {
    /// A cover image as `(file name, bytes)`. Produces a dedicated cover page and marks the image
    /// as the publication cover.
    pub cover_image: Option<(String, Vec<u8>)>,

    /// Fonts to embed verbatim, each as `(file name, bytes)`. A stylesheet refers to them by name.
    pub fonts: Vec<(String, Vec<u8>)>,

    /// User stylesheet contents, linked from every page. When any are given they replace the
    /// built-in stylesheet entirely; several are linked in order. Empty leaves the built-in in place.
    pub stylesheets: Vec<String>,

    /// A Dublin Core metadata fragment (bare `<dc:*>` elements) merged into the package metadata.
    pub metadata_xml: Option<String>,

    /// The container directory holding all publication content. `None` uses the conventional
    /// `EPUB`; an empty string places the content at the archive root.
    pub subdirectory: Option<String>,

    /// The heading level at which the book is split into separate chapter files. `None` splits at
    /// the top level, so each level-one heading starts a new file.
    pub split_level: Option<usize>,

    /// Seconds since the Unix epoch fixing the publication's modification timestamp. `None` uses a
    /// fixed epoch so output stays byte-reproducible.
    pub source_date_epoch: Option<i64>,

    /// The process locale (the `LANG` environment variable) whose language tag stands in when the
    /// document names no `lang`. `None` falls back to `en-US`, keeping output independent of the
    /// environment.
    pub locale: Option<String>,
}

/// Options for the DOCX container writer. Ignored by every other writer. The default produces a
/// self-contained document from the built-in template, with reproducible property timestamps and a
/// language tag drawn from the document or the environment.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct DocxOptions {
    /// A reference document, as raw `.docx` bytes, whose styling parts and document template are
    /// reused while the converted content replaces its body. `None` uses the built-in template.
    pub reference_doc: Option<Vec<u8>>,

    /// Seconds since the Unix epoch fixing the document's property timestamps. `None` uses a fixed
    /// epoch so output stays byte-reproducible.
    pub source_date_epoch: Option<i64>,

    /// The process locale (the `LANG` environment variable) whose language tag stands in when the
    /// document names no `lang`. `None` falls back to `en-US`, keeping output independent of the
    /// environment.
    pub locale: Option<String>,
}

/// Syntax-highlighting configuration for the writers that colorize code blocks (the HTML family,
/// LaTeX, man, DOCX, and ODT). The default leaves code blocks unhighlighted.
#[cfg(feature = "highlight")]
#[cfg_attr(docsrs, doc(cfg(feature = "highlight")))]
#[derive(Debug, Clone, Default)]
pub struct HighlightOptions {
    /// Disable a target format's built-in code highlighting.
    pub disable_native: bool,

    /// The tokenizer catalog. `None` leaves code blocks plain, with no color spans or line-number
    /// scaffolding.
    pub highlighter: Option<std::sync::Arc<carta_highlight::Highlighter>>,

    /// The active color theme, used to style tokens and build standalone stylesheets.
    /// `None` when highlighting is off.
    pub theme: Option<carta_highlight::Theme>,

    /// Present code blocks in the target format's own listing construct rather than colorizing them.
    /// No tokenizer runs; a format that offers a dedicated listing environment (LaTeX's `lstlisting`)
    /// uses it, while formats whose plain form already carries the language class (the HTML family,
    /// DOCX) render code exactly as they do with highlighting off. Ignored when a `highlighter` is set.
    pub idiomatic: bool,
}

/// The position rendered text occupies in the layout that receives it: the column its first line
/// starts at, and the indent its continuation lines carry. A writer that reflows to a fill column
/// subtracts these so the text fits the place it lands in rather than the left margin.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Slot {
    /// Columns already consumed on the line the text opens on.
    pub column: usize,
    /// Columns prefixed to each line the text continues onto.
    pub indent: usize,
}

/// External PDF engine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PdfEngine {
    // TODO: Default to LaTeX once its PDF engine is implemented.
    /// Compile Typst source with the `typst` executable on PATH.
    #[default]
    Typst,
}

/// Options for external PDF compilation.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct PdfOptions {
    /// External compiler to run.
    pub engine: PdfEngine,
    /// Additional compiler arguments, each passed without shell expansion.
    pub engine_options: Vec<String>,
    /// Image search directories, followed by the working directory.
    pub resource_path: Vec<std::path::PathBuf>,
}

/// Options controlling a [`Writer`].
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct WriterOptions {
    /// Format extensions to enable.
    pub extensions: Extensions,

    /// The embedded resources the document references by name but does not carry inline. A writer
    /// that re-embeds resource bytes (a notebook re-encoding its image outputs) reads them from
    /// here; most writers ignore it. Shared cheaply, so cloning the options does not copy the bytes.
    pub media: Arc<MediaBag>,

    /// Options for the EPUB container writer; ignored by every other writer. Shared cheaply, so
    /// cloning the options does not copy the embedded cover, font, or stylesheet bytes.
    pub epub: Arc<EpubOptions>,

    /// Options for the DOCX container writer; ignored by every other writer.
    pub docx: DocxOptions,

    /// Options for external PDF compilation; ignored by other writers.
    pub pdf: PdfOptions,

    /// What the files and URLs named by the document may reach on the host.
    pub host: HostAccess,

    /// How paragraphs are laid out: reflowed to the fill column, never wrapped, or with the source's
    /// own line breaks preserved.
    pub wrap: WrapMode,

    /// The fill column a wrapping writer reflows to under [`WrapMode::Auto`]. `None` uses the
    /// writer's built-in default width.
    pub columns: Option<usize>,

    /// The spaces per tab stop that the markdown-family and plain writers indent with: the field
    /// of an ordered-list marker, an indented code block, and the text of a note. `None` uses 4.
    pub tab_stop: Option<usize>,

    /// Where the rendered text lands in the wrapping template, so a writer that reflows to the fill
    /// column can lay it out for the position it will occupy. Set for the body and for each metadata
    /// value a standalone render interpolates; the default sits the text at the left margin.
    pub slot: Slot,

    /// Splice a hierarchical section number into each heading. A format that numbers headings with a
    /// typesetting counter applies it through its template instead (see
    /// [`Writer::numbers_sections_natively`]).
    pub number_sections: bool,

    /// Starting values of the section counters, one per heading level from level 1.
    /// Only a format that splices section numbers into its body reads them (see
    /// [`Writer::numbers_sections_in_body`]). Empty starts every counter at zero.
    pub number_offset: Vec<i64>,

    /// The division the document's top heading level opens in a format whose sectioning hierarchy
    /// is named. Ignored by a format whose sections are anonymous.
    pub top_level_division: TopLevelDivision,

    /// Wrap each heading and the blocks under it in a section element, in a format with one (the
    /// HTML family). Ignored by other formats.
    pub section_divs: bool,

    /// Emit a table of contents in a standalone document.
    pub toc: bool,

    /// The deepest heading level the table of contents includes. `None` uses the conventional depth
    /// of three.
    pub toc_depth: Option<usize>,

    /// How math is presented by a format offering a choice of renderers (the HTML family).
    pub math_method: MathMethod,

    /// Syntax-highlighting configuration for code blocks; the default leaves code unhighlighted.
    #[cfg(feature = "highlight")]
    #[cfg_attr(docsrs, doc(cfg(feature = "highlight")))]
    pub highlight: HighlightOptions,

    /// Emit a complete document by wrapping the rendered body in the target format's template,
    /// rather than a bare fragment.
    #[cfg(feature = "template")]
    #[cfg_attr(docsrs, doc(cfg(feature = "template")))]
    pub standalone: bool,

    /// Template source overriding the format's built-in default. Its presence implies standalone
    /// output. Shared cheaply, so cloning the options does not copy the source text.
    #[cfg(feature = "template")]
    #[cfg_attr(docsrs, doc(cfg(feature = "template")))]
    pub template: Option<Arc<str>>,

    /// Directory used to resolve template partials (`$name()$`).
    #[cfg(feature = "template")]
    #[cfg_attr(docsrs, doc(cfg(feature = "template")))]
    pub template_dir: Option<std::path::PathBuf>,

    /// A shared directory of partials (`$name()$`) consulted when a partial is not found beside the
    /// including template: the data directory's `templates/`. `None` when no data directory applies.
    #[cfg(feature = "template")]
    #[cfg_attr(docsrs, doc(cfg(feature = "template")))]
    pub template_datadir: Option<std::path::PathBuf>,

    /// Extension a partial (`$name()$`) inherits from the including template: the `--template`
    /// file's own extension, so the same partial name resolves to the same kind of file whatever
    /// the output format. An empty string means the template file had no extension (the partial is
    /// looked up bare). Absent for a built-in default, where the format name is used instead.
    #[cfg(feature = "template")]
    #[cfg_attr(docsrs, doc(cfg(feature = "template")))]
    pub template_ext: Option<String>,

    /// Raw template variables, in order; a repeated key accumulates into a list. Inserted verbatim
    /// (unescaped) at the highest precedence when building the template context.
    #[cfg(feature = "template")]
    #[cfg_attr(docsrs, doc(cfg(feature = "template")))]
    pub variables: Vec<(String, String)>,

    /// Structured template values, applied after the raw string variables.
    #[cfg(feature = "template")]
    #[cfg_attr(docsrs, doc(cfg(feature = "template")))]
    pub variable_values: std::collections::BTreeMap<String, template::Value>,

    /// Metadata layered *above* the document's own (the `-M` layer): each key replaces the reader's
    /// value for that key when the context is built.
    #[cfg(feature = "template")]
    #[cfg_attr(docsrs, doc(cfg(feature = "template")))]
    pub metadata: std::collections::BTreeMap<String, carta_ast::MetaValue>,

    /// Metadata layered *below* the document's own (the metadata-file layer): supplies defaults the
    /// reader's values and `-M` override.
    #[cfg(feature = "template")]
    #[cfg_attr(docsrs, doc(cfg(feature = "template")))]
    pub metadata_defaults: std::collections::BTreeMap<String, carta_ast::MetaValue>,

    /// The source name a standalone document falls back to when no `title` metadata is present: an
    /// input file's stem, or `-` for standard input. `None` outside the command line, where there is
    /// no source name and the fallback is empty. Consumed by the HTML family (for its `pagetitle`)
    /// and by the container writer (for the navigation document's title).
    #[cfg(any(feature = "template", feature = "container"))]
    #[cfg_attr(docsrs, doc(cfg(any(feature = "template", feature = "container"))))]
    pub source_name: Option<String>,
}

/// Parses input text in some source format into the document model.
pub trait Reader {
    /// Parses `input` text into a document.
    ///
    /// # Errors
    /// Propagates any error from parsing the input.
    fn read(&self, input: &str, options: &ReaderOptions) -> Result<Document>;

    /// Reads `input` into a document together with the embedded resources it references. The default
    /// carries no resources; a container format (a notebook with image outputs) overrides this to
    /// decode those bytes into the returned [`MediaBag`], and implements [`read`](Reader::read) by
    /// discarding the bag.
    ///
    /// # Errors
    /// Propagates any error from parsing the input.
    fn read_media(&self, input: &str, options: &ReaderOptions) -> Result<(Document, MediaBag)> {
        Ok((self.read(input, options)?, MediaBag::new()))
    }
}

/// Which plain-text identity variables a writer's standalone template draws on. The document's
/// title, authors, and date are exposed as markup-free, target-escaped text for places that cannot
/// carry markup (a web document head or a PDF document's properties). See [`Writer::meta_var_style`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MetaVarStyle {
    /// The format exposes none of these variables.
    #[default]
    None,
    /// A web document head: `pagetitle` (the title, falling back to the source name), `date-meta`
    /// (the date), and `author-meta` (the authors, one list entry each).
    Web,
    /// A PDF document's properties: `title-meta` (the title) and `author-meta` (the authors joined
    /// into one string with `; `).
    Pdf,
}

/// Renders the document model into some target format's text.
///
/// The returned string carries no trailing newline; the CLI appends exactly one.
pub trait Writer {
    /// Renders `document` into this format's text under an output ceiling proportional to the
    /// document's own size, so a self-multiplying construct cannot exhaust memory. Implemented by
    /// [`render_document`](Writer::render_document).
    ///
    /// # Errors
    /// Propagates any error from rendering the document, or [`Error::OutputTooLarge`] when the
    /// rendering passes the ceiling.
    fn write(&self, document: &Document, options: &WriterOptions) -> Result<String> {
        budget::scope(document, || self.render_document(document, options))
    }

    /// Renders `document` into this format's text.
    ///
    /// # Errors
    /// Propagates any error from rendering the document.
    fn render_document(&self, document: &Document, options: &WriterOptions) -> Result<String>;

    /// Renders `document` as the body of a standalone document: the text [`Writer::write`] gives,
    /// with the blank lines it opens with. The default opens at the first line.
    ///
    /// # Errors
    /// As [`Writer::write`].
    fn write_body(
        &self,
        document: &Document,
        options: &WriterOptions,
    ) -> Result<(String, BodyOpening)> {
        Ok((self.write(document, options)?, BodyOpening::default()))
    }

    /// Render an inline sequence in this format, for interpolating inline metadata (a `title`, an
    /// `author`) into a template variable. Wrapping the inlines in a [`Block::Plain`] yields them
    /// with no paragraph chrome across formats; a writer whose `Plain` diverges overrides this.
    ///
    /// # Errors
    /// Propagates any error from [`Writer::write`].
    fn render_meta_inlines(&self, inlines: &[Inline], options: &WriterOptions) -> Result<String> {
        let document = Document {
            blocks: vec![Block::Plain(inlines.to_vec())],
            ..Document::default()
        };
        Ok(self
            .write(&document, options)?
            .trim_end_matches('\n')
            .to_string())
    }

    /// Render a block sequence in this format, for interpolating block metadata (an `abstract`
    /// authored as Markdown blocks) into a template variable.
    ///
    /// # Errors
    /// Propagates any error from [`Writer::write`].
    fn render_meta_blocks(&self, blocks: &[Block], options: &WriterOptions) -> Result<String> {
        let document = Document {
            blocks: blocks.to_vec(),
            ..Document::default()
        };
        Ok(self
            .write(&document, options)?
            .trim_end_matches('\n')
            .to_string())
    }

    /// Renders a block sequence for a metadata value as [`Writer::render_meta_blocks`] does, with
    /// how its last line meets the template text after it: [`BodyEnding::Line`] for a value ending
    /// in a line end of its own, else [`BodyEnding::Blank`] (the default).
    ///
    /// # Errors
    /// As [`Writer::render_meta_blocks`].
    fn render_meta_blocks_ending(
        &self,
        blocks: &[Block],
        options: &WriterOptions,
    ) -> Result<(String, BodyEnding)> {
        Ok((self.render_meta_blocks(blocks, options)?, BodyEnding::Blank))
    }

    /// Renders a generated list-style table of contents.
    ///
    /// # Errors
    /// Propagates any error from rendering the contents.
    fn render_toc(&self, block: &Block, options: &WriterOptions) -> Result<String> {
        self.render_meta_blocks(std::slice::from_ref(block), options)
    }

    /// This format's own standalone template, or `None` when standalone output is identical to the
    /// fragment (no wrapping document exists for the format).
    fn default_template(&self) -> Option<&'static str> {
        None
    }

    /// A standalone document this format assembles structurally, embedding the metadata and block
    /// list in one value rather than wrapping a text body in a template; the data form is the
    /// canonical example. Returned in place of template rendering. `None` (the default) when the
    /// format wraps its body with a text template instead.
    ///
    /// # Errors
    /// Propagates any error from rendering the document.
    fn standalone_document(
        &self,
        document: &Document,
        options: &WriterOptions,
    ) -> Result<Option<String>> {
        let _ = (document, options);
        Ok(None)
    }

    /// Which plain-text identity variables this writer's standalone template draws on: the title,
    /// authors, and date as markup-free text. The default is [`MetaVarStyle::None`]; an HTML-family
    /// writer returns [`MetaVarStyle::Web`] and a LaTeX-family writer [`MetaVarStyle::Pdf`].
    fn meta_var_style(&self) -> MetaVarStyle {
        MetaVarStyle::None
    }

    /// Whether block-shaped metadata is flattened to its inline content when built into the template
    /// context. A writer that places title, author, and date into single-line header fields (a man
    /// page's `.TH` line cannot carry paragraph structure) sets this so a lone-paragraph value
    /// contributes its inline text and any other block shape contributes nothing. The default `false`
    /// renders block metadata as blocks.
    fn flatten_block_metadata(&self) -> bool {
        false
    }

    /// Whether block metadata rendering nothing still stands for a blank line, a value that is
    /// set. The default `false` leaves such metadata empty and unset.
    fn keeps_blank_meta_blocks(&self) -> bool {
        false
    }

    /// Renders format-specific author values, or keeps ordinary metadata rendering with `None`.
    #[cfg(feature = "template")]
    fn render_authors(
        &self,
        _authors: &carta_ast::MetaValue,
        _options: &WriterOptions,
    ) -> Result<Option<template::Value>> {
        Ok(None)
    }

    /// A title presentation the template language cannot express from individual variables: an
    /// underlined title for reStructuredText, say, whose rule length depends on the rendered title
    /// width. Exposed to the template as the `titleblock` variable. `None` (the default) when the
    /// format builds its title presentation from individual variables instead.
    ///
    /// # Errors
    /// Propagates any error from rendering the metadata.
    fn title_block(&self, document: &Document, options: &WriterOptions) -> Result<Option<String>> {
        let _ = (document, options);
        Ok(None)
    }

    /// The boolean template variables that `document` turns on in this format's standalone context,
    /// such as a flag for a preamble only some content needs. Each named variable is set to true
    /// before user variables apply. The default turns on none.
    fn template_flags(&self, document: &Document) -> Vec<&'static str> {
        let _ = document;
        Vec::new()
    }

    /// Whether this writer lays the document out as newline-terminated lines, so a non-empty `body`
    /// template variable ends with a newline. Writers that build their markup as one string ending
    /// at its final glyph (HTML, LaTeX, and the like) leave the default `false`.
    fn body_ends_with_newline(&self) -> bool {
        false
    }

    /// How this writer supplies a table of contents. The default renders a nested list into the
    /// `toc` variable; a format whose template assembles its own contents from a directive overrides
    /// to [`TocStyle::Native`].
    fn toc_style(&self) -> TocStyle {
        TocStyle::List
    }

    /// Whether a list-style table of contents attaches a back-reference anchor (an `id` on each
    /// entry's link) so the entries can be linked to. The default includes them; a format that
    /// cannot represent an inline identifier (so an attributed link would degrade to raw markup)
    /// overrides to `false`. Honored only when [`toc_style`](Writer::toc_style) is [`TocStyle::List`].
    fn toc_link_anchors(&self) -> bool {
        true
    }

    /// Whether this format numbers sections with its own typesetting counter rather than carrying the
    /// number in the heading text. The default splices a `header-section-number` span into each
    /// heading; a format with a native counter (the typesetting formats) overrides to `true` and is
    /// driven by a `numbersections` template flag instead.
    fn numbers_sections_natively(&self) -> bool {
        false
    }

    /// Whether this writer carries section numbers in the heading text, so the number is spliced into
    /// each heading before rendering (and contents entries inherit it). The default leaves headings
    /// untouched; a format that renders the number inline (HTML) overrides to `true`. A format with a
    /// native counter relies on [`numbers_sections_natively`](Writer::numbers_sections_natively)
    /// instead and leaves this `false`.
    fn numbers_sections_in_body(&self) -> bool {
        false
    }
}

/// Parses input bytes in some source format into the document model. The byte-shaped counterpart of
/// [`Reader`], for formats whose wire form is not text (zip containers and the like).
pub trait BytesReader {
    /// Parses `input` bytes into a document.
    ///
    /// # Errors
    /// Propagates any error from parsing the input.
    fn read(&self, input: &[u8], options: &ReaderOptions) -> Result<Document>;

    /// Reads `input` into a document together with the embedded resources it references. The
    /// byte-shaped counterpart of [`Reader::read_media`]; the default carries no resources.
    ///
    /// # Errors
    /// Propagates any error from parsing the input.
    fn read_media(&self, input: &[u8], options: &ReaderOptions) -> Result<(Document, MediaBag)> {
        Ok((self.read(input, options)?, MediaBag::new()))
    }
}

/// Renders the document model into some target format's bytes. The byte-shaped counterpart of
/// [`Writer`], for formats whose output is not text (zip containers and the like).
///
/// This trait carries no decoration hooks (templates, table of contents, metadata rendering): a
/// container writer produces a complete document by construction.
pub trait BytesWriter {
    /// Renders `document` into this format's bytes under an output ceiling proportional to the
    /// document's own size, the byte-shaped counterpart of [`Writer::write`]. Implemented by
    /// [`render_document`](BytesWriter::render_document).
    ///
    /// # Errors
    /// Propagates any error from rendering the document, or [`Error::OutputTooLarge`] when the
    /// rendering passes the ceiling.
    fn write(&self, document: &Document, options: &WriterOptions) -> Result<Vec<u8>> {
        budget::scope(document, || self.render_document(document, options))
    }

    /// Renders `document` into this format's bytes.
    ///
    /// # Errors
    /// Propagates any error from rendering the document.
    fn render_document(&self, document: &Document, options: &WriterOptions) -> Result<Vec<u8>>;
}

/// The output of a conversion: text from a text writer, bytes from a byte-shaped writer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    /// Text produced by a text-shaped writer.
    Text(String),
    /// Bytes produced by a byte-shaped writer.
    Bytes(Vec<u8>),
}

/// A resolved reader, either text-shaped ([`Reader`]) or byte-shaped ([`BytesReader`]).
pub enum AnyReader {
    /// A text-shaped reader; input is decoded as UTF-8 before parsing.
    Text(Box<dyn Reader>),
    /// A byte-shaped reader; input is parsed from raw bytes.
    Bytes(Box<dyn BytesReader>),
}

impl fmt::Debug for AnyReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let variant = match self {
            AnyReader::Text(_) => "Text",
            AnyReader::Bytes(_) => "Bytes",
        };
        f.debug_tuple(variant).finish()
    }
}

impl AnyReader {
    /// Reads `input` into a document. A text reader decodes the bytes as UTF-8 first; a byte reader
    /// takes the raw slice.
    ///
    /// # Errors
    /// [`Error::InvalidUtf8`] if a text reader is handed input that is not valid UTF-8, plus any error
    /// the underlying reader returns.
    pub fn read(&self, input: &[u8], options: &ReaderOptions) -> Result<Document> {
        let mut document = match self {
            AnyReader::Text(reader) => reader.read(std::str::from_utf8(input)?, options),
            AnyReader::Bytes(reader) => reader.read(input, options),
        }?;
        if options.extensions.contains(Extension::EastAsianLineBreaks) {
            drop_document_wide_breaks(&mut document);
        }
        Ok(document)
    }

    /// Reads `input` into a document together with the embedded resources it references. A text
    /// reader decodes the bytes as UTF-8 first; a byte reader takes the raw slice. A reader that
    /// carries no resources returns an empty [`MediaBag`].
    ///
    /// # Errors
    /// [`Error::InvalidUtf8`] if a text reader is handed input that is not valid UTF-8, plus any
    /// error the underlying reader returns.
    pub fn read_media(
        &self,
        input: &[u8],
        options: &ReaderOptions,
    ) -> Result<(Document, MediaBag)> {
        let (mut document, media) = match self {
            AnyReader::Text(reader) => reader.read_media(std::str::from_utf8(input)?, options),
            AnyReader::Bytes(reader) => reader.read_media(input, options),
        }?;
        if options.extensions.contains(Extension::EastAsianLineBreaks) {
            drop_document_wide_breaks(&mut document);
        }
        Ok((document, media))
    }
}

/// A resolved writer, either text-shaped ([`Writer`]) or byte-shaped ([`BytesWriter`]).
pub enum AnyWriter {
    /// A text-shaped writer; rendering produces a string.
    Text(Box<dyn Writer>),
    /// A byte-shaped writer; rendering produces raw bytes.
    Bytes(Box<dyn BytesWriter>),
}

impl fmt::Debug for AnyWriter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let variant = match self {
            AnyWriter::Text(_) => "Text",
            AnyWriter::Bytes(_) => "Bytes",
        };
        f.debug_tuple(variant).finish()
    }
}

impl AnyWriter {
    /// This format's own standalone template, or `None` when standalone output is identical to the
    /// fragment. A byte-shaped writer never has one.
    #[must_use]
    pub fn default_template(&self) -> Option<&'static str> {
        match self {
            AnyWriter::Text(writer) => writer.default_template(),
            AnyWriter::Bytes(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AnyReader, AnyWriter, BytesReader, BytesWriter, Error, Reader, ReaderOptions, Result,
        WriterOptions, meta_string_inlines,
    };
    use carta_ast::{Document, Inline};

    #[test]
    fn metadata_strings_split_into_words_at_ascii_spacing() {
        assert_eq!(
            meta_string_inlines(" a \t b\r\nc"),
            [
                Inline::Space,
                Inline::Str("a".into()),
                Inline::Space,
                Inline::Str("b".into()),
                Inline::SoftBreak,
                Inline::Str("c".into()),
            ]
        );
        assert_eq!(
            meta_string_inlines("a\u{a0}b\u{c}c"),
            [Inline::Str("a\u{a0}b\u{c}c".into())]
        );
    }

    struct FixedBytesWriter;
    impl BytesWriter for FixedBytesWriter {
        fn render_document(
            &self,
            _document: &Document,
            _options: &WriterOptions,
        ) -> Result<Vec<u8>> {
            Ok(vec![0x00, 0xff, 0x9f])
        }
    }

    struct RawBytesReader;
    impl BytesReader for RawBytesReader {
        fn read(&self, input: &[u8], _options: &ReaderOptions) -> Result<Document> {
            assert_eq!(input, &[0xff, 0xfe]);
            Ok(Document::default())
        }
    }

    struct EmptyTextReader;
    impl Reader for EmptyTextReader {
        fn read(&self, _input: &str, _options: &ReaderOptions) -> Result<Document> {
            Ok(Document::default())
        }
    }

    #[test]
    fn bytes_writer_round_trips_bytes() {
        let writer = AnyWriter::Bytes(Box::new(FixedBytesWriter));
        assert!(writer.default_template().is_none());
        let AnyWriter::Bytes(inner) = &writer else {
            panic!("expected a byte writer");
        };
        let output = inner
            .write(&Document::default(), &WriterOptions::default())
            .unwrap();
        assert_eq!(output, vec![0x00, 0xff, 0x9f]);
    }

    #[test]
    fn text_reader_rejects_invalid_utf8() {
        let reader = AnyReader::Text(Box::new(EmptyTextReader));
        let error = reader
            .read(&[0xff, 0xfe], &ReaderOptions::default())
            .unwrap_err();
        assert!(matches!(error, Error::InvalidUtf8(_)), "{error:?}");
    }

    #[test]
    fn bytes_reader_accepts_invalid_utf8() {
        let reader = AnyReader::Bytes(Box::new(RawBytesReader));
        assert!(
            reader
                .read(&[0xff, 0xfe], &ReaderOptions::default())
                .is_ok()
        );
    }

    #[test]
    fn default_read_media_carries_no_resources() {
        let reader = AnyReader::Text(Box::new(EmptyTextReader));
        let (_, media) = reader
            .read_media(b"anything", &ReaderOptions::default())
            .expect("read succeeds");
        assert!(media.is_empty());
    }
}
