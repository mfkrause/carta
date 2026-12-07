//! Inline rendering: styled spans, links, images, math, and footnotes.

use std::cell::RefCell;
use std::fmt::Write as _;

use carta_ast::{Attr, Block, Inline, MathType, QuoteType, Target};
use carta_core::WrapMode;

use crate::common::{
    Indent, IndentScope, Piece, attribute_value, fill_indented, indent_block, label_matches_url,
    plain_text_with_quotes, scope_indents,
};

use super::code::{
    code_block_fallback, highlighted_code_block, highlighted_code_inline, idiomatic_code_inline,
};
use super::escaping::{
    EscapeMode, cross_reference_label, escape, escape_href, escape_path, escape_smart,
    is_passthrough_format,
};
use super::{
    Context, Dialect, block_run, ends_with_literal, header_anchor, heading_layout,
    indent_outside_literals, note_flow, phantom_label,
};

/// Inline pieces and their continuation indentation scopes.
#[derive(Default, Clone)]
pub(super) struct InlineLayout {
    pieces: Vec<Piece>,
    scopes: Vec<IndentScope>,
    indent: usize,
    /// Whether material has been set since the last line break, so a `\\` has a line to end.
    line_has_content: bool,
}

impl InlineLayout {
    pub(super) fn push(&mut self, piece: Piece) {
        self.pieces.push(piece);
    }

    /// Push literal text whose own line breaks continue at the current indent.
    fn push_literal(&mut self, text: String) {
        let text = if self.indent > 0 && text.contains('\n') {
            indent_block(&text, "", &" ".repeat(self.indent))
        } else {
            text
        };
        self.pieces.push(Piece::text(text));
    }

    pub(super) fn append(&mut self, mut other: Self) {
        let offset = self.pieces.len();
        for scope in &mut other.scopes {
            scope.start += offset;
            scope.end += offset;
        }
        self.pieces.extend(other.pieces);
        self.scopes.extend(other.scopes);
    }

    pub(super) fn render(&self, width: usize, wrap: WrapMode) -> String {
        fill_indented(&self.pieces, &self.scopes, width, wrap)
    }

    /// Whether the pieces hold a breakable space, which counts as content even where it prints
    /// nothing.
    pub(super) fn has_space(&self) -> bool {
        self.pieces
            .iter()
            .any(|piece| matches!(piece, Piece::Space | Piece::Soft))
    }

    pub(super) fn flatten(&self) -> String {
        let mut out = String::new();
        for piece in self.flatten_pieces(WrapMode::None) {
            match piece {
                Piece::Text(text) => out.push_str(&text),
                Piece::LineStart(_) => {}
                Piece::Space | Piece::Soft => out.push(' '),
                Piece::Hard => out.push('\n'),
            }
        }
        out
    }

    /// Flatten to literal text, breakable spaces, forced breaks, and the soft breaks `wrap` keeps
    /// as line breaks (any other soft break becomes a space). A line's first text carries the
    /// line's continuation indent; spaces opening a line after a kept soft break do not count as
    /// its first material.
    pub(super) fn flatten_pieces(&self, wrap: WrapMode) -> Vec<Piece> {
        let indents = scope_indents(&self.scopes, self.pieces.len());
        let mut flat = Vec::with_capacity(self.pieces.len());
        let mut line_start = false;
        let mut after_soft = false;
        for (index, piece) in self.pieces.iter().enumerate() {
            match piece {
                Piece::Text(text) if text.is_empty() => {}
                Piece::LineStart(_) => flat.push(piece.clone()),
                Piece::Text(text) => {
                    let indent = indents.get(index).copied().unwrap_or(0);
                    if line_start && indent > 0 && !text.starts_with('\n') {
                        flat.push(Piece::text(format!("{}{text}", " ".repeat(indent))));
                    } else {
                        flat.push(piece.clone());
                    }
                    line_start = text.ends_with('\n');
                    after_soft = false;
                }
                Piece::Soft if wrap == WrapMode::Preserve => {
                    flat.push(Piece::Soft);
                    line_start = true;
                    after_soft = true;
                }
                Piece::Space | Piece::Soft => {
                    flat.push(Piece::Space);
                    line_start &= after_soft;
                }
                Piece::Hard => {
                    flat.push(Piece::Hard);
                    line_start = true;
                    after_soft = false;
                }
            }
        }
        flat
    }

    fn with_indent<T>(&mut self, indent: Indent, work: impl FnOnce(&mut Self) -> T) -> T {
        let previous = self.indent;
        self.indent = indent.apply(previous);
        let index = self.scopes.len();
        self.scopes.push(IndentScope {
            start: self.pieces.len(),
            end: self.pieces.len(),
            indent,
        });
        let result = work(self);
        if let Some(scope) = self.scopes.get_mut(index) {
            scope.end = self.pieces.len();
        }
        self.indent = previous;
        result
    }
}

/// Split inlines into stacked lines at their line breaks. A run of breaks ends one line, and
/// breaks closing the list open no empty last line.
fn line_segments(inlines: &[Inline]) -> Vec<&[Inline]> {
    let is_break = |inline: &Inline| matches!(inline, Inline::LineBreak);
    let mut segments = Vec::new();
    let mut rest = inlines;
    while !rest.is_empty() {
        let end = rest.iter().position(is_break).unwrap_or(rest.len());
        let (segment, tail) = rest.split_at_checked(end).unwrap_or((rest, &[]));
        segments.push(segment);
        let next = tail.iter().position(|inline| !is_break(inline));
        rest = tail.get(next.unwrap_or(tail.len())..).unwrap_or_default();
    }
    segments
}

/// Render an inline list. A thin space separates a quote span's delimiter from a quotation mark
/// that ends the text before it or opens the text after it, so the marks do not run together. Line
/// breaks opening the list fill the empty line instead of ending it.
pub(super) fn push_inlines(
    inlines: &[Inline],
    out: &mut InlineLayout,
    width: usize,
    in_header: bool,
    in_soul: bool,
    context: Context<'_>,
) {
    carta_core::with_stack(|| {
        if context.stacked_lines
            && inlines
                .iter()
                .any(|inline| matches!(inline, Inline::LineBreak))
        {
            let segments = line_segments(inlines);
            if let [segment] = segments.as_slice() {
                push_inlines(segment, out, width, in_header, in_soul, context);
                return;
            }
            out.push(Piece::text("\\vtop{"));
            for segment in segments {
                out.push(Piece::text("\\hbox{\\strut "));
                push_inlines(segment, out, width, in_header, in_soul, context);
                out.push(Piece::text("}"));
            }
            out.push(Piece::text("}"));
            return;
        }
        let mut rest = inlines;
        while let [Inline::LineBreak, tail @ ..] = rest {
            out.push(Piece::text("\\hfill\\break"));
            out.push(Piece::Hard);
            out.line_has_content = true;
            rest = tail;
        }
        let mut previous: Option<&Inline> = None;
        let mut remaining = rest.iter().peekable();
        while let Some(inline) = remaining.next() {
            let next = remaining.peek().copied();
            let quoted = matches!(inline, Inline::Quoted(..));
            if quoted
                && let Some(Inline::Str(text)) = previous
                && text.chars().next_back().is_some_and(is_quotation_mark)
            {
                out.push(Piece::text("\\,"));
            }
            if matches!(inline, Inline::LineBreak) {
                push_line_break(out, next);
            } else {
                push_inline(inline, out, width, in_header, in_soul, context);
            }
            if quoted
                && let Some(Inline::Str(text)) = next
                && text.chars().next().is_some_and(is_quotation_mark)
            {
                out.push(Piece::text("\\,"));
            }
            previous = Some(inline);
        }
    });
}

/// End the current line with `\\`. A line with nothing set on it gets a strut to end, and a
/// non-breaking space opening the next line gets one so the break does not discard it.
fn push_line_break(out: &mut InlineLayout, next: Option<&Inline>) {
    if !out.line_has_content {
        out.push(Piece::text("\\strut "));
    }
    out.push(Piece::text("\\\\"));
    out.push(Piece::Hard);
    out.line_has_content = false;
    if let Some(Inline::Str(text)) = next
        && text.starts_with('\u{a0}')
    {
        out.push(Piece::text("\\strut "));
    }
}

/// Whether a quote span's content opens on a quotation glyph that would fuse with its opening
/// delimiter: a nested quote span or a literal backtick, looking through spans.
fn opens_with_quote(inlines: &[Inline]) -> bool {
    let mut current = inlines;
    loop {
        match current.first() {
            Some(Inline::Span(_, children)) => current = children,
            Some(Inline::Quoted(..)) => return true,
            Some(Inline::Str(text)) => return text.starts_with('`'),
            _ => return false,
        }
    }
}

/// Whether a quote span's content ends on a quotation glyph that would fuse with its closing
/// delimiter: a nested quote span or a straight apostrophe, looking through spans.
fn closes_with_quote(inlines: &[Inline]) -> bool {
    let mut current = inlines;
    loop {
        match current.last() {
            Some(Inline::Span(_, children)) => current = children,
            Some(Inline::Quoted(..)) => return true,
            Some(Inline::Str(text)) => return text.ends_with('\''),
            _ => return false,
        }
    }
}

/// Whether a character is a quotation mark that would visually merge with an adjacent quote span's
/// delimiter. The grave accent is not a quotation mark and is excluded.
fn is_quotation_mark(ch: char) -> bool {
    matches!(
        ch,
        '\u{2018}' | '\u{2019}' | '\u{201C}' | '\u{201D}' | '\'' | '"'
    )
}

#[allow(clippy::too_many_lines)]
fn push_inline(
    inline: &Inline,
    out: &mut InlineLayout,
    width: usize,
    in_header: bool,
    in_soul: bool,
    context: Context<'_>,
) {
    match inline {
        Inline::Str(text) => {
            out.push(Piece::text(escape_smart(
                text,
                EscapeMode::Text,
                context.smart,
            )));
            out.line_has_content = true;
        }
        Inline::Emph(inlines) => {
            wrap_command("\\emph{", inlines, out, width, in_header, in_soul, context);
        }
        Inline::Strong(inlines) => {
            wrap_command(
                "\\textbf{",
                inlines,
                out,
                width,
                in_header,
                in_soul,
                context,
            );
        }
        Inline::Underline(inlines) => {
            wrap_command("\\ul{", inlines, out, width, in_header, true, context);
        }
        Inline::Strikeout(inlines) => {
            wrap_command("\\st{", inlines, out, width, in_header, true, context);
        }
        Inline::Superscript(inlines) => {
            wrap_command(
                "\\textsuperscript{",
                inlines,
                out,
                width,
                in_header,
                in_soul,
                context,
            );
        }
        Inline::Subscript(inlines) => {
            wrap_command(
                "\\textsubscript{",
                inlines,
                out,
                width,
                in_header,
                in_soul,
                context,
            );
        }
        Inline::SmallCaps(inlines) => {
            wrap_command(
                "\\textsc{",
                inlines,
                out,
                width,
                in_header,
                in_soul,
                context,
            );
        }
        Inline::Quoted(kind, inlines) => {
            let (open, close) = match kind {
                QuoteType::SingleQuote => ('\u{2018}', '\u{2019}'),
                QuoteType::DoubleQuote => ('\u{201C}', '\u{201D}'),
            };
            out.push(Piece::text(escape_smart(
                &open.to_string(),
                EscapeMode::Text,
                context.smart,
            )));
            if opens_with_quote(inlines) {
                out.push(Piece::text("\\,"));
            }
            push_inlines(inlines, out, width, in_header, in_soul, context);
            if closes_with_quote(inlines) {
                out.push(Piece::text("\\,"));
            }
            out.push(Piece::text(escape_smart(
                &close.to_string(),
                EscapeMode::Text,
                context.smart,
            )));
        }
        Inline::Cite(_, inlines) => {
            push_inlines(inlines, out, width, in_header, in_soul, context);
        }
        Inline::Code(attr, text) => {
            let rendered = highlighted_code_inline(attr, text, context)
                .or_else(|| idiomatic_code_inline(attr, text, context))
                .unwrap_or_else(|| format!("\\texttt{{{}}}", escape(text, EscapeMode::Code)));
            // `soul` cannot split verbatim or typewriter markup into characters; a box keeps it whole.
            let rendered = if in_soul {
                format!("\\mbox{{{rendered}}}")
            } else if context.in_caption {
                format!("\\protect{rendered}")
            } else {
                rendered
            };
            out.push_literal(rendered);
        }
        Inline::Space => out.push(Piece::Space),
        Inline::SoftBreak => out.push(Piece::Soft),
        Inline::LineBreak => push_line_break(out, None),
        Inline::Math(kind, text) => {
            // `\(…\)`/`\[…\]` are fragile inside character-splitting `soul` commands; dollars survive.
            let rendered = match (kind, in_soul) {
                (MathType::InlineMath, false) => format!("\\({text}\\)"),
                (MathType::DisplayMath, false) => format!("\\[{text}\\]"),
                (MathType::InlineMath, true) => format!("${text}$"),
                (MathType::DisplayMath, true) => format!("$${text}$$"),
            };
            out.push_literal(rendered);
            out.line_has_content = true;
        }
        Inline::RawInline(format, text) => {
            if is_passthrough_format(&format.0, context.dialect) {
                out.push_literal(text.to_string());
                out.line_has_content = true;
            }
        }
        Inline::Link(attr, inlines, target) => {
            push_link(
                attr, inlines, target, out, width, in_header, in_soul, context,
            );
        }
        Inline::Image(attr, inlines, target) => {
            let protect = if in_header { "\\protect" } else { "" };
            out.push(Piece::text(format!(
                "{protect}{}",
                image(attr, inlines, target, context.smart)
            )));
            out.line_has_content = true;
        }
        Inline::Span(attr, inlines) => {
            // Highlighting applies only to a bare mark span; any other attribute keeps a plain group.
            let mark = attr.id.is_empty()
                && attr.attributes.is_empty()
                && matches!(attr.classes.as_slice(), [class] if class == "mark");
            let mut open = if attr.id.is_empty() {
                String::new()
            } else if in_header {
                header_anchor(&attr.id)
            } else {
                phantom_label(&attr.id)
            };
            open.push_str(if mark { "\\hl{" } else { "{" });
            out.push(Piece::text(open));
            push_inlines(inlines, out, width, in_header, in_soul || mark, context);
            out.push(Piece::text("}"));
        }
        Inline::Note(blocks) => {
            note(blocks, out, width, context);
            out.line_has_content = last_block_line_content(blocks, true, context.dialect);
        }
    }
}

fn wrap_command(
    open: &str,
    inlines: &[Inline],
    out: &mut InlineLayout,
    width: usize,
    in_header: bool,
    in_soul: bool,
    context: Context<'_>,
) {
    out.push(Piece::text(open.to_owned()));
    push_inlines(inlines, out, width, in_header, in_soul, context);
    out.push(Piece::text("}"));
}

#[allow(clippy::too_many_arguments)]
fn push_link(
    attr: &Attr,
    inlines: &[Inline],
    target: &Target,
    out: &mut InlineLayout,
    width: usize,
    in_header: bool,
    in_soul: bool,
    context: Context<'_>,
) {
    if !attr.id.is_empty() {
        out.push(Piece::text(if in_header {
            header_anchor(&attr.id)
        } else {
            phantom_label(&attr.id)
        }));
    }
    // Internal references do not need the external-link boxes used inside soul commands.
    if let Some(reference) = target.url.strip_prefix('#') {
        let label = cross_reference_label(reference);
        out.push(Piece::text(if context.dialect.is_slide() {
            format!("\\hyperlink{{{label}}}{{")
        } else {
            format!("\\hyperref[{label}]{{")
        }));
        push_inlines(inlines, out, width, in_header, in_soul, context);
        out.push(Piece::text("}"));
        return;
    }
    // `soul` splits its argument into characters, breaking a hyperlink's box; `\mbox` keeps the link whole.
    let (box_open, box_close) = if in_soul { ("\\mbox{", "}") } else { ("", "") };
    let url = escape_href(&target.url);
    if let [Inline::Str(text)] = inlines
        && label_matches_url(text, &target.url)
        && target.url.is_ascii()
    {
        out.push(Piece::text(format!("{box_open}\\url{{{url}}}{box_close}")));
        return;
    }
    if let [Inline::Str(text)] = inlines
        && let Some(address) = target.url.strip_prefix("mailto:")
        && text == address
    {
        let address = escape_smart(address, EscapeMode::Text, context.smart);
        out.push(Piece::text(format!(
            "{box_open}\\href{{{url}}}{{\\nolinkurl{{{address}}}}}{box_close}"
        )));
        return;
    }
    out.push(Piece::text(format!("{box_open}\\href{{{url}}}{{")));
    push_inlines(inlines, out, width, in_header, in_soul, context);
    out.push(Piece::text(format!("}}{box_close}")));
}

fn image(attr: &Attr, inlines: &[Inline], target: &Target, smart: bool) -> String {
    let svg = is_svg(&target.url);
    let alt_option = if svg || inlines.is_empty() {
        String::new()
    } else {
        format!(
            ",alt={{{}}}",
            escape_smart(&plain_text_with_quotes(inlines), EscapeMode::Text, smart)
        )
    };
    let command = if svg { "includesvg" } else { "includegraphics" };
    let url = escape_path(&target.url);

    let width = attribute_value(attr, "width").and_then(Dimension::parse);
    let height = attribute_value(attr, "height").and_then(Dimension::parse);
    if width.is_none() && height.is_none() {
        return format!("\\pandocbounded{{\\{command}[keepaspectratio{alt_option}]{{{url}}}}}");
    }

    let width_option = match &width {
        Some(dimension) => dimension.render("\\linewidth"),
        None => "\\linewidth".to_owned(),
    };
    let height_option = match &height {
        Some(dimension) => dimension.render("\\textheight"),
        None => "\\textheight".to_owned(),
    };
    let aspect = if width.is_some() && height.is_some() {
        ""
    } else {
        ",keepaspectratio"
    };
    format!("\\{command}[width={width_option},height={height_option}{aspect}{alt_option}]{{{url}}}")
}

/// Whether an image URL names an SVG file, i.e. its path's final extension is `svg`. The extension
/// is the text after the last `.` in the last `/`-delimited segment, so a trailing query string
/// (which is part of the extension under this rule) means the URL is not treated as an SVG.
fn is_svg(url: &str) -> bool {
    let segment = url.rsplit('/').next().unwrap_or(url);
    matches!(segment.rsplit_once('.'), Some((_, ext)) if ext.eq_ignore_ascii_case("svg"))
}

/// A parsed image dimension. A pixel or bare number is expressed in inches at 96 pixels per inch; a
/// percentage is expressed as a fraction of a reference length; any other recognized unit is kept
/// verbatim.
pub(super) enum Dimension {
    Length(String),
    Percent(f64),
}

impl Dimension {
    pub(super) fn parse(value: &str) -> Option<Dimension> {
        let value = value.trim();
        let split = value
            .find(|ch: char| !(ch.is_ascii_digit() || ch == '.'))
            .unwrap_or(value.len());
        let (number, unit) = value.split_at(split);
        let number: f64 = number.parse().ok()?;
        match unit.to_ascii_lowercase().as_str() {
            "" | "px" => Some(Dimension::Length(format!(
                "{}in",
                trim_number(number / 96.0)
            ))),
            "%" => Some(Dimension::Percent(number)),
            "in" | "cm" | "mm" | "pt" | "pc" | "em" => {
                Some(Dimension::Length(format!("{}{unit}", trim_number(number))))
            }
            _ => None,
        }
    }

    pub(super) fn render(&self, reference: &str) -> String {
        match self {
            Dimension::Length(rendered) => rendered.clone(),
            Dimension::Percent(percent) => format!("{}{reference}", trim_number(percent / 100.0)),
        }
    }
}

/// Format a number to at most five fractional digits, dropping trailing zeros.
pub(super) fn trim_number(value: f64) -> String {
    let formatted = format!("{value:.5}");
    formatted
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

/// Whether rendering `inlines` from line state `state` leaves material on the current line.
fn inline_line_content<'a>(
    inlines: impl IntoIterator<Item = &'a Inline>,
    mut state: bool,
    dialect: Dialect,
) -> bool {
    carta_core::with_stack(|| {
        let mut inlines = inlines.into_iter().peekable();
        while inlines
            .next_if(|inline| matches!(inline, Inline::LineBreak))
            .is_some()
        {
            state = true;
        }
        for inline in inlines {
            state = match inline {
                Inline::Str(_) | Inline::Math(..) | Inline::Image(..) => true,
                Inline::RawInline(format, _) => state || is_passthrough_format(&format.0, dialect),
                Inline::LineBreak => false,
                Inline::Note(blocks) => last_block_line_content(blocks, true, dialect),
                Inline::Emph(children)
                | Inline::Underline(children)
                | Inline::Strong(children)
                | Inline::Strikeout(children)
                | Inline::Superscript(children)
                | Inline::Subscript(children)
                | Inline::SmallCaps(children)
                | Inline::Quoted(_, children)
                | Inline::Cite(_, children)
                | Inline::Link(_, children, _)
                | Inline::Span(_, children) => inline_line_content(children, state, dialect),
                Inline::Code(..) | Inline::Space | Inline::SoftBreak => state,
            };
        }
        state
    })
}

/// Whether rendering `blocks` leaves material on the current line, or `state` when there are none.
/// Every block starts a fresh line, so only the last block (or the last part it renders) counts.
fn last_block_line_content(blocks: &[Block], state: bool, dialect: Dialect) -> bool {
    let Some(block) = blocks.last() else {
        return state;
    };
    carta_core::with_stack(|| match block {
        Block::Plain(inlines) | Block::Para(inlines) | Block::Header(_, _, inlines) => {
            inline_line_content(inlines, false, dialect)
        }
        Block::LineBlock(lines) => {
            static LINE_BREAK: Inline = Inline::LineBreak;
            let joined = lines
                .iter()
                .flat_map(|line| std::iter::once(&LINE_BREAK).chain(line))
                .skip(1);
            inline_line_content(joined, false, dialect)
        }
        Block::BlockQuote(children) | Block::Div(_, children) => {
            last_block_line_content(children, false, dialect)
        }
        Block::Figure(_, caption, children) => {
            let state = last_block_line_content(children, false, dialect);
            last_block_line_content(&caption.long, state, dialect)
        }
        Block::BulletList(items) | Block::OrderedList(_, items) => {
            items.iter().fold(false, |state, item| {
                last_block_line_content(item, state, dialect)
            })
        }
        Block::DefinitionList(items) => items.iter().fold(false, |state, (term, definitions)| {
            let state = inline_line_content(term, state, dialect);
            definitions.iter().fold(state, |state, blocks| {
                last_block_line_content(blocks, state, dialect)
            })
        }),
        Block::Table(table) => {
            let state = last_block_line_content(&table.caption.long, false, dialect);
            table
                .head
                .rows
                .iter()
                .chain(
                    table
                        .bodies
                        .iter()
                        .flat_map(|body| body.head.iter().chain(&body.body)),
                )
                .chain(&table.foot.rows)
                .flat_map(|row| &row.cells)
                .fold(state, |state, cell| {
                    last_block_line_content(&cell.content, state, dialect)
                })
        }
        Block::CodeBlock(..) | Block::RawBlock(..) | Block::HorizontalRule => false,
    })
}

enum NoteContent<'a> {
    Inlines(&'a [Inline]),
    /// A sectioning command, which flows from the note's opening like a paragraph, and the line
    /// that lists an unnumbered one in the table of contents.
    Heading(InlineLayout, Option<InlineLayout>),
    Literal(String),
    Code(String),
}

/// A footnote text set after the construct that holds its mark, followed by the texts of the notes
/// nested in it.
pub(super) struct DeferredNote {
    text: String,
    /// The footnote numbers the note and the notes nested in it take.
    numbers: usize,
}

/// The commands that set deferred footnote texts in mark order, joined by `line_break`. The marks
/// stepped the footnote counter, so the texts count up again from the first mark.
pub(super) fn footnote_texts(notes: &[DeferredNote], line_break: &str) -> Option<String> {
    let rewind: usize = notes.split_last()?.1.iter().map(|note| note.numbers).sum();
    let mut out = String::new();
    if rewind > 0 {
        let _ = write!(out, "\\addtocounter{{footnote}}{{-{rewind}}}{line_break}");
    }
    for (index, note) in notes.iter().enumerate() {
        if index > 0 {
            let _ = write!(
                out,
                "{line_break}\\addtocounter{{footnote}}{{1}}{line_break}"
            );
        }
        out.push_str(&note.text);
    }
    Some(out)
}

/// Render a footnote. Under deferred notes only the mark stays in place and the text follows the
/// enclosing note, slide table or figure. Nested notes are numbered depth first.
fn note(blocks: &[Block], out: &mut InlineLayout, base_width: usize, context: Context<'_>) {
    // LaTeX discards a footnote set inside another footnote.
    let nested = RefCell::new(Vec::new());
    let mut text_context: Context<'_> = context;
    text_context.deferred_notes = Some(&nested);
    if let Some(notes) = context.deferred_notes {
        let mut text = InlineLayout::default();
        note_text(
            "\\footnotetext{",
            blocks,
            &mut text,
            base_width,
            text_context,
        );
        let nested = nested.into_inner();
        let mut rendered = text.render(base_width, context.wrap);
        rendered.extend(footnote_texts(&nested, ""));
        let mut notes = notes.borrow_mut();
        // The notes nested in the previous mark's note take the numbers before this mark.
        let skip = notes
            .last()
            .map_or(0, |note| note.numbers.saturating_sub(1));
        if skip > 0 {
            out.push(Piece::text(format!("\\addtocounter{{footnote}}{{{skip}}}")));
        }
        notes.push(DeferredNote {
            text: rendered,
            numbers: 1 + nested.iter().map(|note| note.numbers).sum::<usize>(),
        });
        out.push(Piece::text("\\footnotemark{}"));
        return;
    }
    let opening = match context.dialect {
        Dialect::Article => "\\footnote{",
        Dialect::Slide { .. } => "\\footnote<\\value{beamerpauses}->[frame]{",
    };
    note_text(opening, blocks, out, base_width, text_context);
    if let Some(texts) = footnote_texts(&nested.into_inner(), "") {
        out.push_literal(texts);
    }
}

/// Push a note paragraph's inlines without their trailing spaces, returning whether they held
/// nothing but spaces.
fn push_note_inlines(
    inlines: &[Inline],
    out: &mut InlineLayout,
    width: usize,
    context: Context<'_>,
) -> bool {
    let content_start = out.pieces.len();
    out.line_has_content = false;
    push_inlines(inlines, out, width, false, false, context);
    let blank = out.pieces.get(content_start..).is_some_and(|pieces| {
        !pieces.is_empty()
            && pieces
                .iter()
                .all(|piece| matches!(piece, Piece::Space | Piece::Soft))
    });
    let mut soft_break = false;
    while matches!(out.pieces.last(), Some(Piece::Space | Piece::Soft)) {
        soft_break |=
            matches!(out.pieces.pop(), Some(Piece::Soft)) && context.wrap == WrapMode::Preserve;
    }
    if soft_break && !matches!(out.pieces.last(), Some(Piece::Hard)) {
        out.push(Piece::Soft);
    }
    blank
}

/// A heading inside a note: laid out as a sectioning command, or as its bare text where the
/// heading writes none.
fn note_heading<'a>(
    level: i64,
    attr: &Attr,
    inlines: &'a [Inline],
    width: usize,
    context: Context<'_>,
) -> NoteContent<'a> {
    let layout = heading_layout(level, attr, inlines, width, context.nested());
    layout.map_or(NoteContent::Inlines(inlines), |(text, toc)| {
        NoteContent::Heading(text, toc)
    })
}

/// Appends a note heading's layout, and on the next line the contents entry an unnumbered
/// heading adds.
fn append_heading(out: &mut InlineLayout, layout: InlineLayout, toc: Option<InlineLayout>) {
    out.append(layout);
    if let Some(toc) = toc {
        out.push(Piece::text(format!("\n{}", " ".repeat(out.indent))));
        out.append(toc);
    }
}

/// Render a footnote's text after `opening`, with scoped continuation indentation and literal code
/// at the margin.
fn note_text(
    opening: &str,
    blocks: &[Block],
    out: &mut InlineLayout,
    base_width: usize,
    context: Context<'_>,
) {
    out.push(Piece::text(opening));
    let width = base_width.saturating_sub(2);
    let mut ends_with_code = false;
    let mut blank_after = false;
    out.with_indent(Indent::Add(2), |out| {
        let mut first = true;
        // A block of bare spaces prints nothing but still claims its separating blank line.
        let mut blank_before = false;
        for block in note_flow(blocks, context.note()) {
            let block = block.as_ref();
            let mut run_blank_after = false;
            let part = match block {
                Block::Header(level, attr, inlines) if !context.quoted => {
                    note_heading(*level, attr, inlines, width, context)
                }
                Block::Plain(inlines) | Block::Para(inlines) => NoteContent::Inlines(inlines),
                Block::CodeBlock(attr, text) => NoteContent::Code(
                    highlighted_code_block(attr, text, context)
                        .unwrap_or_else(|| code_block_fallback(attr, text, context, "Verbatim")),
                ),
                _ => {
                    let run = block_run(block, width, context.note().with_enum_depth(0));
                    if run.text.is_empty() {
                        if run.blank_before {
                            blank_before |= first;
                            blank_after = !first;
                        }
                        continue;
                    }
                    blank_before |= first && run.blank_before;
                    run_blank_after = run.blank_after;
                    NoteContent::Literal(run.text)
                }
            };
            if matches!(&part, NoteContent::Code(text) if text.is_empty()) {
                continue;
            }
            let previous_break =
                if !first && matches!(out.pieces.last(), Some(Piece::Soft | Piece::Hard)) {
                    out.pieces.pop()
                } else {
                    None
                };
            let block_start = out.pieces.len();
            let is_code = matches!(part, NoteContent::Code(_));
            let closes_code =
                is_code || matches!(&part, NoteContent::Literal(text) if ends_with_literal(text));
            let separated = !first || blank_before;
            let mut blank = false;
            let append = |out: &mut InlineLayout| {
                if separated {
                    out.push(Piece::text(format!("\n\n{}", " ".repeat(out.indent))));
                }
                let content_start = out.pieces.len();
                match part {
                    NoteContent::Code(text) => out.push(Piece::text(text)),
                    NoteContent::Literal(text) => out.push(Piece::text(indent_outside_literals(
                        &text, out.indent, false,
                    ))),
                    NoteContent::Inlines(inlines) => {
                        blank = push_note_inlines(inlines, out, width, context);
                    }
                    NoteContent::Heading(layout, toc) => append_heading(out, layout, toc),
                }
                out.pieces.get(content_start..).is_some_and(|pieces| {
                    pieces
                        .iter()
                        .any(|piece| !matches!(piece, Piece::Text(text) if text.is_empty()))
                })
            };
            let has_content = if is_code {
                out.with_indent(Indent::Reset, append)
            } else {
                append(out)
            };
            if has_content {
                first = false;
                ends_with_code = closes_code;
                blank_after = run_blank_after;
            } else {
                out.pieces.truncate(block_start);
                if let Some(previous) = previous_break {
                    out.push(previous);
                }
                if blank {
                    blank_before |= first;
                    blank_after = !first;
                }
            }
        }
    });
    if ends_with_code {
        out.push(Piece::text(format!("\n{}", " ".repeat(out.indent))));
    } else if blank_after && !matches!(out.pieces.last(), Some(Piece::Soft | Piece::Hard)) {
        out.push(Piece::text("\n"));
    }
    out.push(Piece::text("}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str) -> Inline {
        Inline::Str(text.into())
    }

    #[test]
    fn line_segments_collapse_break_runs_and_drop_trailing_breaks() {
        let (p, q) = (word("p"), word("q"));
        let segments = |inlines: &[Inline]| -> Vec<Vec<Inline>> {
            line_segments(inlines)
                .into_iter()
                .map(<[Inline]>::to_vec)
                .collect()
        };
        let lb = Inline::LineBreak;
        assert_eq!(
            segments(&[p.clone(), lb.clone(), lb.clone(), q.clone()]),
            vec![vec![p.clone()], vec![q.clone()]]
        );
        assert_eq!(segments(&[p.clone(), lb.clone()]), vec![vec![p.clone()]]);
        assert_eq!(
            segments(&[lb.clone(), lb.clone(), p.clone()]),
            vec![vec![], vec![p]]
        );
        assert_eq!(segments(&[lb]), vec![Vec::<Inline>::new()]);
    }
}
