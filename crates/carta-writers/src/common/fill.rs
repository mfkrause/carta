//! The greedy line-filling engine and hanging-indent helper shared by the text-oriented writers.

use super::display_width;
use carta_ast::Text;
use carta_core::WrapMode;

/// Column at which inline content is wrapped: the default fill width.
pub(crate) const FILL_COLUMN: usize = 72;

/// A change to the continuation indentation within an inline range.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(not(feature = "latex"), allow(dead_code))]
pub(crate) enum Indent {
    /// Add columns to the enclosing indentation.
    Add(usize),
    /// Keep literal content at the left margin.
    Reset,
}

impl Indent {
    pub(crate) fn apply(self, current: usize) -> usize {
        match self {
            Self::Add(columns) => current.saturating_add(columns),
            Self::Reset => 0,
        }
    }
}

/// An indentation scope over a half-open range of inline pieces.
#[derive(Debug, Clone)]
pub(crate) struct IndentScope {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) indent: Indent,
}

/// Resolve nested scopes, ordered by start, to one indentation value per piece.
pub(crate) fn scope_indents(scopes: &[IndentScope], count: usize) -> Vec<usize> {
    if scopes.is_empty() {
        return Vec::new();
    }
    let mut indents = Vec::with_capacity(count);
    let mut stack: Vec<(usize, usize)> = Vec::new();
    let mut current = 0;
    let mut next = 0;
    for index in 0..count {
        while let Some(&(end, previous)) = stack.last() {
            if end > index {
                break;
            }
            current = previous;
            stack.pop();
        }
        while let Some(scope) = scopes.get(next) {
            if scope.start > index {
                break;
            }
            next += 1;
            if scope.end > index {
                stack.push((scope.end, current));
                current = scope.indent.apply(current);
            }
        }
        indents.push(current);
    }
    indents
}

/// Fill inline pieces with nested continuation indents, ordered by scope start.
#[cfg(feature = "latex")]
pub(crate) fn fill_indented(
    pieces: &[Piece],
    scopes: &[IndentScope],
    width: usize,
    wrap: WrapMode,
) -> String {
    let width = match wrap {
        WrapMode::Auto => width.max(1),
        WrapMode::None | WrapMode::Preserve => usize::MAX,
    };
    fill_core(
        pieces,
        width,
        0,
        matches!(wrap, WrapMode::Preserve),
        false,
        &[],
        scopes,
    )
}

/// A unit of inline content awaiting line filling: an unbreakable text run, a breakable space, a
/// soft line break from the source, a forced line break, or text shown only at a line start.
#[cfg_attr(
    not(any(
        feature = "asciidoc",
        feature = "commonmark",
        feature = "gfm",
        feature = "latex",
        feature = "markdown",
        feature = "org",
        feature = "plain",
        feature = "rst"
    )),
    allow(dead_code)
)]
#[derive(Debug, Clone)]
pub(crate) enum Piece {
    Text(Text),
    Space,
    /// A soft line break in the source. Under [`WrapMode::Preserve`] it stays a line break; under
    /// [`WrapMode::Auto`] and [`WrapMode::None`] it is inter-word space like [`Piece::Space`].
    Soft,
    Hard,
    /// Text written only where it opens a line, such as an escape for a word that would read as
    /// syntax there; the first line counts only when laid out from the margin, with no hanging
    /// marker before it. It claims no column, and groups (see [`fill_groups`]) must not hold it.
    #[cfg_attr(not(feature = "org"), allow(dead_code))]
    LineStart(Text),
}

impl Piece {
    /// A text piece. Short runs (the common case: one word) live inline in the piece, so building the
    /// piece list for a paragraph allocates nothing per word.
    #[cfg_attr(
        not(any(
            feature = "asciidoc",
            feature = "commonmark",
            feature = "gfm",
            feature = "latex",
            feature = "markdown",
            feature = "org",
            feature = "plain",
            feature = "rst"
        )),
        allow(dead_code)
    )]
    pub(crate) fn text(value: impl Into<Text>) -> Self {
        Piece::Text(value.into())
    }
}

/// Greedily fill inline pieces to `width` columns: a breakable space becomes a line break when
/// keeping the next word on the current line would exceed the fill column. Consecutive text runs (no
/// intervening space) stay together; runs of spaces collapse; leading and trailing spaces on a line
/// are dropped.
///
/// The `wrap` mode governs line layout: [`WrapMode::Auto`] reflows to `width`; [`WrapMode::None`]
/// never wraps (the whole paragraph is one line, soft breaks becoming spaces); [`WrapMode::Preserve`]
/// does not reflow but keeps each soft break from the source as a line break.
#[cfg_attr(
    not(any(
        feature = "asciidoc",
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "org",
        feature = "plain",
        feature = "rst"
    )),
    allow(dead_code)
)]
pub(crate) fn fill(pieces: &[Piece], width: usize, wrap: WrapMode) -> String {
    fill_offset(pieces, width, 0, wrap)
}

/// Like [`fill`], but the first line is laid out as if `initial` columns were already consumed (the
/// hanging-marker layout, where a leading marker shifts the first line's wrap point but leaves
/// continuation lines at the margin).
#[cfg_attr(
    not(any(
        feature = "asciidoc",
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "org",
        feature = "plain",
        feature = "rst"
    )),
    allow(dead_code)
)]
pub(crate) fn fill_offset(
    pieces: &[Piece],
    width: usize,
    initial: usize,
    wrap: WrapMode,
) -> String {
    // Only Auto wraps on width; the other modes get a sentinel column no real line reaches.
    let width = match wrap {
        WrapMode::Auto => width.max(1),
        WrapMode::None | WrapMode::Preserve => usize::MAX,
    };
    fill_core(
        pieces,
        width,
        initial,
        matches!(wrap, WrapMode::Preserve),
        false,
        &[],
        &[],
    )
}

/// Like [`fill_offset`], but `groups` names half-open index ranges into `pieces` that must be laid
/// out as a single atom: a group is measured at its full single-line width for the decision of
/// whether to begin it on a fresh line, then its interior is filled from there (folding across
/// lines only when the group on its own is wider than the column). The ranges must be disjoint and
/// listed in ascending order. With `keep_leading` (see [`fill_hang`]) a space that opens the content
/// is emitted before the first word instead of being dropped.
#[cfg_attr(not(feature = "commonmark"), allow(dead_code))]
pub(crate) fn fill_groups(
    pieces: &[Piece],
    groups: &[(usize, usize)],
    width: usize,
    initial: usize,
    keep_leading: bool,
    wrap: WrapMode,
) -> String {
    let width = match wrap {
        WrapMode::Auto => width.max(1),
        WrapMode::None | WrapMode::Preserve => usize::MAX,
    };
    fill_core(
        pieces,
        width,
        initial,
        matches!(wrap, WrapMode::Preserve),
        keep_leading,
        groups,
        &[],
    )
}

/// Like [`fill`], but the first line keeps a leading space rather than dropping it: the content is
/// laid out as hanging text that a caller will prefix with a marker, so a space that opens the first
/// block sits between the marker and the first word instead of being swallowed.
#[cfg_attr(
    not(any(
        feature = "asciidoc",
        feature = "markdown",
        feature = "org",
        feature = "plain",
        feature = "rst"
    )),
    allow(dead_code)
)]
pub(crate) fn fill_hang(pieces: &[Piece], width: usize, wrap: WrapMode) -> String {
    let width = match wrap {
        WrapMode::Auto => width.max(1),
        WrapMode::None | WrapMode::Preserve => usize::MAX,
    };
    fill_core(
        pieces,
        width,
        0,
        matches!(wrap, WrapMode::Preserve),
        true,
        &[],
        &[],
    )
}

/// Fill a paragraph that starts at the margin, like [`fill`] or, with `keep_leading`, [`fill_hang`].
/// When the paragraph opens with a breakable space that its first word cannot share a line with,
/// the line break takes that space's place and the text opens with an empty line; the flag
/// reports that opening, which a line above the paragraph absorbs.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "plain"
    )),
    allow(dead_code)
)]
pub(crate) fn fill_paragraph(
    pieces: &[Piece],
    width: usize,
    keep_leading: bool,
    wrap: WrapMode,
) -> (String, bool) {
    let width = match wrap {
        WrapMode::Auto => width.max(1),
        WrapMode::None | WrapMode::Preserve => usize::MAX,
    };
    let preserve_softs = matches!(wrap, WrapMode::Preserve);
    let opens_apart = opens_with_overflowing_space(pieces, width);
    let keep_leading = keep_leading && !opens_apart;
    let body = fill_core(pieces, width, 0, preserve_softs, keep_leading, &[], &[]);
    if opens_apart {
        (format!("\n{body}"), true)
    } else {
        (body, false)
    }
}

/// Append `body` to `out` between `open` and `close`. Spaces and breaks at either edge move outside
/// the markers; content that is all space keeps empty markers after its spaces.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "plain"
    )),
    allow(dead_code)
)]
pub(crate) fn push_enclosed(out: &mut Vec<Piece>, body: Vec<Piece>, open: &str, close: &str) {
    let is_gap = |piece: &&Piece| matches!(piece, Piece::Space | Piece::Soft | Piece::Hard);
    let leading = body.iter().take_while(is_gap).count();
    let trailing = body.iter().skip(leading).rev().take_while(is_gap).count();
    let core = body.len() - leading - trailing;
    let mut body = body.into_iter();
    out.extend(body.by_ref().take(leading));
    out.push(Piece::text(open));
    out.extend(body.by_ref().take(core));
    out.push(Piece::text(close));
    out.extend(body);
}

/// Remove the soft breaks and empty texts that close `pieces`: content that ends its own line, such
/// as a heading, needs no newline for them where soft breaks are preserved.
#[cfg_attr(not(any(feature = "asciidoc", feature = "org")), allow(dead_code))]
pub(crate) fn drop_closing_soft_breaks(pieces: &mut Vec<Piece>) {
    let end = pieces
        .iter()
        .rposition(|piece| match piece {
            Piece::Text(text) | Piece::LineStart(text) => !text.is_empty(),
            Piece::Space | Piece::Hard => true,
            Piece::Soft => false,
        })
        .map_or(0, |index| index + 1);
    pieces.truncate(end);
}

/// Remove the spaces, breaks, and empty texts that close `pieces`.
#[cfg_attr(
    not(any(feature = "commonmark", feature = "gfm", feature = "markdown")),
    allow(dead_code)
)]
pub(crate) fn chomp_breaks(pieces: &mut Vec<Piece>) {
    let end = pieces
        .iter()
        .rposition(|piece| matches!(piece, Piece::Text(text) if !text.is_empty()))
        .map_or(0, |index| index + 1);
    pieces.truncate(end);
}

/// Lay out a definition term without wrapping. A forced break, and a soft break when `keep_soft`
/// is set, ends a line that holds text; the line end closing the term drops, since the line end
/// that follows the term stands in for it.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "rst"
    )),
    allow(dead_code)
)]
pub(crate) fn term_lines(pieces: &[Piece], keep_soft: bool) -> String {
    let mut out = String::new();
    for piece in pieces {
        match piece {
            Piece::Text(text) => out.push_str(text),
            Piece::LineStart(text) if out.is_empty() || out.ends_with('\n') => out.push_str(text),
            Piece::LineStart(_) => {}
            Piece::Soft if keep_soft => end_term_line(&mut out),
            Piece::Space | Piece::Soft => out.push(' '),
            Piece::Hard => end_term_line(&mut out),
        }
    }
    if out.ends_with('\n') {
        out.pop();
    }
    out
}

fn end_term_line(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

/// Lay pieces out on unbroken lines that keep every space, untrimmed and uncollapsed: the extent a
/// table column must reserve for content whose layout collapses or drops spaces. A source soft break
/// stays a line break under [`WrapMode::Preserve`].
#[cfg_attr(not(any(feature = "org", feature = "rst")), allow(dead_code))]
pub(crate) fn spaced_lines(pieces: &[Piece], wrap: WrapMode) -> String {
    let mut out = String::new();
    for piece in pieces {
        match piece {
            Piece::Text(text) => out.push_str(text),
            Piece::LineStart(text) if out.is_empty() || out.ends_with('\n') => out.push_str(text),
            Piece::LineStart(_) => {}
            Piece::Soft if matches!(wrap, WrapMode::Preserve) => out.push('\n'),
            Piece::Space | Piece::Soft => out.push(' '),
            Piece::Hard => out.push('\n'),
        }
    }
    out
}

/// Lay out a table cell's inline content to a fixed-width column field. Unlike [`fill`], the field
/// reflows to `width` under both [`WrapMode::Auto`] and [`WrapMode::Preserve`] (a bordered cell is
/// always bounded by its column) while [`WrapMode::None`] still renders the content on one line so
/// the column can instead grow to hold it. Under [`WrapMode::Preserve`] each source soft break stays
/// a forced line break, with the text between breaks reflowed to the field width.
#[cfg_attr(not(feature = "rst"), allow(dead_code))]
pub(crate) fn fill_cell(pieces: &[Piece], width: usize, wrap: WrapMode) -> String {
    let width = match wrap {
        WrapMode::None => usize::MAX,
        WrapMode::Auto | WrapMode::Preserve => width.max(1),
    };
    fill_core(
        pieces,
        width,
        0,
        matches!(wrap, WrapMode::Preserve),
        false,
        &[],
        &[],
    )
}

/// Like [`fill`], but streams the filled lines straight into `out` under a hanging indent: the first
/// line takes the `first` prefix, each non-empty continuation line the `rest` prefix, and blank
/// continuation lines stay unprefixed. Equivalent to appending [`indent_block`] of [`fill`]'s result,
/// without building and re-splitting that intermediate string.
#[cfg_attr(not(any(feature = "gfm", feature = "markdown")), allow(dead_code))]
pub(crate) fn fill_into(
    out: &mut String,
    pieces: &[Piece],
    width: usize,
    wrap: WrapMode,
    first: &str,
    rest: &str,
) {
    let width = match wrap {
        WrapMode::Auto => width.max(1),
        WrapMode::None | WrapMode::Preserve => usize::MAX,
    };
    let mut sink = LineSink::prefixed(out, first, rest);
    fill_pieces(
        &mut sink,
        pieces,
        width,
        0,
        matches!(wrap, WrapMode::Preserve),
        false,
        &[],
        &[],
    );
}

/// Lay a table cell's inline `pieces` out to `width` (always reflowing, as a bordered field is a
/// hard layout constraint), collecting each wrapped line as its own string. Equivalent to splitting
/// `fill(pieces, width, WrapMode::Auto)` on line breaks, but the lines are built directly, without
/// the intermediate whole-cell string. An empty cell still yields a single empty line.
#[cfg_attr(
    not(any(feature = "gfm", feature = "markdown", feature = "plain")),
    allow(dead_code)
)]
pub(crate) fn fill_lines(pieces: &[Piece], width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut sink = LineVecSink::default();
    fill_pieces(&mut sink, pieces, width, 0, false, false, &[], &[]);
    sink.finish()
}

/// A per-line sink: collects the filled content into one string per line rather than a single
/// buffer, so a table cell's wrapped lines are built without an intermediate whole-cell string.
#[derive(Default)]
struct LineVecSink {
    lines: Vec<String>,
    current: String,
}

impl LineVecSink {
    /// The collected lines, with trailing blank lines dropped (matching the trailing-break trim the
    /// string sink performs) but always at least one line.
    fn finish(mut self) -> Vec<String> {
        self.lines.push(self.current);
        while self.lines.len() > 1 && self.lines.last().is_some_and(String::is_empty) {
            self.lines.pop();
        }
        self.lines
    }
}

impl Sink for LineVecSink {
    fn newline(&mut self) {
        self.lines.push(std::mem::take(&mut self.current));
    }

    fn write_segment(&mut self, segment: &str) {
        self.current.push_str(segment);
    }
}

/// The shared line-filling engine behind [`fill_offset`], [`fill_cell`], [`fill_groups`], and
/// [`fill_hang`]: lay `pieces` out into lines no wider than `width` (already resolved to a sentinel
/// when the caller wants no width wrap), starting `initial` columns into the first line, breaking on
/// each source soft break only when `preserve_softs` is set. With `keep_leading`, a space that opens
/// the content is emitted before the first word instead of being dropped, so hanging content laid
/// out under a marker keeps the gap the source put between the marker position and its first word.
/// `groups` names disjoint, ascending half-open index ranges that are placed atomically (see
/// [`fill_groups`]).
#[allow(clippy::too_many_arguments)]
fn fill_pieces<S: Sink>(
    sink: &mut S,
    pieces: &[Piece],
    width: usize,
    initial: usize,
    preserve_softs: bool,
    keep_leading: bool,
    groups: &[(usize, usize)],
    scopes: &[IndentScope],
) {
    let mut line = Line {
        column: initial,
        at_start: initial == 0 && !keep_leading,
        width,
    };
    let mut pending_space = false;
    // Consecutive text pieces form one unbreakable word, placed once its full width is known.
    let mut word = Word::default();
    let mut next_group = 0;
    let mut index = 0;
    let indents = scope_indents(scopes, pieces.len());
    let boundaries = scope_boundaries(pieces, scopes);
    while index < pieces.len() {
        if let Some(&(start, end)) = groups.get(next_group) {
            if index >= end {
                next_group += 1;
                continue;
            }
            if index == start && end > start && end <= pieces.len() {
                let abuts = !word.parts.is_empty();
                line.place(sink, pending_space, &mut word, 0);
                place_group(
                    sink,
                    &mut line.column,
                    &mut line.at_start,
                    pending_space && !abuts,
                    pieces.get(start..end).unwrap_or(&[]),
                    preserve_softs,
                    width,
                );
                pending_space = false;
                index = end;
                next_group += 1;
                continue;
            }
        }
        match pieces.get(index) {
            Some(Piece::Text(text)) => {
                if !word.parts.is_empty()
                    && let Some(trailing) = boundaries.get(index).copied().flatten()
                {
                    line.place(sink, pending_space, &mut word, trailing);
                    pending_space = false;
                }
                // Empty text is no word: the spaces on either side of it collapse into one.
                let text: &str = text.as_ref();
                if !text.is_empty() {
                    if word.parts.is_empty() {
                        word.indent = indents.get(index).copied().unwrap_or(0);
                    }
                    word.parts.push(text);
                    // A multi-line word is measured by its first and last lines alone.
                    if !text.contains('\n') {
                        word.width += display_width(text);
                    }
                }
            }
            Some(Piece::LineStart(text)) => {
                if !text.is_empty() {
                    word.line_starts.push((word.parts.len(), text.as_ref()));
                }
            }
            // A soft break splits lines only under Preserve; otherwise it is inter-word space.
            Some(Piece::Soft) if preserve_softs => {
                line.place(sink, pending_space, &mut word, 0);
                line.end(sink);
                pending_space = false;
            }
            Some(Piece::Space | Piece::Soft) => {
                line.place(sink, pending_space, &mut word, 0);
                pending_space = true;
            }
            Some(Piece::Hard) => {
                line.place(sink, pending_space, &mut word, 0);
                line.end(sink);
                pending_space = false;
            }
            None => {}
        }
        index += 1;
    }
    line.place(sink, pending_space, &mut word, 0);
}

/// Whether `pieces` open with a breakable space and the first word after it does not fit beside
/// that space within `width`: the line break then takes the space's place, leaving the content to
/// open with an empty line.
fn opens_with_overflowing_space(pieces: &[Piece], width: usize) -> bool {
    let is_empty_text = |piece: &&Piece| match piece {
        Piece::Text(text) => text.is_empty(),
        Piece::LineStart(_) => true,
        Piece::Space | Piece::Soft | Piece::Hard => false,
    };
    let mut rest = pieces.iter().skip_while(is_empty_text);
    if !matches!(rest.next(), Some(Piece::Space | Piece::Soft)) {
        return false;
    }
    let mut first_line = 0;
    for piece in
        rest.skip_while(|piece| matches!(piece, Piece::Space | Piece::Soft) || is_empty_text(piece))
    {
        let text: &str = match piece {
            Piece::Text(text) => text.as_ref(),
            Piece::LineStart(_) => continue,
            Piece::Space | Piece::Soft | Piece::Hard => break,
        };
        if let Some((head, _)) = text.split_once('\n') {
            first_line += display_width(head);
            break;
        }
        first_line += display_width(text);
    }
    first_line > 0 && first_line + 1 > width
}

/// A line-oriented output target: appends filled content into a caller's buffer, applying a hanging
/// indent as it goes. The first line takes the `first` prefix, each non-empty continuation line the
/// `rest` prefix, and blank continuation lines stay unprefixed: the same rule [`indent_block`]
/// applies to an already-rendered body, but streamed so no whole-block string is built and re-split.
/// Trailing line breaks are dropped (they are only emitted once real content follows them), matching
/// the trim the string-returning entry points perform.
struct LineSink<'a> {
    out: &'a mut String,
    rest: &'a str,
    at_line_start: bool,
    on_first_line: bool,
    pending_newlines: usize,
}

/// The line-oriented output operations the fill engine drives: end a line, or append content that
/// may itself contain line breaks. Implemented by the string sink ([`LineSink`]) and the per-line
/// vector sink ([`LineVecSink`]).
trait Sink {
    /// End the current line.
    fn newline(&mut self);

    /// Append content, treating any embedded line break as a line end.
    fn write(&mut self, text: &str) {
        let mut segments = text.split('\n');
        if let Some(first) = segments.next() {
            self.write_segment(first);
        }
        for segment in segments {
            self.newline();
            self.write_segment(segment);
        }
    }

    /// Append a single break-free segment.
    fn write_segment(&mut self, segment: &str);
}

impl<'a> LineSink<'a> {
    /// A prefixing sink: emits `first` eagerly so an empty first line still carries its marker (as
    /// [`indent_block`] does), then `rest` before each non-empty continuation line.
    fn prefixed(out: &'a mut String, first: &'a str, rest: &'a str) -> Self {
        out.push_str(first);
        LineSink {
            out,
            rest,
            at_line_start: true,
            on_first_line: true,
            pending_newlines: 0,
        }
    }

    /// A pass-through sink with no prefixes, for the string-returning entry points and for laying out
    /// a group's interior for measurement.
    fn plain(out: &'a mut String) -> Self {
        LineSink {
            out,
            rest: "",
            at_line_start: true,
            on_first_line: true,
            pending_newlines: 0,
        }
    }
}

impl Sink for LineSink<'_> {
    /// End the current line. The break is deferred until the next content arrives, so trailing breaks
    /// leave no dangling newline (and no continuation prefix).
    fn newline(&mut self) {
        self.pending_newlines += 1;
        self.at_line_start = true;
        self.on_first_line = false;
    }

    fn write_segment(&mut self, segment: &str) {
        if segment.is_empty() {
            return;
        }
        for _ in 0..self.pending_newlines {
            self.out.push('\n');
        }
        self.pending_newlines = 0;
        if self.at_line_start && !self.on_first_line {
            self.out.push_str(self.rest);
        }
        self.at_line_start = false;
        self.out.push_str(segment);
    }
}

/// The shared string-returning engine: lay `pieces` out into a fresh, prefix-free string, trimming
/// trailing line breaks. The line-prefixing entry points ([`fill_into`], [`fill_groups_into`]) stream
/// the same layout through a prefixing [`LineSink`] instead.
fn fill_core(
    pieces: &[Piece],
    width: usize,
    initial: usize,
    preserve_softs: bool,
    keep_leading: bool,
    groups: &[(usize, usize)],
    scopes: &[IndentScope],
) -> String {
    let mut out = String::new();
    let mut sink = LineSink::plain(&mut out);
    fill_pieces(
        &mut sink,
        pieces,
        width,
        initial,
        preserve_softs,
        keep_leading,
        groups,
        scopes,
    );
    out
}

/// Place an atomic group's interior into `out`, deciding first whether it begins on a fresh line.
/// The decision weighs the group's first line (the run before its own first fold): when `lead_space`
/// (a breakable space precedes it) and that first line would overflow the current line, the group
/// starts a new line. Either way its interior is then filled from the resulting column, folding
/// across lines only when the group alone is wider than the column.
///
/// The interior is laid out once from the margin. That single render is the final one whenever the
/// group lands at column 0 (a fresh line, or the whole content on one line, which is
/// column-independent); only a group that both stays on the current line *and* folds across lines is
/// re-laid out from that column, since its interior fold points then shift.
fn place_group<S: Sink>(
    sink: &mut S,
    column: &mut usize,
    at_line_start: &mut bool,
    lead_space: bool,
    inner: &[Piece],
    preserve_softs: bool,
    width: usize,
) {
    let rendered = fill_core(inner, width, 0, preserve_softs, false, &[], &[]);
    let first_line = rendered.split('\n').next().map_or(0, display_width);
    let multiline = rendered.contains('\n');
    let start_col = if *at_line_start {
        *at_line_start = false;
        0
    } else if lead_space && *column + 1 + first_line > width {
        sink.newline();
        *column = 0;
        0
    } else if lead_space {
        sink.write(" ");
        *column += 1;
        *column
    } else {
        *column
    };
    if start_col == 0 || !multiline {
        sink.write(&rendered);
        *column = line_end_column(&rendered, start_col);
    } else {
        let refolded = fill_core(inner, width, start_col, preserve_softs, false, &[], &[]);
        sink.write(&refolded);
        *column = line_end_column(&refolded, start_col);
    }
}

/// The column reached at the end of an already-filled run that began `start_col` columns into its
/// first line: the width of the text after the last line break, or `start_col` plus the whole run's
/// width when it stayed on one line.
fn line_end_column(rendered: &str, start_col: usize) -> usize {
    match rendered.rsplit_once('\n') {
        Some((_, last)) => display_width(last),
        None => start_col + display_width(rendered),
    }
}

/// A word gathered from consecutive text pieces, awaiting placement.
#[derive(Default)]
struct Word<'a> {
    parts: Vec<&'a str>,
    width: usize,
    indent: usize,
    /// Line-start texts, each with the number of parts before it.
    line_starts: Vec<(usize, &'a str)>,
}

/// The fill position: the column reached, whether the current line holds nothing yet, and the
/// width lines must not exceed.
struct Line {
    column: usize,
    at_start: bool,
    width: usize,
}

impl Line {
    /// End the current line unless it holds nothing yet.
    fn end<S: Sink>(&mut self, sink: &mut S) {
        if !self.at_start {
            sink.newline();
            self.column = 0;
            self.at_start = true;
        }
    }

    /// Place a gathered word onto the current line, inserting a line break in place of the
    /// preceding space when keeping the word would overflow the width, and leave the word empty.
    /// A no-op for an empty word.
    ///
    /// A word usually has no embedded line break, but a multi-line literal (a footnote body set
    /// over several paragraphs) does. Such a word's first line is what must fit after the
    /// preceding space, and its last line sets the column the following text continues from; only
    /// its first line shares the line it lands on, so the rest cannot push later words off the
    /// column.
    ///
    /// `trailing` is the width of text that must fit on the line with the word but is placed later.
    fn place<S: Sink>(
        &mut self,
        sink: &mut S,
        pending_space: bool,
        word: &mut Word<'_>,
        trailing: usize,
    ) {
        if word.parts.is_empty() {
            word.line_starts.clear();
            return;
        }
        let (first_line, multiline, last_line) = word_line_metrics(&word.parts, word.width);
        let indent = word.indent;
        let opens_line = if self.at_start {
            if indent > 0 {
                sink.write(&" ".repeat(indent));
                self.column += indent;
            }
            self.at_start = false;
            true
        } else if pending_space
            && self.column > 0
            && self.column + 1 + first_line + trailing > self.width
        {
            sink.newline();
            self.column = indent;
            if indent > 0 {
                sink.write(&" ".repeat(indent));
            }
            true
        } else {
            if pending_space
                && !word
                    .parts
                    .iter()
                    .find(|part| !part.is_empty())
                    .is_some_and(|part| part.starts_with('\n'))
            {
                sink.write(" ");
                self.column += 1;
            }
            false
        };
        write_word(sink, word, opens_line && indent == 0);
        self.column = if multiline {
            last_line
        } else {
            self.column + word.width
        };
        // A space that would open a line the word broke onto is dropped.
        if multiline && last_line == 0 {
            self.at_start = true;
        }
        word.parts.clear();
        word.line_starts.clear();
        word.width = 0;
    }
}

/// Write a word's parts, each line-start text only where nothing precedes it on its line;
/// `opens_line` tells whether the word begins a line.
fn write_word<S: Sink>(sink: &mut S, word: &Word<'_>, opens_line: bool) {
    if word.line_starts.is_empty() {
        for part in &word.parts {
            sink.write(part);
        }
        return;
    }
    let mut line_starts = word.line_starts.iter().peekable();
    let mut fresh = opens_line;
    for (index, part) in word.parts.iter().enumerate() {
        while let Some((_, text)) = line_starts.next_if(|(at, _)| *at == index) {
            if fresh {
                sink.write(text);
                fresh = false;
            }
        }
        sink.write(part);
        fresh = part.ends_with('\n');
    }
    if fresh && let Some((_, text)) = line_starts.next() {
        sink.write(text);
    }
}

/// For each piece, whether an indentation scope starts or ends there, where the gathered word is
/// placed apart from the scope's content. The value is the width of the text that directly follows
/// a starting scope: that text stays on the line of the word before the scope.
fn scope_boundaries(pieces: &[Piece], scopes: &[IndentScope]) -> Vec<Option<usize>> {
    if scopes.is_empty() {
        return Vec::new();
    }
    let count = pieces.len();
    // The end of the first scope that starts at each piece, and of the first that also covers it.
    let mut opening: Vec<Option<usize>> = vec![None; count + 1];
    let mut spanning: Vec<Option<usize>> = vec![None; count + 1];
    let mut closing = vec![false; count + 1];
    for scope in scopes {
        if let Some(slot @ None) = opening.get_mut(scope.start) {
            *slot = Some(scope.end);
        }
        if scope.end > scope.start
            && let Some(slot @ None) = spanning.get_mut(scope.start)
        {
            *slot = Some(scope.end);
        }
        if let Some(slot) = closing.get_mut(scope.end) {
            *slot = true;
        }
    }
    // The width of the text from each piece up to its first line break or non-text piece. A
    // scope that opens there is stepped over, so the run resumes where the scope ends.
    let mut following = vec![0usize; count + 1];
    for index in (0..count).rev() {
        let after = |index: usize| following.get(index).copied().unwrap_or(0);
        let width = match (spanning.get(index).copied().flatten(), pieces.get(index)) {
            (Some(end), _) => after(end),
            (None, Some(Piece::Text(text))) => {
                let line = text.split('\n').next().unwrap_or_default();
                let width = display_width(line);
                if line.len() < text.len() {
                    width
                } else {
                    width + after(index + 1)
                }
            }
            (None, Some(Piece::LineStart(_))) => after(index + 1),
            (None, _) => 0,
        };
        if let Some(slot) = following.get_mut(index) {
            *slot = width;
        }
    }
    (0..count)
        .map(|index| match opening.get(index).copied().flatten() {
            Some(end) => Some(following.get(end).copied().unwrap_or(0)),
            None => closing.get(index).copied().unwrap_or(false).then_some(0),
        })
        .collect()
}

/// A gathered word's first-line width, whether it spans more than one line, and its last-line width.
/// Without an embedded line break the first and last lines are the whole word.
pub(crate) fn word_line_metrics(word: &[&str], word_width: usize) -> (usize, bool, usize) {
    let Some(opening) = word.iter().position(|part| part.contains('\n')) else {
        return (word_width, false, word_width);
    };
    let closing = word
        .iter()
        .rposition(|part| part.contains('\n'))
        .unwrap_or(opening);
    // Only the text around the outermost breaks is joined, so a long body is never copied.
    let mut first: String = word.iter().take(opening).copied().collect();
    if let Some(part) = word.get(opening) {
        first.push_str(part.split('\n').next().unwrap_or_default());
    }
    let mut last = String::new();
    if let Some(part) = word.get(closing) {
        last.push_str(part.rsplit('\n').next().unwrap_or_default());
    }
    last.extend(word.iter().skip(closing + 1).copied());
    (display_width(&first), true, display_width(&last))
}

/// Apply `first` to the first line and `rest` to each non-empty later line, leaving blank lines
/// (block separators) unprefixed. This produces a hanging indent: a list marker plus continuation
/// indent, or a uniform block-quote / code prefix.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "latex",
        feature = "markdown",
        feature = "org",
        feature = "plain",
        feature = "rst"
    )),
    allow(dead_code)
)]
pub(crate) fn indent_block(body: &str, first: &str, rest: &str) -> String {
    let mut out = String::with_capacity(body.len() + first.len());
    for (index, line) in body.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        if index == 0 {
            out.push_str(first);
            out.push_str(line);
        } else if !line.is_empty() {
            out.push_str(rest);
            out.push_str(line);
        }
    }
    out
}

/// An indented code block: every non-blank line is prefixed with one tab stop of spaces, blank
/// lines stay empty, and trailing blank lines are dropped. Empty content yields no output.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "plain"
    )),
    allow(dead_code)
)]
pub(crate) fn indent_code(text: &str, tab_stop: usize) -> String {
    let indent = " ".repeat(tab_stop);
    let body = text.trim_end_matches('\n');
    let mut out = String::new();
    for (index, line) in body.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        if !line.is_empty() {
            out.push_str(&indent);
            out.push_str(line);
        }
    }
    // Empty lines closing the code, past the final line break, stay as blank lines.
    if !body.is_empty() {
        super::close_with_blank_lines(&mut out, (text.len() - body.len()).saturating_sub(2));
    }
    out
}

#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "markdown",
        feature = "gfm",
        feature = "rst",
        feature = "plain"
    )),
    allow(dead_code)
)]
/// Prefix every line of a blockquote body with `> ` (a bare `>` on an otherwise empty line).
pub(crate) fn quote_block(body: &str) -> String {
    if body.is_empty() {
        return "> ".to_owned();
    }
    let mut out = String::new();
    for (index, line) in body.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        if index > 0 && line.is_empty() {
            out.push('>');
        } else {
            out.push_str("> ");
            out.push_str(line);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn term_lines_merge_break_runs_and_drop_the_closing_line_end() {
        let pieces = [
            Piece::Soft,
            Piece::text("a"),
            Piece::Soft,
            Piece::Hard,
            Piece::text("b"),
            Piece::Hard,
            Piece::Space,
            Piece::Hard,
        ];
        assert_eq!(term_lines(&pieces, true), "a\nb\n ");
        assert_eq!(term_lines(&pieces, false), " a \nb\n ");
    }

    #[cfg(feature = "latex")]
    #[test]
    fn inline_scope_content_fills_apart_from_its_delimiters() {
        let pieces = vec![
            Piece::text("A"),
            Piece::Space,
            Piece::text("note\\footnote{"),
            Piece::text("alpha"),
            Piece::Space,
            Piece::text("beta"),
            Piece::Space,
            Piece::text("gamma"),
            Piece::text("}"),
            Piece::Space,
            Piece::text("tail"),
        ];
        let scopes = vec![IndentScope {
            start: 3,
            end: 8,
            indent: Indent::Add(2),
        }];
        // The opening needs room for the closing brace only, not for the first word.
        assert_eq!(
            fill_indented(&pieces, &scopes, 17, WrapMode::Auto),
            "A note\\footnote{alpha\n  beta gamma}\ntail"
        );
        assert_eq!(
            fill_indented(&pieces, &scopes, 16, WrapMode::Auto),
            "A\nnote\\footnote{alpha\n  beta gamma}\ntail"
        );
        // The last word fits without the closing brace.
        assert_eq!(
            fill_indented(&pieces, &scopes, 12, WrapMode::Auto),
            "A\nnote\\footnote{alpha\n  beta gamma}\ntail"
        );
    }

    #[test]
    fn word_line_metrics_join_the_parts_around_the_outer_breaks() {
        let word = ["ab", "c\nbody\nd", "e", "\nfg", "h"];
        assert_eq!(word_line_metrics(&word, 0), (3, true, 3));
        assert_eq!(word_line_metrics(&["中", "\nx"], 0), (2, true, 1));
        assert_eq!(word_line_metrics(&["ab", "c"], 3), (3, false, 3));
    }

    #[test]
    fn fill_wraps_at_column_boundary() {
        let pieces = vec![
            Piece::Text("hello".into()),
            Piece::Space,
            Piece::Text("world".into()),
        ];
        assert_eq!(fill(&pieces, 72, WrapMode::Auto), "hello world");
        assert_eq!(fill(&pieces, 8, WrapMode::Auto), "hello\nworld");
    }

    #[test]
    fn fill_collapses_spaces_and_keeps_runs_together() {
        let pieces = vec![
            Piece::Space,
            Piece::Text("ab".into()),
            Piece::Text("cd".into()),
            Piece::Space,
            Piece::Space,
            Piece::Text("ef".into()),
            Piece::Space,
        ];
        assert_eq!(fill(&pieces, 72, WrapMode::Auto), "abcd ef");
    }

    #[test]
    fn fill_treats_empty_text_as_no_word() {
        let between = vec![
            Piece::Text("a".into()),
            Piece::Space,
            Piece::Text("".into()),
            Piece::Space,
            Piece::Text("b".into()),
        ];
        assert_eq!(fill(&between, 72, WrapMode::Auto), "a b");
        let leading = vec![
            Piece::Text("".into()),
            Piece::Space,
            Piece::Text("b".into()),
        ];
        assert_eq!(fill(&leading, 72, WrapMode::Auto), "b");
    }

    #[test]
    fn fill_drops_a_space_at_a_line_a_word_breaks_onto() {
        let before = vec![
            Piece::text("a"),
            Piece::Space,
            Piece::text("\nb"),
            Piece::Space,
            Piece::text("c"),
        ];
        assert_eq!(fill(&before, 72, WrapMode::Auto), "a\nb c");
        let after = vec![Piece::text("a\n"), Piece::Space, Piece::text("b")];
        assert_eq!(fill(&after, 72, WrapMode::Auto), "a\nb");
    }

    #[test]
    fn fill_honors_hard_break() {
        let pieces = vec![
            Piece::Text("a".into()),
            Piece::Hard,
            Piece::Text("b".into()),
        ];
        assert_eq!(fill(&pieces, 72, WrapMode::Auto), "a\nb");
    }

    #[test]
    fn fill_offset_shifts_first_line_wrap() {
        let pieces = vec![
            Piece::Text("aa".into()),
            Piece::Space,
            Piece::Text("bb".into()),
        ];
        assert_eq!(fill_offset(&pieces, 6, 3, WrapMode::Auto), "aa\nbb");
        assert_eq!(fill_offset(&pieces, 8, 3, WrapMode::Auto), "aa bb");
    }

    #[test]
    fn fill_none_never_wraps_and_softens_breaks() {
        let pieces = vec![
            Piece::Text("hello".into()),
            Piece::Soft,
            Piece::Text("world".into()),
            Piece::Space,
            Piece::Text("again".into()),
        ];
        assert_eq!(fill(&pieces, 4, WrapMode::None), "hello world again");
    }

    #[test]
    fn fill_preserve_keeps_soft_breaks_but_does_not_reflow() {
        let pieces = vec![
            Piece::Text("hello".into()),
            Piece::Soft,
            Piece::Text("world".into()),
            Piece::Space,
            Piece::Text("again".into()),
        ];
        assert_eq!(fill(&pieces, 4, WrapMode::Preserve), "hello\nworld again");
    }

    #[test]
    fn fill_auto_treats_soft_break_as_a_reflow_point() {
        let pieces = vec![
            Piece::Text("hello".into()),
            Piece::Soft,
            Piece::Text("world".into()),
        ];
        assert_eq!(fill(&pieces, 72, WrapMode::Auto), "hello world");
        assert_eq!(fill(&pieces, 8, WrapMode::Auto), "hello\nworld");
    }

    #[test]
    fn indent_block_applies_hanging_prefixes() {
        assert_eq!(indent_block("a\nb\n\nc", "- ", "  "), "- a\n  b\n\n  c");
    }

    #[test]
    fn fill_into_applies_first_and_continuation_prefixes() {
        let pieces = vec![
            Piece::Text("alpha".into()),
            Piece::Space,
            Piece::Text("beta".into()),
            Piece::Space,
            Piece::Text("gamma".into()),
        ];
        let mut out = String::new();
        fill_into(&mut out, &pieces, 8, WrapMode::Auto, "- ", "  ");
        assert_eq!(out, "- alpha\n  beta\n  gamma");
    }

    #[test]
    fn fill_into_leaves_blank_continuation_lines_unprefixed() {
        let pieces = vec![Piece::Text("a\n\nb".into())];
        let mut out = String::new();
        fill_into(&mut out, &pieces, 72, WrapMode::Auto, "> ", "> ");
        assert_eq!(out, "> a\n\n> b");
    }

    #[test]
    fn fill_into_empty_pieces_with_empty_prefixes_produce_nothing() {
        let mut out = String::new();
        fill_into(&mut out, &[], 72, WrapMode::Auto, "", "");
        assert!(out.is_empty());
    }

    #[test]
    fn fill_into_appends_to_existing_buffer() {
        let mut out = String::from("head\n");
        fill_into(
            &mut out,
            &[Piece::Text("body".into())],
            72,
            WrapMode::Auto,
            "- ",
            "  ",
        );
        assert_eq!(out, "head\n- body");
    }

    #[test]
    fn fill_into_with_empty_prefixes_equals_fill_across_shapes() {
        let shapes: Vec<Vec<Piece>> = vec![
            vec![],
            vec![Piece::Text("one".into())],
            vec![
                Piece::Text("one".into()),
                Piece::Space,
                Piece::Text("two".into()),
            ],
            vec![
                Piece::Text("a".into()),
                Piece::Hard,
                Piece::Text("b".into()),
            ],
            vec![
                Piece::Text("xx".into()),
                Piece::Soft,
                Piece::Text("yy".into()),
                Piece::Space,
                Piece::Text("zzzzzz".into()),
            ],
        ];
        for shape in &shapes {
            for &width in &[1usize, 3, 5, 8, 72] {
                for wrap in [WrapMode::Auto, WrapMode::None, WrapMode::Preserve] {
                    let mut out = String::new();
                    fill_into(&mut out, shape, width, wrap, "", "");
                    assert_eq!(out, fill(shape, width, wrap));
                }
            }
        }
    }

    #[test]
    fn fill_into_reproduces_grouped_layout() {
        // With empty prefixes the streamed layout must equal `fill_groups`.
        let pieces = vec![
            Piece::Text("see".into()),
            Piece::Space,
            Piece::Text("a-very-long-link-label".into()),
            Piece::Text("(target)".into()),
            Piece::Space,
            Piece::Text("end".into()),
        ];
        let groups = [(2usize, 4usize)];
        for &width in &[6usize, 10, 20, 72] {
            let expected = fill_groups(&pieces, &groups, width, 0, false, WrapMode::Auto);
            let mut out = String::new();
            let mut sink = LineSink::plain(&mut out);
            fill_pieces(
                &mut sink,
                &pieces,
                width.max(1),
                0,
                false,
                false,
                &groups,
                &[],
            );
            assert_eq!(out, expected);
        }
    }

    #[cfg(feature = "plain")]
    #[test]
    fn fill_paragraph_breaks_an_opening_space_the_first_word_overflows() {
        let pieces = [
            Piece::Space,
            Piece::text("abcdefgh"),
            Piece::Space,
            Piece::text("i"),
        ];
        assert_eq!(
            fill_paragraph(&pieces, 5, true, WrapMode::Auto),
            ("\nabcdefgh\ni".to_owned(), true)
        );
        assert_eq!(
            fill_paragraph(&pieces, 9, true, WrapMode::Auto),
            (" abcdefgh\ni".to_owned(), false)
        );
        assert_eq!(
            fill_paragraph(&pieces, 10, false, WrapMode::Auto),
            ("abcdefgh i".to_owned(), false)
        );
    }
}
