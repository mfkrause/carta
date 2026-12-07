//! Free helper functions for the `AsciiDoc` writer: escaping, image and table markup, and small predicates.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use carta_ast::{
    Alignment, Attr, Block, Cell, ColWidth, Inline, ListAttributes, ListNumberStyle, MathType,
    QuoteType, Table, Target, Text, slug,
};

use carta_core::WrapMode;

use crate::common::{
    Dimension, Piece, attribute_value, clean_prefix_len, dimension_pixels,
    format_percent_dimension, is_roman_numeral, is_uri_scheme, parse_dimension,
};

/// The URI scheme of a URL: the lowercase run before the first `:`, when that run is a valid scheme
/// (a letter followed by letters, digits, `+`, `-`, or `.`).
pub(super) fn url_scheme(url: &str) -> Option<&str> {
    let colon = url.find(':')?;
    let scheme = url.get(..colon)?;
    is_uri_scheme(scheme).then_some(scheme)
}

/// Whether a scheme is one the format auto-recognizes as a link, so its URL needs no `link:` prefix.
pub(super) fn is_autolink_scheme(scheme: &str) -> bool {
    ["http", "https", "ftp", "irc", "mailto"].contains(&scheme)
}

/// The default identifiers of the headings written so far, which later headings with the same text
/// must step past.
#[derive(Debug, Default)]
pub(super) struct HeadingIds {
    taken: BTreeSet<String>,
    /// Per base, the next suffix to try, so repeated texts take no rescan of earlier suffixes.
    next_suffix: BTreeMap<String, usize>,
}

impl HeadingIds {
    /// Take the default identifier of a heading with `text`: its slug (`section` when that is
    /// empty), or the first of `-1`, `-2`, ... appended to it that no earlier heading took.
    pub(super) fn claim(&mut self, text: &str) -> String {
        let base = slug(text);
        let base = if base.is_empty() {
            "section".to_owned()
        } else {
            base
        };
        if self.taken.insert(base.clone()) {
            return base;
        }
        let suffix = self.next_suffix.entry(base.clone()).or_insert(1);
        loop {
            let candidate = format!("{base}-{suffix}");
            *suffix = suffix.saturating_add(1);
            if self.taken.insert(candidate.clone()) {
                return candidate;
            }
        }
    }
}

/// The name an image without alt text shows: its URL without the file extension, escaped.
pub(super) fn image_fallback_name(target: &Target) -> String {
    escape_text(without_extension(&target.url), false)
}

/// The `image:`/`image::` arguments after the alt text: the title, and the width and height.
pub(super) fn image_options(attr: &Attr, target: &Target) -> Vec<String> {
    let mut parts = Vec::new();
    if !target.title.is_empty() {
        parts.push(format!("title=\"{}\"", target.title));
    }
    match attribute_value(attr, "width").and_then(parse_dimension) {
        Some(Dimension::Percent(percent)) => {
            parts.push(format!("scaledwidth={}", format_percent_dimension(percent)));
        }
        Some(width) => {
            if let Some(pixels) = dimension_pixels(&width) {
                parts.push(format!("width={pixels}"));
            }
        }
        None => {}
    }
    // A relative height has no counterpart in the format and is dropped.
    let height = attribute_value(attr, "height").and_then(parse_dimension);
    if let Some(pixels) = height.as_ref().and_then(dimension_pixels) {
        parts.push(format!("height={pixels}"));
    }
    parts
}

/// A URL without the extension of its last path segment.
fn without_extension(url: &str) -> &str {
    let segment_start = url.rfind('/').map_or(0, |slash| slash + 1);
    match url.rfind('.') {
        Some(dot) if dot >= segment_start => url.get(..dot).unwrap_or(url),
        _ => url,
    }
}

/// The attribute list that opens a span: its id (`#id`) and classes (`.class`) in brackets, or
/// nothing for a lone `mark` class, which the bare delimiters already express. `None` when the span
/// carries neither an id nor a class.
pub(super) fn span_role(attr: &Attr) -> Option<String> {
    if attr.id.is_empty() {
        match attr.classes.as_slice() {
            [] => return None,
            [class] if class.as_str() == "mark" => return Some(String::new()),
            _ => {}
        }
    }
    let mut parts = Vec::new();
    if !attr.id.is_empty() {
        parts.push(format!("#{}", attr.id));
    }
    for class in &attr.classes {
        parts.push(format!(".{class}"));
    }
    Some(format!("[{}]", parts.join(" ")))
}

/// The style label and delimiter line of the block a div's first class names: an admonition or a
/// sidebar.
pub(super) fn labeled_block(attr: &Attr) -> Option<(&'static str, &'static str)> {
    let label = match attr.classes.first()?.as_str() {
        "note" => "NOTE",
        "tip" => "TIP",
        "important" => "IMPORTANT",
        "caution" => "CAUTION",
        "warning" => "WARNING",
        "sidebar" => return Some(("SIDEBAR", "****")),
        _ => return None,
    };
    Some((label, "===="))
}

/// Whether an inline ends in a word, so that formatting right after it needs the unconstrained
/// (doubled) marker: a constrained marker is only recognized at a word boundary.
pub(super) fn ends_word(inline: &Inline) -> bool {
    match inline {
        Inline::Space
        | Inline::SoftBreak
        | Inline::LineBreak
        | Inline::Link(..)
        | Inline::Image(..) => false,
        Inline::Str(text) => text.chars().next_back().is_none_or(is_word_character),
        _ => true,
    }
}

/// Whether an inline starts a word, so that formatting right before it needs the unconstrained
/// marker.
pub(super) fn starts_word(inline: Option<&Inline>) -> bool {
    match inline {
        None | Some(Inline::Space | Inline::SoftBreak | Inline::LineBreak) => false,
        Some(Inline::Str(text)) => text.chars().next().is_none_or(is_word_character),
        Some(_) => true,
    }
}

/// Whether a character continues a word: anything but whitespace and punctuation. Symbols such as
/// `+`, `$` and emoji count as word characters.
fn is_word_character(ch: char) -> bool {
    use unicode_general_category::{GeneralCategory, get_general_category};
    if ch.is_ascii() {
        !ch.is_ascii_whitespace() && !"!\"#%&'()*,-./:;?@[\\]_{}".contains(ch)
    } else {
        !matches!(
            get_general_category(ch),
            GeneralCategory::SpaceSeparator
                | GeneralCategory::ConnectorPunctuation
                | GeneralCategory::DashPunctuation
                | GeneralCategory::OpenPunctuation
                | GeneralCategory::ClosePunctuation
                | GeneralCategory::InitialPunctuation
                | GeneralCategory::FinalPunctuation
                | GeneralCategory::OtherPunctuation
        )
    }
}

/// Whether a constrained marker for `next` fails to open right after `previous`, whose written
/// text ends in `last`: a letter, mark, digit or the `}` of an attribute reference blocks it. So
/// does the closing `_` of emphasis before strong text, whose markers are read first, and the
/// closing `#` of a line-through, underline or small-caps phrase before a span's attribute list.
pub(super) fn blocks_constrained(previous: &Inline, last: char, next: &Inline) -> bool {
    use unicode_general_category::{GeneralCategory, get_general_category};
    let strong = match next {
        Inline::Strong(_) => true,
        Inline::Emph(inlines) => matches!(inlines.as_slice(), [Inline::Strong(_)]),
        _ => false,
    };
    let hash_phrase = matches!(
        previous,
        Inline::Strikeout(_) | Inline::Underline(_) | Inline::SmallCaps(_)
    );
    let span = matches!(
        next,
        Inline::Span(attr, _) if span_role(attr).is_some_and(|role| !role.is_empty())
    );
    last == '}'
        || (last == '_' && strong)
        || (last == '#' && hash_phrase && span)
        || last.is_alphabetic()
        || matches!(
            get_general_category(last),
            GeneralCategory::NonspacingMark
                | GeneralCategory::SpacingMark
                | GeneralCategory::EnclosingMark
                | GeneralCategory::DecimalNumber
        )
}

/// The smart-quote glyphs wrapped in the format's typographic-quote backticks.
pub(super) fn quote_glyphs(kind: &QuoteType, legacy: bool) -> (&'static str, &'static str) {
    match (kind, legacy) {
        (QuoteType::SingleQuote, true) => ("`", "'"),
        (QuoteType::DoubleQuote, true) => ("``", "''"),
        (QuoteType::SingleQuote, false) => ("'`", "`'"),
        (QuoteType::DoubleQuote, false) => ("\"`", "`\""),
    }
}

/// The attribute line preceding an ordered list's items, naming its numeral style and (when not one)
/// its start number. An example-numbered list takes no attribute line.
pub(super) fn ordered_style_line(attrs: &ListAttributes) -> Option<String> {
    let style = match attrs.style {
        ListNumberStyle::Example => return None,
        ListNumberStyle::DefaultStyle => {
            return (attrs.start != 1).then(|| format!("[start={}]", attrs.start));
        }
        ListNumberStyle::Decimal => "arabic",
        ListNumberStyle::LowerAlpha => "loweralpha",
        ListNumberStyle::UpperAlpha => "upperalpha",
        ListNumberStyle::LowerRoman => "lowerroman",
        ListNumberStyle::UpperRoman => "upperroman",
    };
    if attrs.start == 1 {
        Some(format!("[{style}]"))
    } else {
        Some(format!("[{style}, start={}]", attrs.start))
    }
}

/// The `[…]` options line introducing a table: an overall width percentage, per-column widths, and
/// a `header` option when the table has a header row.
pub(super) fn table_options_line(table: &Table, has_header: bool, has_footer: bool) -> String {
    let widths: Vec<f64> = table
        .col_specs
        .iter()
        .map(|spec| match spec.width {
            ColWidth::ColWidth(value) => value,
            ColWidth::ColWidthDefault => 0.0,
        })
        .collect();
    let total: f64 = widths.iter().sum();
    let mut attrs = Vec::new();
    if total > 0.0 {
        attrs.push(format!("width=\"{}%\"", percent_truncated(total)));
    }
    let mut percents: Vec<Option<f64>> = widths
        .iter()
        .map(|width| {
            if total > 0.0 && *width > 0.0 {
                Some((width / total * 100.0).floor().max(0.0))
            } else {
                None
            }
        })
        .collect();
    // Truncated percentages fall short of 100; the first sized column absorbs the shortfall.
    let assigned: f64 = percents.iter().flatten().sum();
    if assigned > 0.0
        && let Some(first) = percents.iter_mut().flatten().next()
    {
        *first += 100.0 - assigned;
    }
    let cols: Vec<String> = table
        .col_specs
        .iter()
        .zip(&percents)
        .map(|(spec, percent)| {
            let operator = alignment_operator(&spec.align)
                .map(|op| op.to_string())
                .unwrap_or_default();
            match percent {
                Some(percent) => format!("{operator}{percent:.0}%"),
                None => operator,
            }
        })
        .collect();
    attrs.push(format!("cols=\"{}\"", cols.join(",")));
    let mut options = Vec::new();
    if has_header {
        options.push("header");
    }
    if has_footer {
        options.push("footer");
    }
    if !options.is_empty() {
        attrs.push(format!("options=\"{}\"", options.join(",")));
    }
    format!("[{},]", attrs.join(","))
}

/// Detect a leading task-list checkbox on a list item's first block. Returns the literal marker
/// (`[ ]` or `[x]`) and the remaining inlines with the checkbox glyph and its trailing space
/// removed.
pub(super) fn task_checkbox(block: &Block) -> Option<(&'static str, Vec<Inline>)> {
    let (Block::Plain(inlines) | Block::Para(inlines)) = block else {
        return None;
    };
    let marker = match inlines.first() {
        Some(Inline::Str(glyph)) if glyph == "\u{2610}" => "[ ]",
        Some(Inline::Str(glyph)) if glyph == "\u{2612}" => "[x]",
        _ => return None,
    };
    match inlines.get(1) {
        Some(Inline::Space) => Some((marker, inlines.get(2..).unwrap_or(&[]).to_vec())),
        _ => None,
    }
}

/// A display equation rendered as its own delimited block.
pub(super) fn display_math_block(math: &str, legacy: bool) -> String {
    let body = if legacy {
        format!("\\[{math}\\]")
    } else {
        math.to_owned()
    };
    // A body that is empty or ends its own line needs no break before the closing fence.
    let gap = if body.is_empty() || body.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    format!("[latexmath]\n++++\n{body}{gap}++++")
}

/// Whether a run holds display math, directly or inside spans that carry no id or class.
pub(super) fn holds_display_math(inlines: &[Inline]) -> bool {
    inlines.iter().any(|inline| match inline {
        Inline::Math(MathType::DisplayMath, _) => true,
        Inline::Span(attr, children) => span_role(attr).is_none() && holds_display_math(children),
        _ => false,
    })
}

/// Copy a run into `out`, replacing each span that [`holds_display_math`] by its content, so the
/// math can stand as a block of its own.
pub(super) fn lift_display_math(inlines: &[Inline], out: &mut Vec<Inline>) {
    for inline in inlines {
        match inline {
            Inline::Span(attr, children)
                if span_role(attr).is_none() && holds_display_math(children) =>
            {
                lift_display_math(children, out);
            }
            other => out.push(other.clone()),
        }
    }
}

/// A fraction in `0.0..=1.0` as a whole-number percentage string, truncated toward zero.
fn percent_truncated(fraction: f64) -> String {
    format!("{:.0}", (fraction * 100.0).floor().max(0.0))
}

/// The span prefix for a table cell: a colspan, a rowspan (`.n`), or both (`c.r`). Empty when the
/// cell spans a single column and row.
pub(super) fn cell_span(cell: &Cell) -> String {
    let col = (cell.col_span > 1).then(|| cell.col_span.to_string());
    let row = (cell.row_span > 1).then(|| format!(".{}", cell.row_span));
    match (col, row) {
        (Some(c), Some(r)) => format!("{c}{r}"),
        (Some(c), None) => c,
        (None, Some(r)) => r,
        (None, None) => String::new(),
    }
}

pub(super) fn alignment_operator(align: &Alignment) -> Option<char> {
    match align {
        Alignment::AlignLeft => Some('<'),
        Alignment::AlignCenter => Some('^'),
        Alignment::AlignRight => Some('>'),
        Alignment::AlignDefault => None,
    }
}

/// Render a code block: a `[source,…]` delimited block when the block carries classes (with a
/// `%linesnum` flag for `numberLines`), otherwise a literal `....` block.
pub(super) fn code_block(attr: &Attr, text: &str) -> String {
    let lines = if text.is_empty() || text.ends_with('\n') {
        text.to_owned()
    } else {
        format!("{text}\n")
    };
    if attr.classes.is_empty() {
        return format!("....\n{lines}....");
    }
    let numbered = attr.classes.iter().any(|class| class == "numberLines");
    let languages: Vec<&str> = attr
        .classes
        .iter()
        .filter(|class| class.as_str() != "numberLines")
        .map(Text::as_str)
        .collect();
    let mut header = String::from("[source");
    if numbered {
        header.push_str("%linesnum");
    }
    if !languages.is_empty() {
        let _ = write!(header, ",{}", languages.join(","));
    }
    header.push(']');
    format!("{header}\n----\n{lines}----")
}

/// Escape a run of plain text. A maximal run of formatting characters is wrapped together in a
/// single passthrough span (`++…++`); `+` is always replaced by its attribute reference since it
/// would otherwise begin a passthrough span itself. In a table cell (`in_cell`) a `|` is written as
/// its attribute reference too, since cells are split before any passthrough is read.
pub(super) fn escape_text(text: &str, in_cell: bool) -> String {
    let mut out = String::new();
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        if !run.is_empty() {
            let _ = write!(out, "++{run}++");
            run.clear();
        }
    };
    let is_trigger = |byte: u8| {
        matches!(
            byte,
            b'*' | b'_' | b'`' | b'#' | b'<' | b'>' | b'{' | b'[' | b']' | b'|' | b'\\' | b'+'
        )
    };
    let mut rest = text;
    loop {
        let clean = clean_prefix_len(rest, is_trigger);
        if clean > 0 {
            flush(&mut run, &mut out);
            let Some((head, tail)) = rest.split_at_checked(clean) else {
                out.push_str(rest);
                break;
            };
            out.push_str(head);
            rest = tail;
            continue;
        }
        let mut chars = rest.chars();
        let Some(ch) = chars.next() else { break };
        if ch == '|' && in_cell {
            flush(&mut run, &mut out);
            out.push_str("{vbar}");
        } else if is_formatting_char(ch) {
            run.push(ch);
        } else {
            flush(&mut run, &mut out);
            if ch == '+' {
                out.push_str("{plus}");
            } else {
                out.push(ch);
            }
        }
        rest = chars.as_str();
    }
    flush(&mut run, &mut out);
    out
}

/// Whether a character begins or participates in inline formatting and so must be passed through
/// literally. `}` is left alone: it is significant only paired with `{`, which is itself escaped.
fn is_formatting_char(ch: char) -> bool {
    matches!(
        ch,
        '*' | '_' | '`' | '#' | '<' | '>' | '{' | '[' | ']' | '|' | '\\'
    )
}

/// Whether a paragraph's pieces would be read as markup instead of text: an attribute line (the
/// text starts with `[` and ends with `]`) or an ordered list item (a list marker, then a space).
pub(super) fn reads_as_markup(pieces: &[Piece], wrap: WrapMode) -> bool {
    let mut texts = pieces.iter().filter_map(|piece| match piece {
        Piece::Text(text) => Some(text.as_str()),
        _ => None,
    });
    let Some(first) = texts.next() else {
        return false;
    };
    if first.starts_with('[') && texts.next_back().unwrap_or(first).ends_with(']') {
        return true;
    }
    let mut rest = pieces
        .iter()
        .skip_while(|piece| !matches!(piece, Piece::Text(_)));
    let mut word = String::new();
    let after = loop {
        match rest.next() {
            Some(Piece::Text(text)) => word.push_str(text),
            other => break other,
        }
    };
    // A hard break puts its ` +` in the run of the word before it.
    if let Some((marker, _)) = word.split_once(' ') {
        return is_list_marker(marker);
    }
    let spaced = match after {
        Some(Piece::Space) => true,
        Some(Piece::Soft) => wrap != WrapMode::Preserve,
        _ => false,
    };
    spaced && rest.any(|piece| matches!(piece, Piece::Text(_))) && is_list_marker(&word)
}

/// Whether a word is an ordered list marker: a number, a single letter, a roman numeral or an `@`
/// label, closed by `.` or `)` or enclosed in parentheses. A capital letter before `.` is an
/// initial, not a marker.
fn is_list_marker(word: &str) -> bool {
    let (number, period) = if let Some(inner) = word.strip_suffix(')') {
        (inner.strip_prefix('(').unwrap_or(inner), false)
    } else if let Some(inner) = word.strip_suffix('.') {
        (inner, true)
    } else {
        return false;
    };
    if let Some(label) = number.strip_prefix('@') {
        return label
            .chars()
            .all(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_'));
    }
    let mut chars = number.chars();
    match (chars.next(), chars.next()) {
        (None, _) => false,
        (Some(letter), None) if letter.is_ascii_alphabetic() => {
            !(period && letter.is_ascii_uppercase())
        }
        _ => number.bytes().all(|byte| byte.is_ascii_digit()) || is_roman_numeral(number),
    }
}

/// Opens a line that stays at column zero when the body around it is indented.
const FLUSH: char = '\0';

/// Mark every line of a body to stay at column zero through [`indent`].
pub(super) fn flush_left(body: &str) -> String {
    let lines: Vec<String> = body
        .split('\n')
        .map(|line| format!("{FLUSH}{line}"))
        .collect();
    lines.join("\n")
}

/// Remove the marks [`flush_left`] put on the lines of a body.
pub(super) fn without_flush_marks(body: &str) -> String {
    let lines: Vec<&str> = body
        .split('\n')
        .map(|line| line.strip_prefix(FLUSH).unwrap_or(line))
        .collect();
    lines.join("\n")
}

/// Indent every line of a body by a fixed prefix; blank lines and lines marked by [`flush_left`]
/// stay as they are.
pub(super) fn indent(body: &str, prefix: &str) -> String {
    let mut out = String::new();
    for (index, line) in body.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        if !line.is_empty() && !line.starts_with(FLUSH) {
            out.push_str(prefix);
        }
        out.push_str(line);
    }
    out
}
