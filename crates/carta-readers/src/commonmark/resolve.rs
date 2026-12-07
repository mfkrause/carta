//! Block-resolution phase: walk the block-phase IR tree, parse each leaf's raw text through the
//! inline phase, and assemble the final AST blocks: headings with attributes and identifiers,
//! tables with captions, task-list markers, and figure promotion.

use std::cell::Cell;

pub(super) mod macros;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use carta_ast::{
    Alignment, Attr, Block, Caption, Cell as TableCell, ColSpec, ColWidth, Inline, Row, Table,
    TableBody, TableFoot, TableHead,
};
use carta_core::{Extension, Extensions};

use super::attr;
use super::identifiers::HeaderNumbering;
use super::inline::{char_before, parse_inlines};
use super::scan::normalize_label;
use super::{ExampleMap, FootnoteDefs, IrBlock, LinkDef, RefMap, para, plain};
use crate::inline_scan::is_unicode_whitespace;

/// The empty checkbox emitted for an unchecked task-list item (`- [ ]`).
pub(super) const TASK_UNCHECKED: &str = "\u{2610}";
/// The checked checkbox emitted for a checked task-list item (`- [x]`).
pub(super) const TASK_CHECKED: &str = "\u{2612}";

/// Document-level reference context threaded through the inline phase.
///
/// Footnote references resolve only for labels in `defined`. The macro context resolves their
/// bodies in source order; other documents use `by_id`. Inside a definition, a reference becomes
/// empty text. Example references use `examples`.
#[derive(Clone, Copy)]
pub(super) struct RefContext<'a> {
    pub(super) defined: &'a BTreeSet<String>,
    pub(super) by_id: &'a BTreeMap<String, Vec<Block>>,
    pub(super) macros: Option<&'a macros::Context<'a>>,
    pub(super) directory: Option<&'a std::path::Path>,
    pub(super) in_definition: bool,
    /// The markdown dialect, where a backslash-escaped space becomes a non-breaking space, a
    /// superscript or subscript span may not hold an unescaped space, and a code span's content is
    /// stripped of all surrounding whitespace. The strict dialect leaves each of these alone.
    pub(super) markdown: bool,
    pub(super) indent_width: usize,
    pub(super) examples: &'a ExampleMap,
    /// A running count of the citation groups resolved so far. Every `Cite` inline is stamped with
    /// the next value, and all the `Citation` entries inside one group share that number. The count
    /// is threaded across the whole document so the value rises in reading order. A citation nested
    /// in another's affixes advances the count as it is built, so the enclosing group ends up
    /// stamped with the highest number it contains.
    pub(super) cite_count: &'a Cell<i32>,
    /// Remaining work that bracketed citations may spend, shared by every inline parse under this
    /// context. Each bracket's first resolution charges its own length; replaying a memoized
    /// resolution charges the recorded cost of the result it clones. The charges bound the total
    /// citation output, which grows quadratically under deep nesting because every level's
    /// fallback repeats the source beneath it. A bracket that cannot pay stays literal.
    pub(super) cite_budget: &'a Cell<usize>,
}

/// Floor for [`cite_budget_for`]: room for citations nested hundreds of levels deep, far past any
/// hand-written document, at a bounded cost when adversarial nesting spends it.
const MIN_CITE_BUDGET: usize = 1 << 20;

/// Seed for [`RefContext::cite_budget`]. The length term keeps a long document's citations, which
/// resolve disjoint stretches of source, from starving each other; the floor keeps a short one free
/// to nest deeper than any reader would write.
pub(super) fn cite_budget_for(source_len: usize) -> Cell<usize> {
    Cell::new(
        source_len
            .saturating_mul(8)
            .saturating_add(64)
            .max(MIN_CITE_BUDGET),
    )
}

/// One heading's inline parse, cached under its raw (unparsed) content string, keyed with a queue
/// so repeated identical heading text pops its own matching entry rather than reusing one that
/// belongs to a different occurrence.
pub(super) type HeaderParseCache = BTreeMap<String, VecDeque<Vec<Inline>>>;

/// Whether a heading can share its parsed inlines across contexts.
///
/// Headings without `[`, `@`, or `^` have no reference links, notes, citations, or relative link
/// targets. Their inline parse does not depend on reference or source-directory context.
pub(super) fn heading_content_is_context_independent(content: &str) -> bool {
    !content.contains(['[', '@', '^'])
}

/// Resolve the whole document: collect the headings reachable by implicit reference, then each
/// footnote definition's body (where nested references collapse to empty), then the body itself
/// (where references become notes).
#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_document(
    ir: &[IrBlock],
    mut refs: RefMap,
    footnotes: &FootnoteDefs,
    examples: &ExampleMap,
    ext: Extensions,
    markdown: bool,
    indent_width: usize,
    source: &str,
    macros: Option<&macros::Context<'_>>,
) -> Vec<Block> {
    let source_len = source.len();
    if ext.contains(Extension::LatexMacros)
        && source.contains('\\')
        && let Some(blocks) = if let Some(macros) = macros {
            macros.blocks(
                ir,
                &refs,
                footnotes,
                examples,
                ext,
                markdown,
                indent_width,
                source_len,
            )
        } else {
            macros::resolve(
                ir,
                &refs,
                footnotes,
                examples,
                ext,
                markdown,
                indent_width,
                source_len,
                None,
            )
        }
    {
        return blocks;
    }
    let defined: BTreeSet<String> = footnotes.keys().cloned().collect();
    let empty = BTreeMap::new();
    // Separate counts keep pre-parsing from advancing the body's citation numbering.
    let scratch_count = Cell::new(0);
    let body_count = Cell::new(0);
    // Separate budgets likewise, so a pre-parsing pass cannot starve the body's citations.
    let scratch_budget = cite_budget_for(source_len);
    let body_budget = cite_budget_for(source_len);
    // Context-independent headings are parsed once here and reused by the body pass.
    let mut header_parse_cache: HeaderParseCache = BTreeMap::new();
    // Registered up front so a reference resolves to a heading anywhere in the document.
    if ext.contains(Extension::ImplicitHeaderReferences) {
        let probe = RefContext {
            defined: &defined,
            by_id: &empty,
            macros: None,
            directory: None,
            in_definition: false,
            markdown,
            indent_width,
            examples,
            cite_count: &scratch_count,
            cite_budget: &scratch_budget,
        };
        register_header_references(ir, &mut refs, probe, ext, &mut header_parse_cache);
    }
    let in_def = RefContext {
        defined: &defined,
        by_id: &empty,
        macros: None,
        directory: None,
        in_definition: true,
        markdown,
        indent_width,
        examples,
        cite_count: &scratch_count,
        cite_budget: &scratch_budget,
    };
    let by_id: BTreeMap<String, Vec<Block>> = footnotes
        .iter()
        .map(|(key, body)| {
            (
                key.clone(),
                resolve_blocks(body, &refs, in_def, ext, &mut header_parse_cache),
            )
        })
        .collect();
    let top = RefContext {
        defined: &defined,
        by_id: &by_id,
        macros: None,
        directory: None,
        in_definition: false,
        markdown,
        indent_width,
        examples,
        cite_count: &body_count,
        cite_budget: &body_budget,
    };
    let mut blocks = resolve_blocks(ir, &refs, top, ext, &mut header_parse_cache);
    super::identifiers::assign_header_identifiers(&mut blocks, ext, markdown);
    blocks
}

/// Walk the block tree in reading order, registering one reference definition per heading: its
/// source text, normalized like any reference label, paired with a `#id` target. Headings are
/// numbered with the same algorithm that later assigns their `attr` ids, so the two agree. An
/// already-defined label is left untouched, so an explicit definition outranks a heading and, among
/// headings, the first with a given label wins, while every heading still advances the numbering.
fn register_header_references(
    ir: &[IrBlock],
    refs: &mut RefMap,
    notes: RefContext,
    ext: Extensions,
    cache: &mut HeaderParseCache,
) {
    let mut numbering = HeaderNumbering::new(ext, notes.markdown);
    gather_headers(ir, refs, notes, ext, &mut numbering, cache);
}

pub(super) fn gather_headers(
    ir: &[IrBlock],
    refs: &mut RefMap,
    notes: RefContext,
    ext: Extensions,
    numbering: &mut HeaderNumbering,
    cache: &mut HeaderParseCache,
) {
    gather_expanded_headers(ir, refs, notes, ext, numbering, cache, &mut VecDeque::new());
}

fn gather_expanded_headers(
    ir: &[IrBlock],
    refs: &mut RefMap,
    notes: RefContext,
    ext: Extensions,
    numbering: &mut HeaderNumbering,
    cache: &mut HeaderParseCache,
    expanded: &mut VecDeque<Vec<Inline>>,
) {
    carta_core::with_stack(|| {
        gather_headers_nested(ir, refs, notes, ext, numbering, cache, expanded);
    });
}

fn gather_headers_nested(
    ir: &[IrBlock],
    refs: &mut RefMap,
    notes: RefContext,
    ext: Extensions,
    numbering: &mut HeaderNumbering,
    cache: &mut HeaderParseCache,
    expanded: &mut VecDeque<Vec<Inline>>,
) {
    for block in ir {
        // An attribute line's identifier outranks the heading's own.
        let (block, line_id) = match block {
            IrBlock::Attributed(attr, child) => (child.as_ref(), attr.id.as_str()),
            block => (block, ""),
        };
        match block {
            IrBlock::SourceDirectory(directory, child) => {
                let notes = RefContext {
                    directory: Some(directory.as_path()),
                    ..notes
                };
                gather_expanded_headers(
                    std::slice::from_ref(child.as_ref()),
                    refs,
                    notes,
                    ext,
                    numbering,
                    cache,
                    expanded,
                );
            }
            IrBlock::Heading(_, text) => {
                let (content, attr) = split_header_attr(text, ext);
                let inlines = parse_inlines(content, refs, notes, ext);
                let expanded_inlines = expanded.pop_front();
                let explicit = if line_id.is_empty() {
                    &attr.id
                } else {
                    line_id
                };
                let id = numbering.id_for(explicit, expanded_inlines.as_ref().unwrap_or(&inlines));
                refs.entry(normalize_label(content)).or_insert(LinkDef {
                    directory: None,
                    url: format!("#{id}"),
                    title: String::new(),
                    attr: Attr::default(),
                });
                if ext.contains(Extension::MmdHeaderIdentifiers)
                    && let Some((_, label)) = split_mmd_header_id(text)
                    && !label.trim().is_empty()
                {
                    refs.entry(normalize_label(label)).or_insert(LinkDef {
                        directory: None,
                        url: format!("#{id}"),
                        title: String::new(),
                        attr: Attr::default(),
                    });
                }
                if heading_content_is_context_independent(content) {
                    cache
                        .entry(content.to_owned())
                        .or_default()
                        .push_back(inlines);
                }
            }
            IrBlock::Div(_, children) | IrBlock::BlockQuote(children) => {
                gather_expanded_headers(children, refs, notes, ext, numbering, cache, expanded);
            }
            IrBlock::BulletList(items) | IrBlock::OrderedList(_, items) => {
                for item in items {
                    gather_expanded_headers(item, refs, notes, ext, numbering, cache, expanded);
                }
            }
            IrBlock::DefinitionList(items) => {
                for item in items {
                    for definition in &item.definitions {
                        gather_expanded_headers(
                            definition, refs, notes, ext, numbering, cache, expanded,
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

fn resolve_inlines(text: &str, refs: &RefMap, notes: RefContext, ext: Extensions) -> Vec<Inline> {
    let mut inlines = parse_inlines(text, refs, notes, ext);
    if let Some(macros) = notes.macros {
        macros.inlines(&mut inlines);
    }
    inlines
}

fn resolve_blocks(
    ir: &[IrBlock],
    refs: &RefMap,
    notes: RefContext,
    ext: Extensions,
    cache: &mut HeaderParseCache,
) -> Vec<Block> {
    let mut out = Vec::with_capacity(ir.len());
    for block in ir {
        resolve_block(block, refs, notes, ext, cache, &mut out);
    }
    out
}

pub(super) fn resolve_block(
    block: &IrBlock,
    refs: &RefMap,
    notes: RefContext,
    ext: Extensions,
    cache: &mut HeaderParseCache,
    out: &mut Vec<Block>,
) {
    carta_core::with_stack(|| {
        resolve_block_nested(block, refs, notes, ext, cache, out);
    });
}

fn resolve_block_nested(
    block: &IrBlock,
    refs: &RefMap,
    notes: RefContext,
    ext: Extensions,
    cache: &mut HeaderParseCache,
    out: &mut Vec<Block>,
) {
    match block {
        IrBlock::SourceDirectory(directory, child) => {
            let notes = RefContext {
                directory: Some(directory.as_path()),
                ..notes
            };
            resolve_block(child, refs, notes, ext, cache, out);
        }
        IrBlock::Para(text) => {
            let inlines = resolve_inlines(text, refs, notes, ext);
            out.push(para_or_figure(inlines, ext));
        }
        IrBlock::Plain(text) => out.push(plain(resolve_inlines(text, refs, notes, ext))),
        IrBlock::Heading(level, text) => {
            let (content, attr) = split_header_attr(text, ext);
            let mut inlines = if heading_content_is_context_independent(content) {
                cache
                    .get_mut(content)
                    .and_then(VecDeque::pop_front)
                    .unwrap_or_else(|| parse_inlines(content, refs, notes, ext))
            } else {
                parse_inlines(content, refs, notes, ext)
            };
            if let Some(macros) = notes.macros {
                macros.inlines(&mut inlines);
            }
            out.push(Block::Header(i64::from(*level), Box::new(attr), inlines));
        }
        IrBlock::CodeBlock(attr, text) => out.push(Block::CodeBlock(
            Box::new(attr.clone()),
            text.as_str().into(),
        )),
        IrBlock::RawHtml(text) => {
            // Markdown dialect without `raw_html`: the block degrades to a paragraph of its text.
            if notes.markdown && !ext.contains(Extension::RawHtml) {
                out.push(Block::Para(resolve_inlines(text, refs, notes, ext)));
            } else {
                out.push(Block::RawBlock(
                    carta_ast::Format("html".into()),
                    text.clone().into(),
                ));
            }
        }
        IrBlock::RawBlock(format, text) => out.push(resolve_raw_block(format, text, notes)),
        IrBlock::FootnoteDefinition(label) => {
            if let Some(macros) = notes.macros {
                macros.definition(label, refs, notes, ext);
            }
        }
        IrBlock::ThematicBreak => out.push(Block::HorizontalRule),
        IrBlock::Attributed(attr, child) => {
            let blocks = resolve_blocks(std::slice::from_ref(child), refs, notes, ext, cache);
            attach_block_attributes(attr.clone(), blocks, out);
        }
        IrBlock::Div(attr, children) => {
            out.push(Block::Div(
                Box::new(attr.clone()),
                resolve_blocks(children, refs, notes, ext, cache),
            ));
        }
        IrBlock::BlockQuote(children) => {
            out.push(Block::BlockQuote(resolve_blocks(
                children, refs, notes, ext, cache,
            )));
        }
        IrBlock::LineBlock(lines) => out.push(Block::LineBlock(
            lines
                .iter()
                .map(|line| resolve_inlines(line, refs, notes, ext))
                .collect(),
        )),
        IrBlock::DefinitionList(items) => {
            out.push(resolve_definition_list(items, refs, notes, ext, cache));
        }
        IrBlock::BulletList(items) => resolve_bullet_list(items, refs, notes, ext, cache, out),
        IrBlock::OrderedList(attrs, items) => out.push(Block::OrderedList(
            attrs.clone(),
            items
                .iter()
                .map(|i| resolve_blocks(i, refs, notes, ext, cache))
                .collect(),
        )),
        IrBlock::Table {
            alignments,
            header,
            rows,
            caption,
            attr,
        } => out.push(resolve_table(
            alignments,
            header,
            rows,
            caption.as_ref(),
            attr,
            refs,
            notes,
            ext,
        )),
        IrBlock::GridTable(table) => out.push(resolve_grid_table(table, refs, notes, ext)),
        IrBlock::TextTable(table) => out.push(resolve_text_table(table, refs, notes, ext)),
    }
}

/// Push `blocks`, giving the first the attributes of the attribute line before it: a header, code
/// block, table, or div takes them ahead of its own; any other block is wrapped in a div flagged
/// `wrapper`. With no block, the attributes are dropped.
fn attach_block_attributes(mut attr: Attr, blocks: Vec<Block>, out: &mut Vec<Block>) {
    let mut blocks = blocks.into_iter();
    let Some(mut block) = blocks.next() else {
        return;
    };
    let own = match &mut block {
        Block::Header(_, own, _) | Block::CodeBlock(own, _) | Block::Div(own, _) => {
            Some(own.as_mut())
        }
        Block::Table(table) => Some(&mut table.attr),
        _ => None,
    };
    if let Some(own) = own {
        attr::merge(&mut attr, std::mem::take(own));
        *own = attr;
        out.push(block);
    } else {
        out.push(Block::Div(Box::new(attr::wrapper(attr)), vec![block]));
    }
    out.extend(blocks);
}

fn resolve_definition_list(
    items: &[super::IrDefItem],
    refs: &RefMap,
    notes: RefContext,
    ext: Extensions,
    cache: &mut HeaderParseCache,
) -> Block {
    Block::DefinitionList(
        items
            .iter()
            .map(|item| {
                let term_notes = RefContext {
                    directory: item
                        .directory
                        .as_deref()
                        .map(std::path::PathBuf::as_path)
                        .or(notes.directory),
                    ..notes
                };
                let term = resolve_inlines(&item.term, refs, term_notes, ext);
                let definitions = item
                    .definitions
                    .iter()
                    .map(|blocks| resolve_blocks(blocks, refs, notes, ext, cache))
                    .collect();
                (term, definitions)
            })
            .collect(),
    )
}

fn resolve_raw_block(format: &carta_ast::Format, text: &str, notes: RefContext) -> Block {
    if format.0 == macros::SOURCE {
        let text = notes
            .macros
            .map_or_else(|| text.to_owned(), |macros| macros.raw(text));
        Block::RawBlock(carta_ast::Format("tex".into()), text.into())
    } else {
        Block::RawBlock(format.clone(), text.into())
    }
}

/// Rewrite an image-only paragraph into a `Figure` when `implicit_figures` is enabled.
///
/// The trigger is exact: the paragraph's sole inline is an `Image` whose alt-text list is
/// non-empty. The image's identifier is hoisted onto the figure; its classes and key/value
/// attributes stay on the image. The caption is a clone of the alt inlines wrapped in a `Plain`,
/// and the image (with its id cleared) is preserved verbatim in the figure body. Anything else
/// (extra inlines, an empty alt, a link- or emphasis-wrapped image) stays an ordinary paragraph.
fn para_or_figure(inlines: Vec<Inline>, ext: Extensions) -> Block {
    if !ext.contains(Extension::ImplicitFigures) {
        return para(inlines);
    }
    let one: Result<[Inline; 1], Vec<Inline>> = inlines.try_into();
    match one.map(|[inline]| [inline.into_parts()]) {
        Ok([carta_ast::InlineParts::Image(mut attr, alt, target)]) if !alt.is_empty() => {
            let figure_attr = Attr {
                id: std::mem::take(&mut attr.id),
                classes: Vec::new(),
                attributes: Vec::new(),
            };
            let caption = Caption {
                short: None,
                long: vec![Block::Plain(alt.clone())],
            };
            let image = Inline::Image(attr, alt, target);
            Block::Figure(
                Box::new(figure_attr),
                Box::new(caption),
                vec![Block::Plain(vec![image])],
            )
        }
        Ok([only]) => para(vec![only.into()]),
        Err(inlines) => para(inlines),
    }
}

/// Build a pipe table: column specs from the alignments, the header in a single-row `TableHead`,
/// and the body rows in one `TableBody`. Every cell's trimmed text parses into inlines wrapped in a
/// single `Plain`; an empty cell carries no blocks. A caption, when present, is inline markdown
/// wrapped in a `Plain`; footers, widths, spans, and row-head columns are the empty defaults.
// Pipe tables carry their shape as loose fields, unlike grid/text tables.
#[allow(clippy::too_many_arguments)]
fn resolve_table(
    alignments: &[Alignment],
    header: &[String],
    rows: &[Vec<String>],
    caption: Option<&super::IrCaption>,
    attr: &Attr,
    refs: &RefMap,
    notes: RefContext,
    ext: Extensions,
) -> Block {
    let col_specs = alignments
        .iter()
        .map(|align| ColSpec {
            align: align.clone(),
            width: ColWidth::ColWidthDefault,
        })
        .collect();
    let make_row = |cells: &[String]| Row {
        attr: Attr::default(),
        cells: cells
            .iter()
            .map(|text| make_cell(text, refs, notes, ext))
            .collect(),
    };
    let early_caption = caption
        .filter(|caption| caption.before)
        .map(|caption| make_caption(caption, refs, notes, ext));
    let head = vec![make_row(header)];
    let body = rows.iter().map(|cells| make_row(cells)).collect();
    let caption = early_caption.unwrap_or_else(|| {
        caption.map_or_else(Caption::default, |caption| {
            make_caption(caption, refs, notes, ext)
        })
    });
    Block::Table(Box::new(Table {
        attr: attr.clone(),
        caption,
        col_specs,
        head: TableHead {
            attr: Attr::default(),
            rows: head,
        },
        bodies: vec![TableBody {
            attr: Attr::default(),
            row_head_columns: 0,
            head: Vec::new(),
            body,
        }],
        foot: TableFoot::default(),
    }))
}

/// Build a table caption from its text. Caption text that parses to nothing (an attribute-only or
/// bare caption line) yields an empty block list, not a `Plain` wrapping an empty inline list.
fn make_caption(
    caption: &super::IrCaption,
    refs: &RefMap,
    notes: RefContext,
    ext: Extensions,
) -> Caption {
    let notes = RefContext {
        directory: caption
            .directory
            .as_deref()
            .map(std::path::PathBuf::as_path)
            .or(notes.directory),
        ..notes
    };
    let inlines = resolve_inlines(&caption.text, refs, notes, ext);
    Caption {
        short: None,
        long: if inlines.is_empty() {
            Vec::new()
        } else {
            vec![Block::Plain(inlines)]
        },
    }
}

/// Build one table cell: its text's inlines wrapped in a `Plain`, or an empty block list when the
/// text parses to nothing (an empty or whitespace-only cell, or a lone attribute block).
fn make_cell(text: &str, refs: &RefMap, notes: RefContext, ext: Extensions) -> TableCell {
    let inlines = resolve_inlines(text, refs, notes, ext);
    let content = if inlines.is_empty() {
        Vec::new()
    } else {
        vec![Block::Plain(inlines)]
    };
    TableCell {
        attr: Attr::default(),
        align: Alignment::AlignDefault,
        row_span: 1,
        col_span: 1,
        content,
    }
}

/// Build a grid table: column specs carry the per-column alignment and fractional width; the header
/// rows form the `TableHead` and the body rows a single `TableBody`. Each cell's raw text parses as
/// block content. A caption, when present, is inline markdown wrapped in a `Plain`.
fn resolve_grid_table(
    table: &super::grid::GridTable,
    refs: &RefMap,
    notes: RefContext,
    ext: Extensions,
) -> Block {
    let col_specs = table
        .columns
        .iter()
        .map(|column| ColSpec {
            align: column.align.clone(),
            width: ColWidth::ColWidth(column.width),
        })
        .collect();
    let make_row = |row: &super::grid::Row| Row {
        attr: Attr::default(),
        cells: row
            .cells
            .iter()
            .map(|cell| make_grid_cell(cell, ext, notes))
            .collect(),
    };
    let early_caption = table
        .caption
        .as_ref()
        .filter(|caption| caption.before)
        .map(|caption| make_caption(caption, refs, notes, ext));
    let head = table.head.iter().map(make_row).collect();
    let body = table.body.iter().map(make_row).collect();
    let foot = table.foot.iter().map(make_row).collect();
    let caption = early_caption.unwrap_or_else(|| {
        table
            .caption
            .as_ref()
            .map_or_else(Caption::default, |caption| {
                make_caption(caption, refs, notes, ext)
            })
    });
    Block::Table(Box::new(Table {
        attr: table.attr.clone(),
        caption,
        col_specs,
        head: TableHead {
            attr: Attr::default(),
            rows: head,
        },
        bodies: vec![TableBody {
            attr: Attr::default(),
            row_head_columns: 0,
            head: Vec::new(),
            body,
        }],
        foot: TableFoot {
            attr: Attr::default(),
            rows: foot,
        },
    }))
}

/// Build a dash-ruled table: column specs carry per-column alignment and, when the ruling fixed
/// them, fractional widths; an optional header row forms the `TableHead` and the body rows a single
/// `TableBody`. Each cell's raw text parses as inline content wrapped in a `Plain`, with embedded
/// line breaks becoming soft breaks. A caption, when present, is inline markdown wrapped in a
/// `Plain`.
fn resolve_text_table(
    table: &super::texttable::TextTable,
    refs: &RefMap,
    notes: RefContext,
    ext: Extensions,
) -> Block {
    let col_specs = table
        .columns
        .iter()
        .map(|column| ColSpec {
            align: column.align.clone(),
            width: match column.width {
                Some(width) => ColWidth::ColWidth(width),
                None => ColWidth::ColWidthDefault,
            },
        })
        .collect();
    let make_row = |row: &super::texttable::Row| {
        let notes = RefContext {
            directory: row
                .directory
                .as_deref()
                .map(std::path::PathBuf::as_path)
                .or(notes.directory),
            ..notes
        };
        Row {
            attr: Attr::default(),
            cells: row
                .cells
                .iter()
                .map(|text| make_cell(text, refs, notes, ext))
                .collect(),
        }
    };
    let early_caption = table
        .caption
        .as_ref()
        .filter(|caption| caption.before)
        .map(|caption| make_caption(caption, refs, notes, ext));
    let head_rows = table.head.iter().map(make_row).collect();
    let body = table.body.iter().map(make_row).collect();
    let caption = early_caption.unwrap_or_else(|| {
        table
            .caption
            .as_ref()
            .map_or_else(Caption::default, |caption| {
                make_caption(caption, refs, notes, ext)
            })
    });
    Block::Table(Box::new(Table {
        attr: table.attr.clone(),
        caption,
        col_specs,
        head: TableHead {
            attr: Attr::default(),
            rows: head_rows,
        },
        bodies: vec![TableBody {
            attr: Attr::default(),
            row_head_columns: 0,
            head: Vec::new(),
            body,
        }],
        foot: TableFoot::default(),
    }))
}

/// Build one grid-table cell, parsing its raw text into block content (tight cells demote their
/// paragraphs to `Plain`).
fn make_grid_cell(cell: &super::grid::Cell, ext: Extensions, notes: RefContext) -> TableCell {
    TableCell {
        attr: Attr::default(),
        align: Alignment::AlignDefault,
        row_span: 1,
        col_span: 1,
        content: super::parse_table_cell(
            &cell.text,
            cell.tight,
            ext,
            notes.markdown,
            notes.indent_width,
            notes.macros,
            notes.directory,
        ),
    }
}

/// Resolve a bullet list, applying the `task_lists` transform when enabled.
///
/// With `task_lists` on, a leading `[ ]`/`[x]`/`[X]` marker on an item's first leaf block becomes a
/// checkbox character. `CommonMark` partitions consecutive task and non-task items into separate
/// lists; the Markdown dialect keeps the original list together.
fn resolve_bullet_list(
    items: &[Vec<IrBlock>],
    refs: &RefMap,
    notes: RefContext,
    ext: Extensions,
    cache: &mut HeaderParseCache,
    out: &mut Vec<Block>,
) {
    let task_lists = ext.contains(Extension::TaskLists);
    let mut run: Vec<Vec<Block>> = Vec::new();
    let mut run_is_task: Option<bool> = None;

    for item in items {
        let marker = if task_lists {
            item.iter()
                .find(|block| !matches!(block, IrBlock::FootnoteDefinition(_)))
                .and_then(task_marker_block)
        } else {
            None
        };
        let is_task = marker.is_some();
        if !notes.markdown && run_is_task.is_some_and(|previous| previous != is_task) {
            out.push(Block::BulletList(std::mem::take(&mut run)));
        }
        run_is_task = Some(is_task);
        run.push(resolve_item(item, marker.as_ref(), refs, notes, ext, cache));
    }
    if !run.is_empty() {
        out.push(Block::BulletList(run));
    }
}

/// Resolve a single list item's blocks, substituting `marker` (a first block whose task marker has
/// already been rewritten) for the item's original first block when present.
fn resolve_item(
    item: &[IrBlock],
    marker: Option<&IrBlock>,
    refs: &RefMap,
    notes: RefContext,
    ext: Extensions,
    cache: &mut HeaderParseCache,
) -> Vec<Block> {
    let mut out = Vec::new();
    let mut first = true;
    for block in item {
        if matches!(block, IrBlock::FootnoteDefinition(_)) {
            resolve_block(block, refs, notes, ext, cache, &mut out);
        } else {
            let block = if first {
                first = false;
                marker.unwrap_or(block)
            } else {
                block
            };
            resolve_block(block, refs, notes, ext, cache, &mut out);
        }
    }
    out
}

/// If `block` is a leaf paragraph whose text begins with a task-list marker, return a copy with the
/// marker replaced by its checkbox character; otherwise `None`.
fn task_marker_block(block: &IrBlock) -> Option<IrBlock> {
    match block {
        IrBlock::SourceDirectory(directory, child) => task_marker_block(child)
            .map(|block| IrBlock::SourceDirectory(std::rc::Rc::clone(directory), Box::new(block))),
        IrBlock::Para(text) => task_marker_replacement(text).map(IrBlock::Para),
        IrBlock::Plain(text) => task_marker_replacement(text).map(IrBlock::Plain),
        _ => None,
    }
}

/// Replace a leading `[ ]`/`[x]`/`[X]` (followed by a space or end of text) with its checkbox,
/// keeping the remainder; `None` if `text` has no such marker.
pub(super) fn task_marker_replacement(text: &str) -> Option<String> {
    let (marker, rest) = text
        .strip_prefix("[ ]")
        .map(|rest| (TASK_UNCHECKED, rest))
        .or_else(|| text.strip_prefix("[x]").map(|rest| (TASK_CHECKED, rest)))
        .or_else(|| text.strip_prefix("[X]").map(|rest| (TASK_CHECKED, rest)))?;
    if rest.is_empty() || rest.starts_with(' ') {
        Some(format!("{marker}{rest}"))
    } else {
        None
    }
}

/// Split a trailing attribute block off a heading's text when header attributes are enabled,
/// returning the content to parse as inlines and the heading's attribute. The block must be the
/// last non-blank run on the line (`# Title {#id .cls}`); an empty block (`{}`) is left in the text.
/// When `mmd_header_identifiers` is on and no attribute block is present, a trailing `[id]` label is
/// taken as the identifier instead.
pub(super) fn split_header_attr(text: &str, ext: Extensions) -> (&str, Attr) {
    if ext.contains(Extension::HeaderAttributes) || ext.contains(Extension::Attributes) {
        let trimmed = text.trim_end();
        if trimmed.ends_with('}') {
            for (start, ch) in trimmed.char_indices().rev() {
                if ch != '{' {
                    continue;
                }
                // The block must be set off by whitespace, else it belongs to the preceding word.
                let preceded_by_space =
                    start == 0 || char_before(trimmed, start).is_some_and(is_unicode_whitespace);
                if preceded_by_space
                    && let Some((attr, end)) = attr::parse_attributes_bytes(
                        trimmed,
                        start,
                        !ext.contains(Extension::Attributes),
                    )
                    && end == trimmed.len()
                    && attr::is_non_empty(&attr)
                {
                    let content = text.get(..start).unwrap_or(text).trim_end();
                    return (content, attr);
                }
            }
        }
    }
    if ext.contains(Extension::MmdHeaderIdentifiers)
        && let Some((content, label)) = split_mmd_header_id(text)
    {
        let id: String = label
            .chars()
            .filter(|character| !character.is_whitespace())
            .flat_map(char::to_lowercase)
            .collect();
        return (
            content,
            Attr {
                id: id.into(),
                ..Attr::default()
            },
        );
    }
    (text, Attr::default())
}

/// Split a trailing `[id]` label off a heading's text (`mmd_header_identifiers`), returning the
/// content to keep and the raw label. The label is the last bracket group on the line, its opener
/// reachable without crossing another bracket group's close (so a reference-link tail like
/// `[text][ref]` is not mistaken for it). An empty label is still stripped.
fn split_mmd_header_id(text: &str) -> Option<(&str, &str)> {
    let trimmed = text.trim_end();
    if !trimmed.ends_with(']') {
        return None;
    }
    // The closing `]` is ASCII, so it occupies the final byte of `trimmed`.
    let close = trimmed.len().checked_sub(1)?;
    let mut depth = 0i32;
    let mut open = None;
    for (i, ch) in trimmed.char_indices().rev() {
        match ch {
            ']' => depth += 1,
            '[' => {
                depth -= 1;
                if depth == 0 {
                    open = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let open = open?;
    // A bracket group directly before makes the pair a reference link, not an identifier.
    let mut before = open;
    while let Some(c) = char_before(trimmed, before) {
        if c.is_whitespace() {
            before -= c.len_utf8();
        } else {
            break;
        }
    }
    if char_before(trimmed, before) == Some(']') {
        return None;
    }
    let label = trimmed.get(open + 1..close)?;
    let content = text.get(..open).unwrap_or(text).trim_end();
    Some((content, label))
}
