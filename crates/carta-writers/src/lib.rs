#![warn(missing_docs)]
// A document reaches the host only through `carta_core::HostAccess`.
#![warn(clippy::disallowed_methods)]
//! Output-format writers. Each module renders the document model ([`carta_ast::Document`]) into a
//! target format's text via the [`carta_core::Writer`] trait.

#[cfg(any(
    feature = "html",
    feature = "plain",
    feature = "latex",
    feature = "commonmark",
    feature = "docbook",
    feature = "docx",
    feature = "markdown",
    feature = "gfm",
    feature = "rst",
    feature = "mediawiki",
    feature = "typst",
    feature = "asciidoc",
    feature = "djot",
    feature = "man",
    feature = "dokuwiki",
    feature = "jira",
    feature = "org",
    feature = "odt",
    feature = "rtf"
))]
mod common;

#[cfg(any(
    feature = "plain",
    feature = "rst",
    feature = "latex",
    feature = "markdown",
    feature = "gfm"
))]
mod grid;

#[cfg(feature = "highlight")]
mod highlight;

#[cfg(any(
    feature = "html",
    feature = "commonmark",
    feature = "markdown",
    feature = "gfm",
    feature = "plain",
    feature = "docbook",
    feature = "man",
    feature = "jira",
    feature = "typst",
    feature = "docx",
    feature = "odt",
    feature = "rtf"
))]
mod math;

#[cfg(feature = "html")]
mod entities;

#[cfg(any(feature = "commonmark", feature = "markdown", feature = "gfm"))]
mod markdown_common;

#[cfg(any(feature = "epub", feature = "docx", feature = "odt", feature = "rtf"))]
mod image_size;

#[cfg(feature = "slides")]
mod slides;

#[cfg(feature = "asciidoc")]
pub mod asciidoc;
#[cfg(feature = "beamer")]
pub mod beamer;
#[cfg(feature = "commonmark")]
pub mod commonmark;
#[cfg(feature = "djot")]
pub mod djot;
#[cfg(feature = "docbook")]
pub mod docbook;
#[cfg(feature = "docx")]
pub mod docx;
#[cfg(feature = "dokuwiki")]
pub mod dokuwiki;
#[cfg(feature = "html")]
pub mod embed;
#[cfg(feature = "epub")]
pub mod epub;
#[cfg(feature = "html")]
pub mod html;
#[cfg(feature = "ipynb")]
pub mod ipynb;
#[cfg(feature = "jira")]
pub mod jira;
#[cfg(feature = "json")]
pub mod json;
#[cfg(feature = "latex")]
pub mod latex;
#[cfg(feature = "man")]
pub mod man;
#[cfg(any(feature = "markdown", feature = "gfm"))]
pub mod markdown;
#[cfg(feature = "mediawiki")]
pub mod mediawiki;
#[cfg(feature = "native")]
pub mod native;
#[cfg(feature = "odt")]
pub mod odt;
#[cfg(feature = "opml")]
pub mod opml;
#[cfg(feature = "org")]
pub mod org;
#[cfg(feature = "plain")]
pub mod plain;
#[cfg(feature = "revealjs")]
pub mod revealjs;
#[cfg(feature = "rst")]
pub mod rst;
#[cfg(feature = "rtf")]
pub mod rtf;
#[cfg(feature = "typst")]
pub mod typst;

#[cfg(feature = "asciidoc")]
pub use asciidoc::{AsciidocLegacyWriter, AsciidocWriter};
#[cfg(feature = "beamer")]
pub use beamer::BeamerWriter;
#[cfg(feature = "commonmark")]
pub use commonmark::CommonmarkWriter;
#[cfg(feature = "djot")]
pub use djot::DjotWriter;
#[cfg(feature = "docbook")]
pub use docbook::DocbookWriter;
#[cfg(feature = "docx")]
pub use docx::DocxWriter;
#[cfg(feature = "dokuwiki")]
pub use dokuwiki::DokuwikiWriter;
#[cfg(feature = "html")]
pub use embed::{Resource, inline_resources};
#[cfg(feature = "epub")]
pub use epub::{Epub2Writer, Epub3Writer};
#[cfg(feature = "highlight")]
pub use highlight::{theme_css, theme_latex_macros};
#[cfg(feature = "html")]
pub use html::{Html4Writer, HtmlWriter};
#[cfg(feature = "ipynb")]
pub use ipynb::IpynbWriter;
#[cfg(feature = "jira")]
pub use jira::JiraWriter;
#[cfg(feature = "json")]
pub use json::JsonWriter;
#[cfg(feature = "latex")]
pub use latex::LatexWriter;
#[cfg(feature = "man")]
pub use man::ManWriter;
#[cfg(feature = "gfm")]
pub use markdown::GfmWriter;
#[cfg(feature = "markdown")]
pub use markdown::{
    CommonmarkXWriter, MarkdownGithubWriter, MarkdownMmdWriter, MarkdownPhpextraWriter,
    MarkdownStrictWriter, MarkdownWriter,
};
#[cfg(feature = "mediawiki")]
pub use mediawiki::MediawikiWriter;
#[cfg(feature = "native")]
pub use native::NativeWriter;
#[cfg(feature = "odt")]
pub use odt::OdtWriter;
#[cfg(feature = "opml")]
pub use opml::OpmlWriter;
#[cfg(feature = "org")]
pub use org::OrgWriter;
#[cfg(feature = "plain")]
pub use plain::PlainWriter;
#[cfg(feature = "revealjs")]
pub use revealjs::RevealjsWriter;
#[cfg(feature = "rst")]
pub use rst::RstWriter;
#[cfg(feature = "rtf")]
pub use rtf::RtfWriter;
#[cfg(feature = "typst")]
pub use typst::TypstWriter;
