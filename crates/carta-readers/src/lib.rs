#![warn(missing_docs)]
// A document reaches the host only through `carta_core::HostAccess`.
#![warn(clippy::disallowed_methods)]
//! Input-format readers. Each module parses a source format's text into the document model
//! ([`carta_ast::Document`]) via the [`carta_core::Reader`] trait.

#[cfg(any(feature = "asciidoc", feature = "djot"))]
mod char_class;
#[cfg(any(
    feature = "commonmark",
    feature = "djot",
    feature = "html",
    feature = "latex",
    feature = "mediawiki"
))]
mod emoji;
#[cfg(any(
    feature = "commonmark",
    feature = "html",
    feature = "dokuwiki",
    feature = "jira",
    feature = "docbook"
))]
mod entities;
#[cfg(any(
    feature = "commonmark",
    feature = "djot",
    feature = "man",
    feature = "rst",
    feature = "latex",
    feature = "org",
    feature = "dokuwiki",
    feature = "mediawiki",
    feature = "docx",
    feature = "odt"
))]
mod heading_ids;
#[cfg(any(feature = "commonmark", feature = "html"))]
mod inline_scan;
#[cfg(any(
    feature = "dokuwiki",
    feature = "rst",
    feature = "man",
    feature = "mediawiki"
))]
mod inline_text;
#[cfg(any(feature = "commonmark", feature = "rst", feature = "latex"))]
mod literate;
#[cfg(any(
    feature = "html",
    feature = "odt",
    feature = "docbook",
    feature = "docx"
))]
#[cfg_attr(
    not(any(feature = "html", feature = "odt", feature = "docbook")),
    allow(dead_code)
)]
mod mathml;
#[cfg(feature = "rtf")]
mod numeric;
#[cfg(any(feature = "commonmark", feature = "man", feature = "rst"))]
mod roman;
#[cfg(any(
    feature = "commonmark",
    feature = "djot",
    feature = "html",
    feature = "rst",
    feature = "dokuwiki",
    feature = "opml"
))]
mod smart_fold;
#[cfg(any(
    feature = "docbook",
    feature = "dokuwiki",
    feature = "latex",
    feature = "mediawiki",
    feature = "rst",
    feature = "asciidoc",
    feature = "djot"
))]
mod tabs;
#[cfg(any(feature = "commonmark", feature = "latex"))]
mod tex_groups;
#[cfg(any(
    feature = "commonmark",
    feature = "html",
    feature = "latex",
    feature = "man",
    feature = "org",
    feature = "mediawiki",
    feature = "dokuwiki",
    feature = "rst",
    feature = "docx"
))]
mod transliterate;
#[cfg(any(feature = "dokuwiki", feature = "rst", feature = "mediawiki"))]
mod url_schemes;
#[cfg(any(
    feature = "docbook",
    feature = "docx",
    feature = "epub",
    feature = "odt",
    feature = "opml",
    feature = "typst",
    all(test, feature = "html")
))]
mod xml;
#[cfg(any(
    feature = "docbook",
    feature = "docx",
    feature = "epub",
    feature = "odt",
    feature = "opml",
    feature = "typst",
    all(test, feature = "html")
))]
mod xml_entities;
#[cfg(any(feature = "commonmark", feature = "typst"))]
mod yaml;
#[cfg(feature = "yaml")]
pub use yaml::config::parse as parse_yaml_value;

#[cfg(feature = "commonmark")]
pub mod commonmark;
#[cfg(feature = "csv")]
pub mod csv;
#[cfg(feature = "docbook")]
pub mod docbook;
#[cfg(feature = "docx")]
pub mod docx;
#[cfg(feature = "dokuwiki")]
pub mod dokuwiki;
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
#[cfg(feature = "mediawiki")]
pub mod mediawiki;
#[cfg(feature = "commonmark")]
pub mod metadata;
#[cfg(feature = "native")]
pub mod native;
#[cfg(feature = "odt")]
pub mod odt;
#[cfg(feature = "opml")]
pub mod opml;
#[cfg(feature = "org")]
pub mod org;
#[cfg(feature = "rst")]
pub mod rst;
#[cfg(feature = "rtf")]
pub mod rtf;
#[cfg(feature = "tsv")]
pub mod tsv;
#[cfg(feature = "typst")]
pub mod typst;

#[cfg(feature = "commonmark")]
pub use commonmark::CommonmarkReader;
#[cfg(feature = "csv")]
pub use csv::CsvReader;
#[cfg(feature = "docbook")]
pub use docbook::DocbookReader;
#[cfg(feature = "docx")]
pub use docx::DocxReader;
#[cfg(feature = "dokuwiki")]
pub use dokuwiki::DokuwikiReader;
#[cfg(feature = "epub")]
pub use epub::EpubReader;
#[cfg(feature = "html")]
pub use html::HtmlReader;
#[cfg(feature = "ipynb")]
pub use ipynb::IpynbReader;
#[cfg(feature = "jira")]
pub use jira::JiraReader;
#[cfg(feature = "json")]
pub use json::JsonReader;
#[cfg(feature = "latex")]
pub use latex::LatexReader;
#[cfg(feature = "man")]
pub use man::ManReader;
#[cfg(feature = "mediawiki")]
pub use mediawiki::MediawikiReader;
#[cfg(feature = "native")]
pub use native::NativeReader;
#[cfg(feature = "odt")]
pub use odt::OdtReader;
#[cfg(feature = "opml")]
pub use opml::OpmlReader;
#[cfg(feature = "org")]
pub use org::OrgReader;
#[cfg(feature = "rst")]
pub use rst::RstReader;
#[cfg(feature = "rtf")]
pub use rtf::RtfReader;
#[cfg(feature = "tsv")]
pub use tsv::TsvReader;
#[cfg(feature = "typst")]
pub use typst::TypstReader;

#[cfg(feature = "asciidoc")]
pub mod asciidoc;
#[cfg(feature = "asciidoc")]
pub use asciidoc::AsciidocReader;

#[cfg(feature = "djot")]
pub mod djot;
#[cfg(feature = "djot")]
pub use djot::DjotReader;
