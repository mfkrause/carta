//! Building the two tables of contents an EPUB carries: the XHTML navigation document (`nav.xhtml`,
//! primary in EPUB 3) and the NCX (`toc.ncx`, primary in EPUB 2). Both are derived from the same
//! tree of section entries collected from the document's section hierarchy.

use super::metadata::{BookMeta, UNTITLED};
use super::pages::{BodyKind, inline_plain, xhtml_page};
use super::{Anchor, Version};
use crate::html::{Placement, letter_prefix, render_epub_inlines};
use carta_ast::{Attr, Block, Inline, Text};
use carta_core::container::xml::{Element, escape_attribute, escape_text_with_quote_marks};
use carta_core::sections::section_heading;
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// The path to the generated title page, relative to the container root.
const TITLE_PAGE_HREF: &str = "text/title_page.xhtml";
/// The path to the generated cover page, relative to the container root.
const COVER_HREF: &str = "text/cover.xhtml";

/// One entry in the table of contents: a section's anchor and heading, the file it lives in, and
/// any subsections nested beneath it.
pub(crate) struct TocEntry {
    anchor: String,
    title: Vec<Inline>,
    file: String,
    children: Vec<TocEntry>,
}

/// Collect the table-of-contents tree from the full section hierarchy, including every section down
/// to `toc_depth` heading levels. The tree follows the sections' nesting, independent of how they
/// were split across files: `file_of` maps each section's identifier to the file it landed in, so a
/// subsection promoted to its own chapter still nests under its parent while linking to its own file.
pub(crate) fn collect_toc(
    sections: &[Block],
    file_of: &BTreeMap<String, Anchor>,
    toc_depth: usize,
) -> Vec<TocEntry> {
    collect(sections, file_of, toc_depth)
}

/// The section entries within `blocks`: each section division led by its heading, carrying its own
/// nested subsections, and the entries of a division whose only block holds them.
fn collect(
    blocks: &[Block],
    file_of: &BTreeMap<String, Anchor>,
    toc_depth: usize,
) -> Vec<TocEntry> {
    let mut out = Vec::new();
    for block in blocks {
        let Block::Div(attr, children) = block else {
            continue;
        };
        let Some((level, _, title)) = section_heading(attr, children) else {
            if let [only] = children.as_slice() {
                out.extend(collect(std::slice::from_ref(only), file_of, toc_depth));
            }
            continue;
        };
        if usize::try_from(level).map_or(true, |level| level > toc_depth) {
            continue;
        }
        let file = file_of
            .get(attr.id.as_str())
            .map(|anchor| anchor.file.clone())
            .unwrap_or_default();
        out.push(TocEntry {
            title: title.to_vec(),
            file,
            anchor: format!("{}{}", letter_prefix(&attr.id), attr.id),
            children: collect(children, file_of, toc_depth),
        });
    }
    out
}

/// Escape the quote marks in the text of rendered markup, leaving its tags alone: `"` as `&quot;` and
/// `'` as `&#39;`.
fn escape_quote_marks(markup: &str) -> String {
    let mut out = String::with_capacity(markup.len());
    let mut in_tag = false;
    for ch in markup.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            '"' if !in_tag => {
                out.push_str("&quot;");
                continue;
            }
            '\'' if !in_tag => {
                out.push_str("&#39;");
                continue;
            }
            _ => {}
        }
        out.push(ch);
    }
    out
}

/// Which optional entries the navigation landmarks list carries alongside the title page: the cover
/// page (when present) and the table of contents (when one was requested).
pub(crate) struct Landmarks {
    pub cover: bool,
    pub toc: bool,
}

/// Render the XHTML navigation document. In EPUB 3 it is the primary table of contents (a `<nav>`
/// with `epub:type` and a landmarks list); in EPUB 2 it degrades to a plain `<div>` with no
/// landmarks, since the NCX is authoritative there.
pub(crate) fn nav_xhtml(
    version: Version,
    meta: &BookMeta,
    doc_meta: &BookMeta,
    entries: &[TocEntry],
    landmarks: &Landmarks,
    stylesheets: &[String],
    source_name: Option<&str>,
) -> String {
    let epub3 = version.is_epub3();
    let mut counter = 0usize;
    let list = render_list(entries, epub3, &mut counter);
    // A toc `<nav>` must hold one non-empty `<ol>`; with no sections it points at the title page.
    let list = if list.is_empty() {
        let mut label = String::new();
        escape_text_with_quote_marks(meta.display_title(), &mut label);
        format!(
            "<ol class=\"toc\"><li id=\"toc-li-1\"><a href=\"{TITLE_PAGE_HREF}\">{label}</a></li></ol>"
        )
    } else {
        list
    };

    let mut title = String::new();
    escape_text_with_quote_marks(meta.display_title(), &mut title);
    let heading = format!("<h1 id=\"toc-title\">{title}</h1>");

    let body = if epub3 {
        let landmarks_markup = render_landmarks(landmarks);
        format!(
            "<nav epub:type=\"toc\" role=\"doc-toc\" id=\"toc\">{heading}{list}</nav>\n{landmarks_markup}"
        )
    } else {
        format!("<div id=\"toc\">{heading}{list}</div>")
    };

    // An untitled document uses its source name for `<title>`; stdin keeps the placeholder.
    let head_title = match source_name {
        Some(name) if doc_meta.title_text.is_empty() && name != "-" => name,
        _ => doc_meta.display_title(),
    };
    xhtml_page(
        version,
        &meta.language,
        head_title,
        "",
        BodyKind::Frontmatter,
        stylesheets,
        "",
        &body,
    )
}

/// Render a nested `<ol class="toc">` list for `entries`, assigning each item a document-wide index.
fn render_list(entries: &[TocEntry], epub3: bool, counter: &mut usize) -> String {
    if entries.is_empty() {
        return String::new();
    }
    let mut out = String::from("<ol class=\"toc\">");
    for entry in entries {
        *counter += 1;
        let index = *counter;
        let mut href = String::new();
        escape_attribute(&format!("{}#{}", entry.file, entry.anchor), &mut href);
        let text = escape_quote_marks(&canonical_tags(&render_epub_inlines(
            &nav_label_inlines(&entry.title),
            epub3,
            Placement::Body,
        )));
        // An anchor must carry text; an untitled section falls back to a placeholder.
        let label = if text.is_empty() { UNTITLED } else { &text };
        let anchor = format!("<a href=\"text/{href}\">{label}</a>");
        let nested = render_list(&entry.children, epub3, counter);
        let _ = write!(out, "<li id=\"toc-li-{index}\">{anchor}{nested}</li>");
    }
    out.push_str("</ol>");
    out
}

/// Write a label's start tags in the navigation document's canonical form: attributes in name
/// order, and an empty element closed in its start tag. Markup that is not a start tag is kept.
fn canonical_tags(markup: &str) -> String {
    let mut out = String::with_capacity(markup.len());
    let mut rest = markup;
    while let Some(start) = rest.find('<') {
        let (text, tail) = rest.split_at(start);
        out.push_str(text);
        let Some(tag) = start_tag(tail) else {
            out.push('<');
            rest = tail.get(1..).unwrap_or_default();
            continue;
        };
        let _ = write!(out, "<{}", tag.name);
        for (name, value) in &tag.attributes {
            let _ = write!(out, " {name}=\"{value}\"");
        }
        let end_tag = format!("</{}>", tag.name);
        match tag.after.strip_prefix(end_tag.as_str()) {
            Some(after) if !tag.closed => {
                out.push_str(" />");
                rest = after;
            }
            _ => {
                out.push_str(if tag.closed { " />" } else { ">" });
                rest = tag.after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// A start tag at the head of a markup run.
struct StartTag<'a> {
    name: &'a str,
    /// The attributes in name order, each value as written between its double quotes.
    attributes: Vec<(&'a str, &'a str)>,
    /// Whether the tag closes its own element (`<br />`).
    closed: bool,
    /// The markup after the tag.
    after: &'a str,
}

/// Parse the start tag that opens `markup`, or `None` when it opens with anything else.
fn start_tag(markup: &str) -> Option<StartTag<'_>> {
    let body = markup.strip_prefix('<')?;
    let is_name = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, ':' | '-' | '_');
    let (name, mut rest) = body.split_at_checked(body.find(|ch| !is_name(ch))?)?;
    if !name.starts_with(|first: char| first.is_ascii_alphabetic()) {
        return None;
    }
    let mut attributes = Vec::new();
    let closed = loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("/>") {
            rest = after;
            break true;
        }
        if let Some(after) = rest.strip_prefix('>') {
            rest = after;
            break false;
        }
        let (key, quoted) = rest.split_once("=\"")?;
        let (value, after) = quoted.split_once('"')?;
        if key.is_empty() || !key.chars().all(is_name) {
            return None;
        }
        attributes.push((key, value));
        rest = after;
    };
    attributes.sort_by_key(|(key, _)| *key);
    Some(StartTag {
        name,
        attributes,
        closed,
        after: rest,
    })
}

/// Prepare a heading's inlines for a navigation label: drop footnotes and turn each link into a
/// plain span of its content, since a nav anchor cannot nest another; relabel the body's
/// section-number span with the navigation's own class. Everything else (emphasis, code, images
/// already pointing at their stored path, and raw inline markup) is carried through, recursing into
/// styled spans.
fn nav_label_inlines(inlines: &[Inline]) -> Vec<Inline> {
    let mut out = Vec::new();
    let mut after_number = false;
    for inline in inlines {
        // A non-breaking space keeps the section number joined to its title across a line wrap.
        if after_number && matches!(inline, Inline::Space) {
            out.push(Inline::Str(Text::from("\u{a0}")));
            after_number = false;
            continue;
        }
        after_number = false;
        match inline {
            Inline::Note(_) => {}
            Inline::Link(_, inner, _) => {
                out.push(Inline::Span(Box::default(), nav_label_inlines(inner)));
            }
            Inline::Span(attr, inner) => {
                after_number = attr
                    .classes
                    .iter()
                    .any(|class| class == "header-section-number");
                let classes = attr
                    .classes
                    .iter()
                    .map(|class| {
                        if class == "header-section-number" {
                            Text::from("section-header-number")
                        } else {
                            class.clone()
                        }
                    })
                    .collect();
                let attr = Attr {
                    id: attr.id.clone(),
                    classes,
                    attributes: attr.attributes.clone(),
                };
                out.push(Inline::Span(Box::new(attr), nav_label_inlines(inner)));
            }
            Inline::Emph(inner) => out.push(Inline::Emph(nav_label_inlines(inner))),
            Inline::Underline(inner) => out.push(Inline::Underline(nav_label_inlines(inner))),
            Inline::Strong(inner) => out.push(Inline::Strong(nav_label_inlines(inner))),
            Inline::Strikeout(inner) => out.push(Inline::Strikeout(nav_label_inlines(inner))),
            Inline::Superscript(inner) => out.push(Inline::Superscript(nav_label_inlines(inner))),
            Inline::Subscript(inner) => out.push(Inline::Subscript(nav_label_inlines(inner))),
            Inline::SmallCaps(inner) => out.push(Inline::SmallCaps(nav_label_inlines(inner))),
            Inline::Quoted(quote, inner) => {
                out.push(Inline::Quoted(quote.clone(), nav_label_inlines(inner)));
            }
            other => out.push(other.clone()),
        }
    }
    out
}

/// The landmarks navigation listing the cover (when present), the title page, and the table of
/// contents (when one was requested).
fn render_landmarks(landmarks: &Landmarks) -> String {
    let mut items = String::new();
    let _ = writeln!(
        items,
        "    <li>\n      <a href=\"{TITLE_PAGE_HREF}\" epub:type=\"titlepage\">Title Page</a>\n    </li>"
    );
    if landmarks.cover {
        let _ = writeln!(
            items,
            "    <li>\n      <a href=\"{COVER_HREF}\" epub:type=\"cover\">Cover</a>\n    </li>"
        );
    }
    if landmarks.toc {
        let _ = writeln!(
            items,
            "    <li>\n      <a href=\"#toc\" epub:type=\"toc\">Table of Contents</a>\n    </li>"
        );
    }
    format!(
        "<nav epub:type=\"landmarks\" id=\"landmarks\" hidden=\"hidden\">\n  <ol>\n{items}  </ol>\n</nav>"
    )
}

/// Render the NCX navigation control file: the document identifier and title, then a navigation map
/// whose first point is the title page, followed by every section entry in reading order.
pub(crate) fn toc_ncx(
    meta: &BookMeta,
    doc_meta: &BookMeta,
    entries: &[TocEntry],
    cover_id: Option<&str>,
) -> String {
    let mut head = Element::new("head")
        .child(ncx_meta("dtb:uid", meta.primary_identifier()))
        // This reading system reports a single navigation level.
        .child(ncx_meta("dtb:depth", "1"))
        .child(ncx_meta("dtb:totalPageCount", "0"))
        .child(ncx_meta("dtb:maxPageNumber", "0"));
    if let Some(cover) = cover_id {
        head.push(ncx_meta("cover", cover));
    }

    let doc_title =
        Element::new("docTitle").child(Element::new("text").quoted_text(meta.display_title()));

    let mut counter = 0usize;
    let mut nav_map = Element::new("navMap");
    // Use the document title for labels; fragment titles affect only `docTitle`.
    nav_map.push(nav_point(
        &mut counter,
        TITLE_PAGE_HREF,
        &doc_meta.title_text,
        &[],
    ));
    for entry in entries {
        nav_map.push(entry_nav_point(entry, &mut counter));
    }

    Element::new("ncx")
        .attr("version", "2005-1")
        .attr("xmlns", "http://www.daisy.org/z3986/2005/ncx/")
        .child(head)
        .child(doc_title)
        .child(nav_map)
        .render_document_pretty()
}

/// One `<meta name= content= />` entry in the NCX head.
fn ncx_meta(name: &str, content: &str) -> Element {
    Element::new("meta")
        .attr("name", name)
        .attr("content", content)
}

/// A navigation point for one table-of-contents entry, recursing into its subsections.
fn entry_nav_point(entry: &TocEntry, counter: &mut usize) -> Element {
    let src = format!("text/{}#{}", entry.file, entry.anchor);
    nav_point(counter, &src, &inline_plain(&entry.title), &entry.children)
}

/// Build a navigation point pointing at `src` (relative to the container root), labelled `label`,
/// with `children` nested beneath it. Points are numbered document-wide via `counter`.
fn nav_point(counter: &mut usize, src: &str, label: &str, children: &[TocEntry]) -> Element {
    let id = format!("navPoint-{counter}");
    *counter += 1;
    let mut point = Element::new("navPoint")
        .attr("id", &id)
        .child(Element::new("navLabel").child(Element::new("text").quoted_text(label)))
        .child(Element::new("content").attr("src", src));
    for child in children {
        point.push(entry_nav_point(child, counter));
    }
    point
}
