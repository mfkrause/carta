#![cfg_attr(docsrs, feature(doc_cfg))]
#![warn(missing_docs)]
// A document reaches the host only through `carta_core::HostAccess`.
#![warn(clippy::disallowed_methods)]
//! Document conversion with compile-time reader and writer selection.
//!
//! [`convert`] accepts bytes and returns [`Output`]; [`convert_text`] handles text formats.
//! Use [`read_document`] and [`render_document`] to transform documents between reading and writing.

pub use carta_ast as ast;
pub use carta_ast::Document;
pub use carta_core::{
    AnyReader, AnyWriter, BytesReader, BytesWriter, DocxOptions, EpubOptions, Error, Extension,
    Extensions, Fetcher, HostAccess, MathMethod, MediaBag, MediaItem, Output, PdfEngine,
    PdfOptions, Reader, ReaderOptions, Result, SourceFile, TocStyle, TopLevelDivision, WrapMode,
    Writer, WriterOptions, media, presets, walk,
};

use std::sync::Arc;

mod format_spec;
#[cfg(feature = "write-pdf")]
mod pdf;
mod registry;
#[cfg(feature = "standalone")]
mod standalone;

pub use format_spec::parse_format_spec;
pub use registry::{
    any_reader_for, any_writer_for, input_format_names, output_format_names, reader_for,
    supported_input_formats, supported_output_formats, writer_for,
};

/// The syntax-highlighting configuration attached to [`WriterOptions`], and the catalog the CLI
/// draws its language and style listings from.
#[cfg(feature = "highlight")]
pub use carta_core::HighlightOptions;
#[cfg(feature = "highlight")]
pub use carta_highlight::{Highlighter, Theme, builtin_style, languages, styles};

/// The post-render pass that inlines an HTML page's external resources as `data:` URIs and inline
/// `<style>`/`<script>` elements, together with the resolved-resource type it consumes. Drives the
/// CLI's self-contained HTML output.
#[cfg(feature = "write-html")]
pub use carta_writers::{Resource, inline_resources};

/// Converts text `input` from format `from` to text in format `to`.
///
/// A shortcut over [`convert`] for the common case where both formats are text-shaped. Each format
/// may carry `+ext`/`-ext` toggles (e.g. `commonmark+strikeout-raw_html`); the selected extensions
/// are merged with any already present in the supplied options.
///
/// The returned string carries no trailing newline; callers that emit to a stream append their own
/// (the CLI appends exactly one).
///
/// # Errors
/// [`Error::BinaryFormat`] if `to` names a byte-shaped format (its output cannot be represented as a
/// `String`; use [`convert`]). Otherwise propagates format-resolution errors
/// ([`Error::UnsupportedFormat`], [`Error::FormatNotEnabled`], [`Error::UnknownExtension`]) and any
/// reader/writer error encountered during conversion.
pub fn convert_text(
    from: &str,
    to: &str,
    input: &str,
    reader_options: &ReaderOptions,
    writer_options: &WriterOptions,
) -> Result<String> {
    let (base, _) = parse_format_spec(to)?;
    writer_for(&base)?;
    match convert(from, to, input.as_bytes(), reader_options, writer_options)? {
        Output::Text(text) => Ok(text),
        Output::Bytes(_) => {
            let (base, _) = parse_format_spec(to)?;
            Err(Error::BinaryFormat(base))
        }
    }
}

/// Converts raw `input` bytes from format `from` to format `to`, returning text for a text target and
/// bytes for a byte-shaped one.
///
/// This handles any format pair; [`convert_text`] is a shortcut for when both sides are text. A text
/// reader decodes `input` as UTF-8 (yielding [`Error::InvalidUtf8`] on invalid bytes); a byte reader
/// takes the raw slice. Each format may carry `+ext`/`-ext` toggles, merged with the extensions
/// already in the supplied options.
///
/// # Errors
/// Propagates format-resolution errors ([`Error::UnsupportedFormat`], [`Error::FormatNotEnabled`],
/// [`Error::UnknownExtension`]) and any reader/writer error encountered during conversion.
///
/// ```
/// use carta::{convert, Output, ReaderOptions, WriterOptions};
///
/// let output = convert(
///     "commonmark",
///     "html",
///     b"# Hi\n",
///     &ReaderOptions::default(),
///     &WriterOptions::default(),
/// )
/// .unwrap();
/// assert_eq!(output, Output::Text("<h1>Hi</h1>".to_owned()));
/// ```
pub fn convert(
    from: &str,
    to: &str,
    input: &[u8],
    reader_options: &ReaderOptions,
    writer_options: &WriterOptions,
) -> Result<Output> {
    let (document, media) = read_document(from, input, reader_options)?;
    render_document(to, document, media, writer_options)
}

/// Parses `input` in format `from` into the document model together with the embedded resources it
/// references (a notebook's image outputs; empty for a format that carries none).
///
/// The reading half of [`convert`], exposed so a caller can inspect or transform the [`Document`]
/// (and extract or rewrite its media) before rendering it with [`render_document`]. `from` may carry
/// `+ext`/`-ext` toggles, merged with the extensions already in `reader_options`.
///
/// # Errors
/// Propagates format-resolution errors ([`Error::UnsupportedFormat`], [`Error::FormatNotEnabled`],
/// [`Error::UnknownExtension`]) and any reader error, including [`Error::InvalidUtf8`] when a
/// text-shaped reader is handed input that is not valid UTF-8.
pub fn read_document(
    from: &str,
    input: &[u8],
    reader_options: &ReaderOptions,
) -> Result<(Document, MediaBag)> {
    let (from_base, from_ext) = format_spec::parse_reader_format_spec(from)?;
    let reader = any_reader_for(&from_base)?;

    let mut reader_options = reader_options.clone();
    reader_options.extensions = from_ext.union(reader_options.extensions);
    // Markdown dialects treat paragraphs as greedy: most block openers need a preceding blank line.
    reader_options.greedy_paragraphs |= from_base.starts_with("markdown");

    reader.read_media(input, &reader_options)
}

/// Renders `document` into format `to`, returning text for a text target and bytes for a byte-shaped
/// one. `media` supplies the embedded resources a re-embedding writer (a notebook re-encoding its
/// image outputs) draws on; pass an empty bag when the document references none.
///
/// The writing half of [`convert`]. `to` may carry `+ext`/`-ext` toggles, merged with the extensions
/// already in `writer_options`.
/// LaTeX and Beamer require image files; extract data URIs before rendering them.
///
/// # Errors
/// Propagates format-resolution errors ([`Error::UnsupportedFormat`], [`Error::FormatNotEnabled`],
/// [`Error::UnknownExtension`]) and any writer error encountered during rendering.
pub fn render_document(
    to: &str,
    document: Document,
    media: MediaBag,
    writer_options: &WriterOptions,
) -> Result<Output> {
    // Grow the caller stack on demand; same-thread rendering permits thread-affine options.
    stacker::maybe_grow(RENDER_STACK, RENDER_STACK, || {
        render_body(to, document, media, writer_options)
    })
}

/// Stack the serializer's per-level recursion is guaranteed while rendering; see [`render_document`].
/// A caller thread smaller than this borrows a freshly grown stack, which on demand-paged systems
/// stays uncommitted until touched. Rendering grows the current thread's stack rather than spawning a
/// worker, so the writer options need not cross a thread boundary; only the reservation size is
/// shared with the deep-stack worker the readers use.
const RENDER_STACK: usize = carta_core::DEEP_STACK;

fn render_body(
    to: &str,
    document: Document,
    media: MediaBag,
    writer_options: &WriterOptions,
) -> Result<Output> {
    let (to_base, to_ext) = parse_format_spec(to)?;
    let writer = any_writer_for(&to_base)?;

    let mut writer_options = writer_options.clone();
    writer_options.extensions = to_ext.union(writer_options.extensions);
    writer_options.media = Arc::new(media);

    #[cfg(feature = "standalone")]
    let document = {
        let mut document = document;
        standalone::merge_metadata(&mut document, &writer_options);
        document
    };

    // A byte-shaped writer owns its complete output: no template, wrapping, or splicing.
    let writer = match writer {
        AnyWriter::Text(writer) => writer,
        AnyWriter::Bytes(writer) => {
            return writer.write(&document, &writer_options).map(Output::Bytes);
        }
    };

    render_text(&to_base, writer.as_ref(), document, &mut writer_options)
}

fn render_text(
    to_base: &str,
    writer: &dyn Writer,
    document: Document,
    writer_options: &mut WriterOptions,
) -> Result<Output> {
    #[cfg(feature = "standalone")]
    let wraps_standalone = writer_options.standalone || writer_options.template.is_some();
    #[cfg(feature = "standalone")]
    let mut toc_source = standalone::TocSource::Document;
    #[cfg(feature = "standalone")]
    if wraps_standalone {
        writer_options.slot = standalone::body_slot(writer, writer_options);
    }

    let mut document = document;
    if to_base == "latex" {
        writer_options.top_level_division = latex_division(&document, writer_options);
    }
    if matches!(to_base, "latex" | "beamer") {
        let mut embedded_image = false;
        carta_core::walk::for_each_document_image_target(&mut document, &mut |target| {
            embedded_image |= target
                .url
                .get(..5)
                .is_some_and(|scheme| scheme.eq_ignore_ascii_case("data:"));
        });
        if embedded_image {
            return Err(Error::Unrepresentable(
                "extract embedded images to files before rendering LaTeX or Beamer".into(),
            ));
        }
    }
    let body = if writer_options.number_sections && writer.numbers_sections_in_body() {
        // Build the TOC before heading numbers are spliced into the tree.
        #[cfg(feature = "standalone")]
        if wraps_standalone && writer_options.toc && matches!(writer.toc_style(), TocStyle::List) {
            toc_source = standalone::TocSource::Prebuilt(carta_core::sections::build_toc(
                &document.blocks,
                writer_options
                    .toc_depth
                    .unwrap_or(standalone::DEFAULT_TOC_DEPTH),
                writer_options.number_sections,
                writer.toc_link_anchors(),
                &writer_options.number_offset,
            )?);
        }
        carta_core::sections::number_sections(&mut document.blocks, &writer_options.number_offset)?;
        writer.write_body(&document, writer_options)?
    } else {
        writer.write_body(&document, writer_options)?
    };

    #[cfg(feature = "standalone")]
    if wraps_standalone {
        return standalone::render(writer, &document, body, writer_options, to_base, toc_source)
            .map(Output::Text);
    }

    Ok(Output::Text(body.0))
}

/// The division a LaTeX document's top heading level opens: the requested one, or under the default
/// a chapter when the document class is a book class.
fn latex_division(document: &Document, options: &WriterOptions) -> TopLevelDivision {
    match options.top_level_division {
        TopLevelDivision::Default
            if document_class(document, options).is_some_and(|class| is_book_class(&class)) =>
        {
            TopLevelDivision::Chapter
        }
        division => division,
    }
}

/// The LaTeX document class a standalone render declares when one is named: a `documentclass`
/// variable, else the metadata entry.
pub(crate) fn document_class(document: &Document, options: &WriterOptions) -> Option<String> {
    #[cfg(feature = "standalone")]
    {
        use carta_core::template::Value;
        if let Some(Value::Str(class)) = options.variable_values.get("documentclass") {
            return Some(class.clone());
        }
        if let Some((_, class)) = options
            .variables
            .iter()
            .find(|(key, _)| key == "documentclass")
        {
            return Some(class.clone());
        }
    }
    #[cfg(not(feature = "standalone"))]
    let _ = options;
    match document.meta.get("documentclass")? {
        ast::MetaValue::MetaString(text) => Some(text.to_string()),
        ast::MetaValue::MetaInlines(inlines) => Some(ast::to_plain_text(inlines)),
        ast::MetaValue::MetaBlocks(blocks) => {
            Some(ast::to_plain_text(ast::single_block_inlines(blocks)))
        }
        _ => None,
    }
}

/// Whether a LaTeX document class divides its text into chapters.
pub(crate) fn is_book_class(class: &str) -> bool {
    matches!(
        class,
        "book"
            | "report"
            | "memoir"
            | "scrbook"
            | "scrreprt"
            | "extbook"
            | "extreport"
            | "ctexbook"
            | "ctexrep"
            | "tufte-book"
    )
}

/// Merge metadata defaults, document values, and writer overrides in that order.
///
/// [`render_document`] merges automatically. Call this before transforms that need merged metadata,
/// then clear [`WriterOptions::metadata`] and [`WriterOptions::metadata_defaults`] to avoid reapplying them.
#[cfg(feature = "standalone")]
#[cfg_attr(docsrs, doc(cfg(feature = "standalone")))]
pub fn merge_metadata(document: &mut Document, writer_options: &WriterOptions) {
    standalone::merge_metadata(document, writer_options);
}

/// Parses a metadata file into a metadata map, for use as `WriterOptions::metadata_defaults`.
///
/// Scalar values are parsed as inline Markdown (independent of the document's own input format), so a
/// `title: *Hi*` yields emphasized inlines. `json` selects the JSON parser; otherwise the content is
/// read as YAML (which also accepts single-line JSON).
///
/// # Errors
/// [`Error::InvalidMetadata`] if the content does not parse as the selected format.
#[cfg(feature = "metadata-file")]
#[cfg_attr(docsrs, doc(cfg(feature = "metadata-file")))]
pub fn parse_metadata_file(
    content: &str,
    json: bool,
) -> Result<std::collections::BTreeMap<String, ast::MetaValue>> {
    if json {
        carta_readers::metadata::parse_json(content)
    } else {
        carta_readers::metadata::parse_yaml(content)
    }
}

/// Parse a metadata file using the document's Markdown variant and extension toggles.
///
/// Non-Markdown input formats use the default Markdown dialect. East Asian line-break handling
/// applies to parsed metadata for every input format.
///
/// # Errors
/// Propagates format-specifier errors and [`Error::InvalidMetadata`] for invalid metadata.
#[cfg(feature = "metadata-file")]
#[cfg_attr(docsrs, doc(cfg(feature = "metadata-file")))]
pub fn parse_metadata_file_for_format(
    content: &str,
    json: bool,
    format: &str,
) -> Result<std::collections::BTreeMap<String, ast::MetaValue>> {
    let (base, extensions) = format_spec::parse_reader_format_spec(format)?;
    let mut options = ReaderOptions::default();
    if base.starts_with("markdown")
        || matches!(base.as_str(), "commonmark" | "commonmark_x" | "gfm")
    {
        options.extensions = extensions;
        options.greedy_paragraphs = base.starts_with("markdown");
    } else {
        options.extensions = presets::MARKDOWN;
        options.greedy_paragraphs = true;
    }
    let mut metadata = carta_readers::metadata::parse_file(content, json, &options)?;
    if extensions.contains(Extension::EastAsianLineBreaks) {
        carta_core::drop_metadata_wide_breaks(metadata.values_mut());
    }
    Ok(metadata)
}

/// Lists the extensions a `format` admits, each paired with whether it is enabled by default.
///
/// The default state reflects the format's reading defaults, or its writing defaults where it only
/// writes. `format` is a format specifier (`"gfm"`, `"commonmark+strikeout"`, …); `None` reports the
/// default Markdown dialect's set. A format that declares a fixed accepted set lists only those
/// extensions; any other format lists every modeled extension. Entries are sorted by extension name.
///
/// # Errors
/// [`Error::UnsupportedFormat`] if the base name is recognized by neither a reader nor a writer, or
/// [`Error::UnknownExtension`] if a `+`/`-` toggle names an extension this build does not recognize.
pub fn format_extensions(format: Option<&str>) -> Result<Vec<(Extension, bool)>> {
    let (base, extensions) = format_spec::parse_reader_format_spec(format.unwrap_or("markdown"))?;
    if !registry::reader_recognizes(&base) && !registry::writer_recognizes(&base) {
        return Err(Error::UnsupportedFormat(base));
    }

    let supported = format_spec::supported_extensions(&base);
    let mut entries: Vec<(Extension, bool)> = Extension::ALL
        .iter()
        .filter(|&&extension| supported.is_none_or(|set| set.contains(extension)))
        .map(|&extension| (extension, extensions.contains(extension)))
        .collect();
    entries.sort_by_key(|(extension, _)| extension.name());
    Ok(entries)
}

#[cfg(all(test, feature = "write-latex", feature = "standalone"))]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use ast::{Block, Inline, MetaValue};
    use carta_core::template::Value;

    fn latex(class: Option<&str>, options: &WriterOptions) -> String {
        let mut document = Document {
            blocks: vec![Block::Header(
                1,
                Box::default(),
                vec![Inline::Str("A".into())],
            )],
            ..Document::default()
        };
        if let Some(class) = class {
            document.meta.insert(
                "documentclass".into(),
                MetaValue::MetaInlines(vec![Inline::Str(class.into())]),
            );
        }
        match render_document("latex", document, MediaBag::new(), options).unwrap() {
            Output::Text(text) => text,
            Output::Bytes(_) => panic!("expected text"),
        }
    }

    #[test]
    fn a_book_class_opens_chapters_unless_a_variable_names_another_class() {
        let options = WriterOptions::default();
        assert_eq!(latex(Some("report"), &options), "\\chapter{A}");
        assert_eq!(latex(Some("amsbook"), &options), "\\section{A}");
        let mut overridden = WriterOptions::default();
        overridden
            .variable_values
            .insert("documentclass".into(), Value::Str("article".into()));
        assert_eq!(latex(Some("book"), &overridden), "\\section{A}");
    }

    #[test]
    fn chapters_give_a_standalone_document_a_book_class() {
        let mut options = WriterOptions::default();
        options.standalone = true;
        options.toc = true;
        options.top_level_division = TopLevelDivision::Chapter;
        let text = latex(None, &options);
        assert!(text.contains("]{book}"), "{text}");
        assert!(text.contains("\\mainmatter\n\\chapter{A}"), "{text}");
        assert!(text.contains("\\setcounter{tocdepth}{2}"), "{text}");
    }
}
