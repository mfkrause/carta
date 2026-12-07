//! Generate heading identifiers from text and disambiguate repeated identifiers.

use carta_ast::{Attr, Block, Inline, Table, to_plain_text};
use carta_core::{Extension, Extensions};

use crate::heading_ids::{IdRegistry, IdScheme};
use crate::transliterate::ascii_alias_slug;

/// Fill in empty header identifiers across the document in reading order. `markdown` selects the
/// broad Markdown dialect, where `auto_identifiers` is the master switch over numbering.
pub(crate) fn assign_header_identifiers(blocks: &mut [Block], ext: Extensions, markdown: bool) {
    let mut numbering = HeaderNumbering::new(ext, markdown);
    if numbering.scheme.is_none() {
        return;
    }
    walk(blocks, &mut numbering);
}

/// Hands out header identifiers in reading order, applying the active scheme's disambiguation.
///
/// With no auto-identifier algorithm enabled, a header keeps the id it was written with (an explicit
/// `{#id}`, or empty).
pub(crate) struct HeaderNumbering {
    scheme: Option<IdScheme>,
    /// The broad Markdown dialect, which disambiguates every slug shape with the native strategy.
    markdown: bool,
    ascii: bool,
    registry: IdRegistry,
}

impl HeaderNumbering {
    pub(crate) fn new(ext: Extensions, markdown: bool) -> Self {
        Self {
            scheme: IdScheme::select(ext, markdown),
            markdown,
            ascii: ext.contains(Extension::AsciiIdentifiers),
            registry: IdRegistry::default(),
        }
    }

    /// The id for the next header in reading order: an explicit id is kept (and reserved so later
    /// derived ids avoid it); otherwise one is derived from the header text. Advances disambiguation
    /// state on every call, so an unchanged sequence of calls always yields the same identifiers.
    pub(crate) fn id_for(&mut self, explicit_id: &str, inlines: &[Inline]) -> String {
        let Some(scheme) = self.scheme else {
            return explicit_id.to_owned();
        };
        if explicit_id.is_empty() {
            let gfm = matches!(scheme, IdScheme::Gfm);
            let text = if self.ascii {
                ascii_alias_slug(&alias_text(inlines, self.markdown), gfm)
            } else if gfm {
                alias_text(inlines, self.markdown)
            } else {
                to_plain_text(inlines)
            };
            if self.markdown {
                self.registry.assign_markdown(scheme, &text)
            } else {
                self.registry.assign(scheme, &text)
            }
        } else {
            if self.markdown {
                self.registry.reserve_native(explicit_id);
            } else {
                self.registry.reserve(scheme, explicit_id);
            }
            explicit_id.to_owned()
        }
    }
}

/// The plain text of `inlines` with emoji spelled as shortnames: an emoji span gives the name it
/// was written with, any other emoji its last shortname. In the broad Markdown dialect only emoji in
/// plain text are spelled out; code, math and span names stay as written.
fn alias_text(inlines: &[Inline], markdown: bool) -> String {
    let mut out = String::new();
    let mut pending = vec![inlines.iter()];
    while let Some(inlines) = pending.last_mut() {
        let Some(inline) = inlines.next() else {
            pending.pop();
            continue;
        };
        match inline {
            Inline::Str(text) if markdown => out.push_str(&crate::emoji::to_aliases(text)),
            Inline::Str(text) | Inline::Code(_, text) | Inline::Math(_, text) => out.push_str(text),
            Inline::Space | Inline::SoftBreak | Inline::LineBreak => out.push(' '),
            Inline::Span(attr, xs) => match emoji_name(attr) {
                Some(name) => out.push_str(name),
                None => pending.push(xs.iter()),
            },
            Inline::Emph(xs)
            | Inline::Underline(xs)
            | Inline::Strong(xs)
            | Inline::Strikeout(xs)
            | Inline::Superscript(xs)
            | Inline::Subscript(xs)
            | Inline::SmallCaps(xs)
            | Inline::Quoted(_, xs)
            | Inline::Cite(_, xs)
            | Inline::Link(_, xs, _)
            | Inline::Image(_, xs, _) => pending.push(xs.iter()),
            Inline::RawInline(..) | Inline::Note(_) => {}
        }
    }
    if markdown {
        out
    } else {
        crate::emoji::to_aliases(&out)
    }
}

/// The shortname of a span shaped exactly like a written emoji: class `emoji` and a lone
/// `data-emoji` attribute, with no id.
fn emoji_name(attr: &Attr) -> Option<&str> {
    match (attr.classes.as_slice(), attr.attributes.as_slice()) {
        ([class], [(key, name)])
            if attr.id.is_empty() && class == "emoji" && key == "data-emoji" =>
        {
            Some(name.as_str())
        }
        _ => None,
    }
}

fn walk(blocks: &mut [Block], numbering: &mut HeaderNumbering) {
    carta_core::with_stack(|| {
        walk_nested(blocks, numbering);
    });
}

fn walk_nested(blocks: &mut [Block], numbering: &mut HeaderNumbering) {
    for block in blocks {
        match block {
            Block::Header(_, attr, inlines) => {
                attr.id = numbering.id_for(&attr.id, inlines).into();
            }
            Block::BlockQuote(children)
            | Block::Div(_, children)
            | Block::Figure(_, _, children) => walk(children, numbering),
            Block::BulletList(items) | Block::OrderedList(_, items) => {
                for item in items {
                    walk(item, numbering);
                }
            }
            Block::DefinitionList(items) => {
                for (_, definitions) in items {
                    for definition in definitions {
                        walk(definition, numbering);
                    }
                }
            }
            Block::Table(table) => walk_table(table, numbering),
            _ => {}
        }
    }
}

fn walk_table(table: &mut Table, numbering: &mut HeaderNumbering) {
    let body_rows = table
        .bodies
        .iter_mut()
        .flat_map(|body| body.head.iter_mut().chain(body.body.iter_mut()));
    let rows = table
        .head
        .rows
        .iter_mut()
        .chain(body_rows)
        .chain(table.foot.rows.iter_mut());
    for row in rows {
        for cell in &mut row.cells {
            walk(&mut cell.content, numbering);
        }
    }
}
