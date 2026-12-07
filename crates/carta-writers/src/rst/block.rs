//! Block rendering for the reStructuredText writer: paragraphs, headings, lists, quotes, figures, and code blocks.

use carta_ast::{
    Attr, Block, Caption, Format, Inline, ListAttributes, ListNumberDelim, ListNumberStyle,
    MathType, Target, Text, single_block_inlines, slug, to_plain_text,
};

use crate::common::{
    Dimension, attribute_value, display_width, fill_offset, format_length_dimension,
    format_percent_dimension, indent_block, ordered_marker, pad_marker, parse_dimension,
};

use super::State;
use super::inline::{Token, flatten, to_pieces};

/// The directive that opens a heading written below the top level.
const RUBRIC: &str = ".. rubric:: ";

impl State {
    /// Render a paragraph. A paragraph holding a forced line break becomes a line block, one line per
    /// break-separated run: a run of consecutive breaks parts two lines once, and breaks that close
    /// the paragraph add no line, but an opening break keeps an empty first line. One holding display
    /// math is split around each formula into separate paragraphs and `.. math::` directives;
    /// otherwise its inlines are filled to `width`. With `hang`, a space that opens the paragraph is
    /// kept (see [`Self::lay`]).
    pub(super) fn para(&mut self, inlines: &[Inline], width: usize, hang: bool) -> String {
        if inlines
            .iter()
            .any(|inline| matches!(inline, Inline::LineBreak))
        {
            let lines = split_at(inlines, |inline| matches!(inline, Inline::LineBreak));
            let rendered: Vec<String> = lines
                .iter()
                .enumerate()
                .filter(|(index, line)| *index == 0 || !line.is_empty())
                .map(|(_, line)| self.render_line(line, width))
                .collect();
            return rendered.join("\n");
        }
        self.plain(inlines, width, hang)
    }

    /// Render a plain run of inlines, split around any display math like a paragraph (see
    /// [`Self::para_with_math`]) and otherwise filled to `width`.
    pub(super) fn plain(&mut self, inlines: &[Inline], width: usize, hang: bool) -> String {
        if contains_display_math(inlines) {
            let flattened = unwrap_transparent(inlines);
            return self.para_with_math(&flattened, width);
        }
        self.lay(inlines, width, hang)
    }

    /// Render a paragraph that carries display math, splitting it into `.. math::` directives around
    /// the surrounding inline runs. Content that runs straight into a directive, with no space to part
    /// them, keeps an escaped-space marker on that side so it is not read as continuing markup, and a
    /// run parted from the paragraph's first directive by a space opens with one so the flow carries
    /// across the break.
    fn para_with_math(&mut self, inlines: &[Inline], width: usize) -> String {
        enum Piece {
            Math(String),
            Text(String),
        }
        /// A piece with the marker its edges need where they meet a directive.
        struct Part {
            piece: Piece,
            /// What precedes it ends flush against it.
            flush_lead: bool,
            /// What follows it starts flush against it.
            flush_trail: bool,
        }
        const MARKER: &str = "\\ ";
        let spacing = |inline: &Inline| {
            matches!(
                inline,
                Inline::Space | Inline::SoftBreak | Inline::LineBreak
            )
        };
        let mut parts: Vec<Part> = Vec::new();
        let mut start = 0;
        let mut flush_lead = false;
        let mut resumes: Option<usize> = None;
        let mut opened = false;
        for (index, inline) in inlines.iter().enumerate() {
            let Inline::Math(MathType::DisplayMath, tex) = inline else {
                continue;
            };
            let flush_trail = index > start
                && index
                    .checked_sub(1)
                    .and_then(|before| inlines.get(before))
                    .is_some_and(|before| !spacing(before));
            if let Some(segment) = inlines.get(start..index) {
                let text = self.lay(segment, width, false);
                if !text.is_empty() {
                    parts.push(Part {
                        piece: Piece::Text(text),
                        flush_lead,
                        flush_trail,
                    });
                    flush_lead = false;
                }
            }
            parts.push(Part {
                piece: Piece::Math(tex.to_string()),
                flush_lead,
                flush_trail: false,
            });
            if !opened {
                opened = true;
                if matches!(inlines.get(index + 1), Some(Inline::Space)) {
                    resumes = Some(parts.len());
                }
            }
            flush_lead = inlines.get(index + 1).is_some_and(|next| !spacing(next));
            start = index + 1;
        }
        if let Some(segment) = inlines.get(start..) {
            let text = self.lay(segment, width, false);
            if !text.is_empty() {
                parts.push(Part {
                    piece: Piece::Text(text),
                    flush_lead,
                    flush_trail: false,
                });
            }
        }

        let mut rendered: Vec<String> = Vec::new();
        for (index, part) in parts.iter().enumerate() {
            let lead = if part.flush_lead || resumes == Some(index) {
                MARKER
            } else {
                ""
            };
            match &part.piece {
                Piece::Math(tex) => {
                    if !lead.is_empty() {
                        rendered.push(lead.to_owned());
                    }
                    rendered.push(math_directive(tex));
                }
                Piece::Text(text) => {
                    let trail = if part.flush_trail { MARKER } else { "" };
                    rendered.push(format!("{lead}{text}{trail}"));
                }
            }
        }
        rendered.join("\n\n")
    }

    /// Render one line-block line: its inlines filled to the body width, then prefixed with `| ` and
    /// continuation lines indented to match.
    pub(super) fn render_line(&mut self, line: &[Inline], width: usize) -> String {
        let body = self.lay(line, width.saturating_sub(2), true);
        indent_block(&body, "| ", "  ")
    }

    /// Render a heading. At the top level it is a single underlined title line, with forced breaks
    /// inside it turned to spaces and those at its edges dropped; below it, a `.. rubric::` directive
    /// whose text fills to `width` after the directive name, continuing on indented lines and keeping
    /// forced line breaks.
    pub(super) fn header(
        &mut self,
        level: i64,
        attr: &Attr,
        inlines: &[Inline],
        width: usize,
        top: bool,
    ) -> String {
        if !top {
            let pieces = to_pieces(self.tokens(inlines));
            let text = fill_offset(
                &pieces,
                width.saturating_sub(3),
                RUBRIC.len() - 3,
                self.wrap,
            );
            let mut rubric = indent_block(&text, RUBRIC, "   ");
            if !attr.id.is_empty() {
                rubric.push_str("\n   :name: ");
                rubric.push_str(&attr.id);
            }
            return rubric;
        }
        let tokens = self.tokens(inlines);
        let unbroken = |token: &Token| !matches!(token, Token::Hard);
        let start = tokens.iter().position(unbroken).unwrap_or(tokens.len());
        let end = tokens
            .iter()
            .rposition(unbroken)
            .map_or(start, |last| last + 1);
        let kept = tokens.into_iter().take(end).skip(start).collect();
        // An indented title line would read as a block quote; a trailing no-break space is text.
        let line = flatten(kept).trim_start().trim_end_matches(' ').to_owned();
        if line.is_empty() {
            return String::new();
        }
        let underline = heading_char(level).to_string().repeat(display_width(&line));
        let header = format!("{line}\n{underline}");
        if attr.id.is_empty() || attr.id == auto_identifier(inlines) {
            header
        } else {
            let id = if attr.id.starts_with('_') {
                format!("`{}`", attr.id)
            } else {
                attr.id.to_string()
            };
            format!(".. _{id}:\n\n{header}")
        }
    }

    fn item_body(&mut self, item: &[Block], width: usize) -> String {
        self.blank_tail = false;
        let laid = self.blocks_led(item, width, false, true);
        let quote_lead = opens_with_quote(item) || matches!(laid.lead, Some(Block::BlockQuote(_)));
        if !laid.text.is_empty() && !quote_lead && laid.apart {
            format!("\n\n{}", laid.text)
        } else {
            lead_quote_fence(item, laid.lead, laid.text)
        }
    }

    pub(super) fn bullet_list(&mut self, items: &[Vec<Block>], width: usize) -> String {
        let loose = items.iter().any(|item| opens_loosely(item));
        let mut units = Vec::new();
        for item in items {
            let body = self.item_body(item, width.saturating_sub(2));
            units.push((!loose && ends_tight(item), indent_block(&body, "- ", "  ")));
        }
        join_loose_items(units)
    }

    pub(super) fn ordered_list(
        &mut self,
        attrs: &ListAttributes,
        items: &[Vec<Block>],
        width: usize,
    ) -> String {
        // Unstyled lists starting at 1 use the `#` auto-enumerator; an explicit style or later start needs literal numbers.
        let auto_enumerated = attrs.start == 1
            && matches!(attrs.style, ListNumberStyle::DefaultStyle)
            && matches!(attrs.delim, ListNumberDelim::DefaultDelim);
        let markers: Vec<String> = (0..items.len())
            .map(|offset| {
                if auto_enumerated {
                    "#.".to_string()
                } else {
                    ordered_marker(attrs.start, offset, attrs.style, attrs.delim)
                }
            })
            .collect();
        let field = markers.iter().map(|m| m.chars().count()).max().unwrap_or(0) + 1;
        let rest = " ".repeat(field);
        let loose = items.iter().any(|item| opens_loosely(item));
        let mut units = Vec::new();
        for (offset, item) in items.iter().enumerate() {
            let marker = markers.get(offset).cloned().unwrap_or_default();
            let first = pad_marker(&marker, field);
            let body = self.item_body(item, width.saturating_sub(field));
            units.push((
                !loose && ends_tight(item),
                indent_block(&body, &first, &rest),
            ));
        }
        join_loose_items(units)
    }

    pub(super) fn definition_list(
        &mut self,
        items: &[(Vec<Inline>, Vec<Vec<Block>>)],
        width: usize,
    ) -> String {
        let mut groups = Vec::new();
        for (term, definitions) in items {
            let term_line = self.term_line(term);
            let mut def_units = Vec::new();
            for definition in definitions {
                self.blank_tail = false;
                let simple = matches!(definition.as_slice(), [Block::Plain(_)]);
                let laid = self.blocks_led(definition, width.saturating_sub(3), false, false);
                let body = lead_quote_fence(definition, laid.lead, laid.text);
                let indented = if body.is_empty() {
                    String::new()
                } else {
                    indent_block(&body, "   ", "   ")
                };
                def_units.push((simple, indented));
            }
            let group_simple = definitions
                .iter()
                .all(|definition| matches!(definition.as_slice(), [] | [Block::Plain(_)]));
            let bodies = join_loose_items(def_units);
            let group = if term_line.is_empty() {
                bodies
            } else if bodies.is_empty() {
                term_line
            } else {
                format!("{term_line}\n{bodies}")
            };
            groups.push((group_simple, group));
        }
        join_loose_items(groups)
    }

    pub(super) fn figure(
        &mut self,
        attr: &Attr,
        caption: &Caption,
        blocks: &[Block],
        width: usize,
    ) -> String {
        let Some((image_attr, alt, target)) = figure_image(blocks) else {
            let body = self.blocks_to_string(blocks, width.saturating_sub(3), false);
            let caption = self.blocks_to_string(&caption.long, width.saturating_sub(3), false);
            let content = [body, caption]
                .into_iter()
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join("\n\n");
            if content.is_empty() {
                return if attr.id.is_empty() {
                    String::new()
                } else {
                    format!(".. _{}:", attr.id)
                };
            }
            let mut classes = vec!["figure"];
            classes.extend(attr.classes.iter().map(Text::as_str));
            let mut directive = format!(".. container:: {}", classes.join(" "));
            if !attr.id.is_empty() {
                directive.push_str("\n   :name: ");
                directive.push_str(&attr.id);
            }
            return format!("{directive}\n\n{}", indent_block(&content, "   ", "   "));
        };
        let mut directive = format!(".. figure:: {}", target.url);
        if !attr.id.is_empty() {
            directive.push_str("\n   :name: ");
            directive.push_str(&attr.id);
        }
        let alt_text = crate::common::plain_text_with_quotes(alt);
        let alt_text = if alt_text.is_empty() {
            target.title.to_string()
        } else {
            alt_text
        };
        if !alt_text.is_empty() {
            directive.push_str("\n   :alt: ");
            directive.push_str(&alt_text);
        }
        for option in dimension_options(image_attr) {
            directive.push_str("\n   ");
            directive.push_str(&option);
        }
        // Target directives before a caption would turn it into a figure legend.
        self.caption_depth += 1;
        let caption_text = self.blocks_to_string(&caption.long, width.saturating_sub(3), false);
        self.caption_depth -= 1;
        if caption_text.is_empty() {
            directive
        } else {
            format!(
                "{directive}\n\n{}",
                indent_block(&caption_text, "   ", "   ")
            )
        }
    }

    pub(super) fn div(&mut self, attr: &Attr, blocks: &[Block], width: usize) -> String {
        if is_bare_title(attr) {
            return String::new();
        }
        let laid = self.blocks_led(blocks, width.saturating_sub(3), false, false);
        let body = lead_quote_fence(blocks, laid.lead, laid.text);
        let classes = attr.classes.join(" ");
        let mut directive = match attr.classes.first() {
            Some(class) if is_admonition(class) => format!(".. {class}::"),
            _ if classes.is_empty() => ".. container::".to_owned(),
            _ => format!(".. container:: {classes}"),
        };
        if !attr.id.is_empty() {
            directive.push_str("\n   :name: ");
            directive.push_str(&attr.id);
        }
        if body.is_empty() {
            return directive;
        }
        let indented = indent_block(&body, "   ", "   ");
        format!("{directive}\n\n{indented}")
    }
}

/// Whether a list item sets its whole list apart with blank lines between all items: it opens with a
/// block other than plain text or a nested list, or with a nested list that more blocks follow or
/// that is itself set apart.
fn opens_loosely(item: &[Block]) -> bool {
    match item {
        [] | [Block::Plain(_), ..] => false,
        [Block::BulletList(items) | Block::OrderedList(_, items)] => {
            items.iter().any(|nested| opens_loosely(nested))
        }
        _ => true,
    }
}

/// Whether the next item of a list that is not set apart may follow this one on the next line: the
/// item is empty or closes with plain text.
fn ends_tight(item: &[Block]) -> bool {
    matches!(item.last(), None | Some(Block::Plain(_)))
}

/// Whether a container's content opens with a block quote, even one that renders nothing.
fn opens_with_quote(blocks: &[Block]) -> bool {
    matches!(blocks.first(), Some(Block::BlockQuote(_)))
}

/// Join already-rendered list items or definition groups. The gap before each unit depends on the
/// one above it: a single-line unit is followed on the next line, a multi-line unit is followed
/// across a blank line, which merges with blank lines already closing it. Empty units are dropped
/// and do not influence the gap around them.
pub(super) fn join_loose_items(units: Vec<(bool, String)>) -> String {
    let mut out = String::new();
    let mut previous_simple: Option<bool> = None;
    for (simple, text) in units {
        if text.is_empty() {
            continue;
        }
        if let Some(above_is_simple) = previous_simple {
            out.push('\n');
            if !above_is_simple && !out.ends_with("\n\n") {
                out.push('\n');
            }
        }
        out.push_str(&text);
        previous_simple = Some(simple);
    }
    out
}

/// Whether a block quote is fenced off from the block above it by an empty `..` comment.
/// The fence keeps the quote's indentation from reading as a continuation of that block.
/// `after_fence` reports whether such a comment already stands above `previous`, which spares the
/// run a second one.
pub(super) fn fences_quote(previous: &Block, current: &Block, after_fence: bool) -> bool {
    matches!(current, Block::BlockQuote(_)) && needs_quote_fence(previous) && !after_fence
}

/// Append the break between two rendered blocks to `out` and return `text` ready to follow it. A
/// block that ends open (plain text, passthrough) sits one newline above a block that can follow it
/// tightly; otherwise the break is a blank line, which merges with line breaks already closing
/// `out` or opening `text`. `gap` reports an empty block in between that still leaves a blank line.
pub(super) fn join_break<'t>(
    out: &mut String,
    previous: &Block,
    current: &Block,
    gap: bool,
    text: &'t str,
) -> &'t str {
    out.push('\n');
    if !gap && ends_open(previous) && tight_after_plain(current) {
        return text;
    }
    if !out.ends_with("\n\n") {
        out.push('\n');
    }
    text.trim_start_matches('\n')
}

/// Whether a block ends without a blank line of its own: plain text not closed by display math, and
/// reStructuredText passthrough.
fn ends_open(block: &Block) -> bool {
    match block {
        Block::Plain(inlines) => !display_math_edge(inlines, Edge::Close),
        Block::RawBlock(format, _) => is_rst(format),
        _ => false,
    }
}

/// Whether a block that renders nothing still leaves a blank line in the layout: anything but plain
/// text and reStructuredText passthrough.
pub(super) fn leaves_gap(block: &Block) -> bool {
    match block {
        Block::Plain(_) => false,
        Block::RawBlock(format, _) => !is_rst(format),
        _ => true,
    }
}

fn is_rst(format: &Format) -> bool {
    format.0.eq_ignore_ascii_case("rst")
}

/// Prefix an empty `..` comment when an indented container's content opens with a block quote, whose
/// own indentation would otherwise merge into the container's body; `lead` is the first block that
/// rendered. A quote that opens the content but renders nothing still leaves the comment, alone when
/// nothing else renders. Returns `body` unchanged when the content does not begin with a quote.
fn lead_quote_fence(blocks: &[Block], lead: Option<&Block>, body: String) -> String {
    if body.is_empty() {
        if opens_with_quote(blocks) {
            "..".to_owned()
        } else {
            body
        }
    } else if opens_with_quote(blocks) || matches!(lead, Some(Block::BlockQuote(_))) {
        format!("..\n\n{body}")
    } else {
        body
    }
}

/// Whether a block quote placed directly below this block would be misread as a continuation of it,
/// requiring an empty `..` comment between them. True for blocks whose rendering ends in indented,
/// directive-introduced, or passthrough content: quotes, literal, directive and raw blocks, lists,
/// and figures.
fn needs_quote_fence(previous: &Block) -> bool {
    matches!(
        previous,
        Block::BlockQuote(_)
            | Block::CodeBlock(..)
            | Block::BulletList(_)
            | Block::OrderedList(..)
            | Block::DefinitionList(_)
            | Block::Div(..)
            | Block::Table(_)
            | Block::Figure(..)
            | Block::RawBlock(..)
    )
}

/// Whether a block may sit one newline below a block that ends open rather than across a blank
/// line. Lists, rules, and directive-introduced blocks (text that opens with display math among
/// them) require the blank line; flowing text, literal blocks, quotes, headers, line blocks,
/// figures, and passthrough do not.
fn tight_after_plain(block: &Block) -> bool {
    match block {
        Block::Para(inlines) | Block::Plain(inlines) => !display_math_edge(inlines, Edge::Open),
        Block::BlockQuote(_) | Block::Header(..) | Block::LineBlock(_) | Block::Figure(..) => true,
        Block::CodeBlock(attr, _) => code_language(attr).is_none(),
        Block::RawBlock(format, _) => is_rst(format),
        _ => false,
    }
}

/// Whether a list item whose first block is this one must place its marker on a line of its own,
/// pushing the content down past a blank line. True for blocks that introduce their content through a
/// directive or nested marker (rules, raw passthrough, nested lists, containers, highlighted literal
/// blocks, and text that opens with display math), none of which can share the marker's line.
pub(super) fn marker_stands_alone(block: &Block) -> bool {
    match block {
        Block::Para(inlines) | Block::Plain(inlines) => display_math_edge(inlines, Edge::Open),
        Block::HorizontalRule
        | Block::BulletList(_)
        | Block::OrderedList(..)
        | Block::DefinitionList(_)
        | Block::Table(_)
        | Block::Div(..) => true,
        Block::CodeBlock(attr, _) => code_language(attr).is_some(),
        Block::RawBlock(format, _) => !is_rst(format),
        _ => false,
    }
}

/// Whether a class name maps to a standard RST admonition directive.
fn is_admonition(name: &str) -> bool {
    matches!(
        name,
        "attention"
            | "caution"
            | "danger"
            | "error"
            | "hint"
            | "important"
            | "note"
            | "tip"
            | "warning"
            | "admonition"
    )
}

/// Render a display-math formula as a `.. math::` directive. A single-line formula sits on the
/// directive line as is; a formula spanning several lines moves to an indented body, each non-empty
/// line indented by three spaces, with empty lines left empty and trailing ones dropped.
fn math_directive(tex: &str) -> String {
    if !tex.contains('\n') {
        return format!(".. math:: {tex}");
    }
    let mut lines: Vec<String> = tex
        .split('\n')
        .map(|line| {
            if line.is_empty() {
                String::new()
            } else {
                format!("   {line}")
            }
        })
        .collect();
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    format!(".. math::\n\n{}", lines.join("\n"))
}

/// One end of a run of inlines.
#[derive(Clone, Copy)]
enum Edge {
    Open,
    Close,
}

/// Whether the inlines open or close with a `.. math::` directive: display math is the first or last
/// inline past spaces, looking through transparent wrappers. Such a directive needs a blank line on
/// that side.
fn display_math_edge(inlines: &[Inline], edge: Edge) -> bool {
    if !contains_display_math(inlines) {
        return false;
    }
    let flattened = unwrap_transparent(inlines);
    let mut content = flattened
        .iter()
        .filter(|inline| !matches!(inline, Inline::Space | Inline::SoftBreak));
    let end = match edge {
        Edge::Open => content.next(),
        Edge::Close => content.next_back(),
    };
    matches!(end, Some(Inline::Math(MathType::DisplayMath, _)))
}

/// Whether any inline is display math, looking through the transparent wrappers (spans and citations)
/// that the writer renders without their own markup.
fn contains_display_math(inlines: &[Inline]) -> bool {
    inlines.iter().any(|inline| match inline {
        Inline::Math(MathType::DisplayMath, _) => true,
        Inline::Span(_, inner) | Inline::Cite(_, inner) => contains_display_math(inner),
        _ => false,
    })
}

/// Lift the children of transparent wrappers (spans and citations) to the top level so any display
/// math they enclose drives the paragraph's `.. math::` directives directly.
fn unwrap_transparent(inlines: &[Inline]) -> Vec<Inline> {
    let mut out = Vec::new();
    for inline in inlines {
        match inline {
            Inline::Span(_, inner) | Inline::Cite(_, inner) => {
                out.extend(unwrap_transparent(inner));
            }
            other => out.push(other.clone()),
        }
    }
    out
}

/// Whether a `Div` is a bare title wrapper: its only attribute is the single class `title`. Such a
/// wrapper carries a title implied by its surrounding directive, so reStructuredText leaves it
/// unwritten.
fn is_bare_title(attr: &Attr) -> bool {
    attr.id.is_empty()
        && attr.attributes.is_empty()
        && attr.classes.len() == 1
        && attr.classes.first().map(Text::as_str) == Some("title")
}

/// The language class, excluding numbering and literate presentation flags.
fn code_language(attr: &Attr) -> Option<&str> {
    attr.classes
        .iter()
        .map(Text::as_str)
        .find(|class| !matches!(*class, "numberLines" | "literate"))
}

pub(super) fn code_block(attr: &Attr, text: &str) -> String {
    let head = match code_language(attr) {
        Some(language) => {
            let mut head = format!(".. code:: {language}");
            if attr.classes.iter().any(|class| class == "numberLines") {
                head.push_str("\n   :number-lines:");
                if let Some(start) = start_from(attr) {
                    head.push(' ');
                    head.push_str(start);
                }
            }
            head
        }
        None => "::".to_owned(),
    };
    literal_directive(&head, text)
}

/// The line-numbering start value carried by a code block's `startFrom` attribute, if any.
fn start_from(attr: &Attr) -> Option<&str> {
    attr.attributes
        .iter()
        .find(|(key, _)| key == "startFrom")
        .map(|(_, value)| value.as_str())
}

/// Render a raw block: content whose format is `rst` passes through verbatim; any other format is
/// wrapped in a `.. raw::` directive naming that format in lowercase, with `tex` spelled `latex`.
pub(super) fn raw_block(format: &Format, text: &str) -> String {
    if is_rst(format) {
        return text.strip_suffix('\n').unwrap_or(text).to_owned();
    }
    let name = format.0.to_lowercase();
    let name = if name == "tex" { "latex" } else { &name };
    literal_directive(&format!(".. raw:: {name}"), text)
}

/// Render a directive whose body is verbatim text indented three columns under a blank line. Each
/// line of content is indented, blank lines stay empty, and a final line break in the source is
/// dropped; the body keeps any blank lines that remain beyond the two a trailing run would otherwise
/// supply. Content that is empty or only blank lines collapses onto the directive head.
fn literal_directive(head: &str, text: &str) -> String {
    let lines: Vec<String> = text
        .split('\n')
        .map(|line| {
            if line.is_empty() {
                String::new()
            } else {
                format!("   {line}")
            }
        })
        .collect();
    let trailing = lines
        .iter()
        .rev()
        .take_while(|line| line.is_empty())
        .count();
    let kept = lines.len().saturating_sub(trailing);
    let Some(body) = lines.get(..kept) else {
        return head.to_owned();
    };
    if body.is_empty() {
        return format!("{head}{}", "\n".repeat(trailing.saturating_sub(1)));
    }
    format!(
        "{head}\n\n{}{}",
        body.join("\n"),
        "\n".repeat(trailing.saturating_sub(2))
    )
}

/// A figure directive represents a single image that occupies the complete body.
fn figure_image(blocks: &[Block]) -> Option<(&Attr, &[Inline], &Target)> {
    match single_block_inlines(blocks) {
        [Inline::Image(attr, alt, target)] => Some((attr, alt, target)),
        _ => None,
    }
}

/// The `:width:`/`:height:` directive options built from an attribute's `width`/`height` entries.
pub(super) fn dimension_options(attr: &Attr) -> Vec<String> {
    let mut options = Vec::new();
    if let Some(value) = attribute_value(attr, "width")
        && let Some(shown) = show_dimension(value)
    {
        options.push(format!(":width: {shown}"));
    }
    if let Some(value) = attribute_value(attr, "height")
        && let Some(shown) = show_dimension(value)
    {
        options.push(format!(":height: {shown}"));
    }
    options
}

/// Normalize a dimension value: a unitless or pixel value is floored to whole pixels; a percentage
/// keeps its number with at least one decimal; a recognized absolute unit renders with trailing
/// zeros trimmed; anything else is dropped.
pub(super) fn show_dimension(value: &str) -> Option<String> {
    match parse_dimension(value)? {
        Dimension::Pixels(count) => Some(format!("{count}px")),
        Dimension::Percent(magnitude) => Some(format_percent_dimension(magnitude)),
        Dimension::Length(magnitude, unit) => Some(format_length_dimension(magnitude, unit)),
    }
}

/// Derive a header's implicit identifier from its inline text: keep alphanumerics, spaces, and
/// `_`/`-`/`.`; lowercase; collapse whitespace runs into single hyphens; drop everything up to the
/// first letter; fall back to `section` when nothing remains. An explicit identifier equal to this is
/// redundant and need not be emitted as a reference target.
fn auto_identifier(inlines: &[Inline]) -> String {
    let identifier = slug(&to_plain_text(inlines));
    if identifier.is_empty() {
        "section".to_owned()
    } else {
        identifier
    }
}

/// The underline glyph for a heading level.
fn heading_char(level: i64) -> char {
    match level {
        1 => '=',
        2 => '-',
        3 => '~',
        4 => '^',
        5 => '\'',
        _ => ' ',
    }
}

/// Split an inline sequence at each element matching `is_separator`, dropping the separators.
fn split_at(inlines: &[Inline], is_separator: impl Fn(&Inline) -> bool) -> Vec<&[Inline]> {
    let mut segments = Vec::new();
    let mut start = 0;
    for (index, inline) in inlines.iter().enumerate() {
        if is_separator(inline) {
            segments.push(inlines.get(start..index).unwrap_or(&[]));
            start = index + 1;
        }
    }
    segments.push(inlines.get(start..).unwrap_or(&[]));
    segments
}
