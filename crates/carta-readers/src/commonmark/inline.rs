//! Parse leaf text into inline nodes, resolving links before emphasis.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use carta_ast::{Attr, Inline, Text};
use carta_core::{Extension, Extensions};

use super::attr;
use super::emphasis::{delimiter_literal, process_emphasis, resolve_mark};
use super::resolve::RefContext;
use super::scan::{char_at, is_ascii_punctuation};
use super::{ExampleMap, RefMap};
use crate::emoji;
use crate::inline_scan::is_unicode_whitespace;
use crate::smart_fold::{fold_dash_run_thirds, fold_ellipsis_run};

mod cite_cache;
mod helpers;
mod links;
mod native_span;
mod tokens;

use cite_cache::CiteCache;

use native_span::pair_native_spans;
pub(super) use native_span::span_scopes;

/// A node in the in-progress inline list. Delimiter runs stay as nodes until emphasis resolution.
#[derive(Debug, Clone)]
pub(super) enum Node {
    Text(String),
    Inline(Inline),
    SoftBreak,
    LineBreak,
    Delimiter(Delimiter),
    /// An inline attribute block, attached to the node before it when the list collapses.
    Attributes(Box<Attr>),
    /// A slot vacated during emphasis resolution: its former content was folded into a wrapping
    /// inline. Emitted by [`process_emphasis`] and dropped by [`collapse`].
    Empty,
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone)]
pub(super) struct Delimiter {
    pub(super) ch: u8,
    pub(super) count: usize,
    pub(super) can_open: bool,
    pub(super) can_close: bool,
    /// Whether this is an image opener (`![`).
    pub(super) image: bool,
    /// Source index just past a bracket opener, where its raw label text begins. Unused otherwise.
    pub(super) text_start: usize,
    /// Whether this bracket opener is still eligible to form a link or image. Non-bracket
    /// delimiters leave this `false` (the field is unused for them).
    ///
    /// A `[` opener is deactivated when a link is successfully built whose text span contains
    /// it: a link may not contain another link. On `]`, an inactive opener is popped and
    /// literalized without attempting any link-target parse (spec §6.3, rule 6).
    pub(super) active: bool,
    /// The citation count at the moment this bracket opened. If the bracket later resolves to a
    /// single citation, any bare citations counted while scanning its interior are discarded along
    /// with their nodes, so the count rewinds to this value first. Unused for non-bracket
    /// delimiters.
    pub(super) cite_count_at_open: i32,
}

/// Run the gated highlight-mark pass and emphasis resolution over a node list, then collapse it into
/// inlines, the shared finishing sequence for a parsed inline run, a span body, and a link label.
fn resolve_inline_nodes(mut nodes: Vec<Node>, ext: Extensions, markdown: bool) -> Vec<Inline> {
    if ext.contains(Extension::Mark) {
        resolve_mark(&mut nodes, ext, markdown);
    }
    process_emphasis(&mut nodes, 0, ext, markdown);
    collapse(nodes, ext.contains(Extension::IgnoreLineBreaks))
}

/// The character ending just before byte offset `at`, or `None` at the start of `text`.
pub(super) fn char_before(text: &str, at: usize) -> Option<char> {
    text.get(..at).and_then(|head| head.chars().next_back())
}

pub(super) fn parse_inlines(
    text: &str,
    refs: &RefMap,
    notes: RefContext,
    ext: Extensions,
) -> Vec<Inline> {
    parse_inlines_shared(text, refs, notes, ext, &CiteCache::anchored_to(text))
}

/// [`parse_inlines`] over a subslice of an enclosing parse's buffer, sharing that parse's
/// citation memo so a bracket the enclosing scan already resolved replays instead of recomputing.
#[allow(clippy::similar_names)]
fn parse_inlines_shared(
    text: &str,
    refs: &RefMap,
    notes: RefContext,
    ext: Extensions,
    cite_cache: &CiteCache,
) -> Vec<Inline> {
    let mut parser = InlineParser {
        text,
        pos: 0,
        nodes: Vec::new(),
        refs,
        notes,
        ext,
        bracket_stack: Vec::new(),
        inactive_link_prefix: 0,
        cite_cache,
        interesting: interesting_chars(ext),
        backtick_runs: None,
        html_closing: std::cell::OnceCell::new(),
        raw_tex_groups: std::cell::OnceCell::new(),
        raw_tex_verbatim_groups: std::cell::OnceCell::new(),
        raw_tex_environments: std::cell::OnceCell::new(),
        wiki_failed_until: 0,
        last_atom: None,
        url_run: None,
    };
    parser.run();
    let mut inlines = resolve_inline_nodes(parser.nodes, ext, notes.markdown);
    if ext.contains(Extension::Autolink) {
        super::autolink::autolink_inlines(&mut inlines, notes.markdown);
    }
    if ext.contains(Extension::NativeSpans) {
        inlines = pair_native_spans(inlines);
    }
    inlines
}

/// Parse standalone text (a document metadata value) into inlines with no reference context, so
/// footnote and example references in the text resolve to nothing. `markdown` selects the markdown
/// dialect's inline rules, matching the dialect the document body is parsed under.
pub(crate) fn parse_meta_inlines(text: &str, ext: Extensions, markdown: bool) -> Vec<Inline> {
    let definitions = super::FootnoteDefs::new();
    let macros = super::resolve::macros::Context::for_source(text, ext, &definitions);
    let mut options = carta_core::ReaderOptions::default();
    options.extensions = ext;
    options.greedy_paragraphs = markdown;
    parse_meta_inlines_with_options(text, &options, macros.as_ref())
}

pub(super) fn parse_meta_inlines_with_options(
    text: &str,
    options: &carta_core::ReaderOptions,
    macros: Option<&super::resolve::macros::Context<'_>>,
) -> Vec<Inline> {
    let ext = options.extensions;
    let markdown = options.greedy_paragraphs;
    let defined = BTreeSet::new();
    let by_id = BTreeMap::new();
    let examples = ExampleMap::new();
    let refs = RefMap::new();
    let cite_count = Cell::new(0);
    let cite_budget = super::resolve::cite_budget_for(text.len());
    let notes = RefContext {
        defined: &defined,
        by_id: &by_id,
        macros,
        directory: super::origin::first_directory(options),
        in_definition: false,
        markdown,
        indent_width: super::indent_width(options),
        examples: &examples,
        cite_count: &cite_count,
        cite_budget: &cite_budget,
    };
    let mut inlines = parse_inlines(text, &refs, notes, ext);
    if let Some(macros) = macros {
        macros.inlines(&mut inlines);
    }
    inlines
}

pub(super) fn raw_tex_block_prefix(text: &str) -> Option<usize> {
    let command = text.trim_start_matches([' ', '\t']);
    let name = command
        .strip_prefix('\\')?
        .split(|c: char| !c.is_ascii_alphanumeric())
        .next()?;
    if name.is_empty()
        || matches!(name, "begin" | "end")
        || (name != "let" && tokens::is_inline_tex_command(name))
    {
        return None;
    }
    let inlines = parse_meta_inlines(command, Extensions::from_list(&[Extension::RawTex]), false);
    let Inline::RawInline(format, source) = inlines.first()? else {
        return None;
    };
    if format.0 != "tex" {
        return None;
    }
    let remainder = command.get(source.len()..)?;
    if name != "let" && !remainder.trim().is_empty() {
        return None;
    }
    Some(text.len() - command.len() + source.trim_end_matches([' ', '\t']).len())
}

/// A link label may hold at most 999 characters between its brackets (`CommonMark`, "Links"). A
/// UTF-8 character is at most four bytes, so a span longer than this in bytes exceeds that
/// character bound. Reference lookups treat such a span as no label at all (skipping extraction,
/// normalization, and the map lookup) regardless of what definitions exist, which also keeps a
/// close's label work bounded on adversarially nested brackets.
const MAX_LABEL_BYTES: usize = 999 * 4;

struct InlineParser<'a> {
    text: &'a str,
    /// Cursor as a byte offset into `text`; every mutation lands on a UTF-8 character boundary.
    pos: usize,
    nodes: Vec<Node>,
    refs: &'a RefMap,
    notes: RefContext<'a>,
    ext: Extensions,
    /// Indices into `nodes` for each open `[` or `![` delimiter, in parse order. O(1) lookup of
    /// the most recent bracket opener instead of a backward scan through all nodes.
    bracket_stack: Vec<usize>,
    /// Non-image openers before this stack position already cannot form links.
    inactive_link_prefix: usize,
    /// Resolved-citation memo shared with the parses this one spawns over subslices of `text`.
    cite_cache: &'a CiteCache,
    /// For each ASCII code, whether a character can start a syntactic construct under the active
    /// extensions. Everything else is ordinary text a run scan can skip over in one step.
    interesting: [bool; 128],
    /// Byte offsets of every maximal backtick run in `text`, grouped by run length and ascending
    /// within each group. Built lazily on the first code-span attempt (`None` until then, so
    /// backtick-free text pays nothing) and immutable afterwards: it stays valid because `text`
    /// never changes during inline parsing. A feature that mutated the buffer mid-parse would have
    /// to rebuild it.
    backtick_runs: Option<BTreeMap<usize, Vec<usize>>>,
    /// Last terminators bound failed HTML scans when many openers have no close.
    html_closing: std::cell::OnceCell<[Option<usize>; 4]>,
    /// Group opener offsets mapped to their closing ends, built on the first raw-TeX group scan.
    raw_tex_groups: std::cell::OnceCell<tokens::TexGroups>,
    /// Verbatim arguments keep percent characters as literal text.
    raw_tex_verbatim_groups: std::cell::OnceCell<tokens::TexGroups>,
    /// Environment opening-group ends mapped to their matching closing-marker ends.
    raw_tex_environments: std::cell::OnceCell<BTreeMap<usize, usize>>,
    wiki_failed_until: usize,
    /// The latest text an inline attribute block treats as one indivisible token (a decoded
    /// entity, a folded dash run), so a following block attaches to all of it and nothing before.
    last_atom: Option<TextAtom>,
    /// How far the bare-URL test of [`InlineParser::in_bare_url`] has scanned, and whether the
    /// whitespace-delimited run reaching that point holds a URL start.
    url_run: Option<(usize, bool)>,
}

/// A byte range of the text node at `node` pushed as one token.
#[derive(Debug, Clone, Copy)]
struct TextAtom {
    node: usize,
    start: usize,
    end: usize,
}

/// The ASCII characters that can begin an inline construct under `ext`; every other character is
/// ordinary text. Must stay in lockstep with the dispatch arms in [`InlineParser::run`]: any new
/// arm's trigger character has to be marked here, or the construct becomes unreachable mid-text.
fn interesting_chars(ext: Extensions) -> [bool; 128] {
    let smart = ext.contains(Extension::Smart);
    core::array::from_fn(|code| {
        let Ok(byte) = u8::try_from(code) else {
            return false;
        };
        match char::from(byte) {
            '\\' | '`' | '<' | '&' | '\n' | '*' | '_' | '[' | ']' | '!' => true,
            '$' => ext.contains(Extension::TexMathDollars),
            '~' => ext.contains(Extension::Subscript) || ext.contains(Extension::Strikeout),
            '^' => ext.contains(Extension::InlineNotes) || ext.contains(Extension::Superscript),
            '=' => ext.contains(Extension::Mark),
            '@' => ext.contains(Extension::ExampleLists) || ext.contains(Extension::Citations),
            ':' => ext.contains(Extension::Emoji),
            '{' => ext.contains(Extension::Attributes),
            '\'' | '"' | '-' | '.' => smart,
            _ => false,
        }
    })
}

impl InlineParser<'_> {
    fn peek(&self) -> Option<char> {
        char_at(self.text, self.pos)
    }

    fn at(&self, offset: usize) -> Option<char> {
        self.text
            .get(self.pos..)
            .and_then(|rest| rest.chars().nth(offset))
    }

    fn is_interesting(&self, ch: char) -> bool {
        usize::try_from(u32::from(ch))
            .ok()
            .and_then(|code| self.interesting.get(code))
            .copied()
            .unwrap_or(false)
    }

    /// Whether the byte at `pos` begins an interesting construct. Every interesting trigger is an
    /// ASCII character, so a byte `>= 128` (any part of a multi-byte character) is never a boundary
    /// this scan stops on: the run scan can advance one byte at a time and still break only on a
    /// character boundary.
    fn interesting_byte(&self, byte: u8) -> bool {
        byte < 128
            && self
                .interesting
                .get(usize::from(byte))
                .copied()
                .unwrap_or(false)
    }

    fn run(&mut self) {
        while let Some(ch) = self.peek() {
            if !self.is_interesting(ch) {
                let start = self.pos;
                let bytes = self.text.as_bytes();
                while let Some(&next) = bytes.get(self.pos) {
                    if self.interesting_byte(next) {
                        break;
                    }
                    self.pos += 1;
                }
                if let Some(run) = self.text.get(start..self.pos) {
                    self.push_str(run);
                }
                continue;
            }
            match ch {
                '\\' => self.backslash(),
                '`' => self.code_span(),
                '$' if self.ext.contains(Extension::TexMathDollars) => self.dollar_math(),
                '<' => self.left_angle(),
                '&' => self.entity(),
                '\n' => self.line_ending(),
                '*' | '_' => self.emphasis_run(ch as u8),
                '~' if self.ext.contains(Extension::Subscript)
                    && self.ext.contains(Extension::ShortSubsuperscripts)
                    && self.try_short_script('~') => {}
                '~' if self.ext.contains(Extension::Subscript)
                    || self.ext.contains(Extension::Strikeout) =>
                {
                    self.emphasis_run(b'~');
                }
                '^' if self.ext.contains(Extension::InlineNotes)
                    && self.at(1) == Some('[')
                    && self.try_inline_note() => {}
                '^' if self.ext.contains(Extension::Superscript)
                    && self.ext.contains(Extension::ShortSubsuperscripts)
                    && self.try_short_script('^') => {}
                '^' if self.ext.contains(Extension::Superscript) => self.emphasis_run(b'^'),
                '=' if self.ext.contains(Extension::Mark) => self.emphasis_run(b'='),
                '@' if self.ext.contains(Extension::ExampleLists)
                    || self.ext.contains(Extension::Citations) =>
                {
                    self.at_sign();
                }
                ':' if self.ext.contains(Extension::Emoji) && self.try_emoji() => {}
                '{' if self.try_inline_attributes() => {}
                '\'' | '"' if self.ext.contains(Extension::Smart) => self.emphasis_run(ch as u8),
                '-' if self.ext.contains(Extension::Smart) => self.smart_dash(),
                '.' if self.ext.contains(Extension::Smart) => self.smart_period(),
                '[' if self.try_wikilink(false) => {}
                '[' => {
                    self.pos += 1;
                    self.push_open_bracket(false);
                }
                '!' if !self.notes.markdown
                    && (self.ext.contains(Extension::WikilinksTitleAfterPipe)
                        || self.ext.contains(Extension::WikilinksTitleBeforePipe))
                    && self.at(1) == Some('[')
                    && self.at(2) == Some('[') =>
                {
                    self.pos += 1;
                    self.push_text('!');
                }
                '!' if self.try_wikilink(true) => {}
                '!' if self.at(1) == Some('[') => {
                    self.pos += 2;
                    self.push_open_bracket(true);
                }
                ']' => self.close_bracket(),
                _ => {
                    self.pos += ch.len_utf8();
                    self.push_text(ch);
                }
            }
        }
    }

    fn push_text(&mut self, ch: char) {
        if let Some(Node::Text(text)) = self.nodes.last_mut() {
            text.push(ch);
        } else {
            self.nodes.push(Node::Text(ch.to_string()));
        }
    }

    fn push_str(&mut self, value: &str) {
        if let Some(Node::Text(text)) = self.nodes.last_mut() {
            text.push_str(value);
        } else {
            self.nodes.push(Node::Text(value.to_owned()));
        }
    }

    /// Push text that an inline attribute block treats as one token.
    fn push_atom(&mut self, value: &str) {
        let start = match self.nodes.last() {
            Some(Node::Text(text)) => text.len(),
            _ => 0,
        };
        self.push_str(value);
        self.last_atom = Some(TextAtom {
            node: self.nodes.len().saturating_sub(1),
            start,
            end: start + value.len(),
        });
    }

    /// Consume an attribute block at the cursor, splitting the token it attaches to off the end of
    /// the text before it. False when no non-empty attribute block starts here.
    fn try_inline_attributes(&mut self) -> bool {
        if !self.ext.contains(Extension::Attributes)
            || (self.ext.contains(Extension::Autolink) && self.in_bare_url())
        {
            return false;
        }
        let Some((attr, next)) = self.scan_attr_block() else {
            return false;
        };
        self.pos = next;
        let last = self.nodes.len().saturating_sub(1);
        let atom = self
            .last_atom
            .filter(|atom| atom.node == last)
            .map(|atom| (atom.start, atom.end));
        if let Some(Node::Text(text)) = self.nodes.last_mut() {
            let split = last_token_start(text, atom);
            if split > 0
                && let Some(token) = text.get(split..).map(str::to_owned)
            {
                text.truncate(split);
                self.nodes.push(Node::Text(token));
            }
        }
        self.nodes.push(Node::Attributes(Box::new(attr)));
        true
    }

    /// Whether the run of text before the cursor, up to whitespace or `<`, holds a bare URL or
    /// `www.` host, which the autolink pass extends over a following brace. Each call scans only
    /// the text since the previous one.
    fn in_bare_url(&mut self) -> bool {
        let (scanned, mut seen) = self
            .url_run
            .filter(|&(scanned, _)| scanned <= self.pos)
            .unwrap_or((0, false));
        let tail = self.text.get(scanned..self.pos).unwrap_or_default();
        let mut from = scanned.saturating_sub(3);
        if let Some((offset, boundary)) = tail
            .char_indices()
            .rev()
            .find(|&(_, ch)| ch.is_whitespace() || ch == '<')
        {
            seen = false;
            from = scanned + offset + boundary.len_utf8();
        }
        let window = self
            .text
            .get(self.text.floor_char_boundary(from)..self.pos)
            .unwrap_or_default();
        seen |= window.contains("://") || window.contains("www.");
        self.url_run = Some((self.pos, seen));
        seen
    }
}

/// Where the last token of `text` starts: the trailing atom (a byte range pushed as one token)
/// when it ends the text, else a trailing run of spaces, a trailing run of letters, marks and
/// numbers after any atom, or the last character.
fn last_token_start(text: &str, atom: Option<(usize, usize)>) -> usize {
    if let Some((start, end)) = atom
        && end == text.len()
        && text.is_char_boundary(start)
    {
        return start;
    }
    let floor = atom
        .map(|(_, end)| end)
        .filter(|&end| end < text.len() && text.is_char_boundary(end))
        .unwrap_or(0);
    let tail = text.get(floor..).unwrap_or_default();
    let Some(last) = tail.chars().next_back() else {
        return floor;
    };
    let keep: fn(char) -> bool = if matches!(last, ' ' | '\t') {
        |ch| matches!(ch, ' ' | '\t')
    } else if attr::is_alphanumeric_or_mark(last) {
        attr::is_alphanumeric_or_mark
    } else {
        return floor + tail.len() - last.len_utf8();
    };
    floor + tail.trim_end_matches(keep).len()
}

/// Attach an inline attribute block to the inlines of the token before it. A lone link, image,
/// code span, or span takes the block's attributes ahead of its own; anything else is wrapped in a
/// span flagged `wrapper`.
fn attach_attributes(mut attr: Attr, mut target: Vec<Inline>) -> Inline {
    if target.len() == 1
        && let Some(mut inline) = target.pop()
    {
        if let Inline::Link(own, ..)
        | Inline::Image(own, ..)
        | Inline::Code(own, _)
        | Inline::Span(own, _) = &mut inline
        {
            attr::merge(&mut attr, std::mem::take(own.as_mut()));
            **own = attr;
            return inline;
        }
        target.push(inline);
    }
    Inline::Span(Box::new(attr::wrapper(attr)), target)
}

/// Collapse the node list into final inlines: leftover delimiters become text, adjacent text is
/// merged, and text is split into `Str`/`Space` runs.
pub(super) fn collapse(nodes: Vec<Node>, merge_styles: bool) -> Vec<Inline> {
    let mut text = String::new();
    // Where the latest text node starts in `text`: the token an attribute block attaches to.
    let mut token_start = 0;
    let mut out: Vec<Inline> = Vec::new();
    let flush = |text: &mut String, out: &mut Vec<Inline>| {
        if !text.is_empty() {
            push_text_inlines(out, text);
            text.clear();
        }
    };
    for node in nodes {
        match node {
            Node::Text(t) => {
                token_start = text.len();
                text.push_str(&t);
            }
            Node::Delimiter(d) => {
                // The `!` lives in the `image` flag, not a node; restore it here.
                if d.image {
                    text.push('!');
                }
                token_start = text.len();
                text.push_str(&delimiter_literal(d.ch, d.count));
            }
            Node::Attributes(attr) => {
                let target = if text.is_empty() {
                    out.pop().map(|inline| vec![inline])
                } else {
                    let token = text
                        .get(token_start..)
                        .map(str::to_owned)
                        .unwrap_or_default();
                    text.truncate(text.len() - token.len());
                    flush(&mut text, &mut out);
                    let mut inlines = Vec::new();
                    push_text_inlines(&mut inlines, &token);
                    Some(inlines)
                };
                // A block with nothing before it is dropped.
                if let Some(target) = target {
                    out.push(attach_attributes(*attr, target));
                }
            }
            Node::Inline(mut inline) => {
                flush(&mut text, &mut out);
                if let Some(previous) = out.last_mut() {
                    match (previous, &mut inline) {
                        (Inline::Superscript(previous), Inline::Superscript(content))
                        | (Inline::Subscript(previous), Inline::Subscript(content)) => {
                            previous.append(content);
                            continue;
                        }
                        (Inline::Emph(previous), Inline::Emph(content))
                        | (Inline::Strong(previous), Inline::Strong(content))
                        | (Inline::Strikeout(previous), Inline::Strikeout(content))
                            if merge_styles =>
                        {
                            previous.append(content);
                            continue;
                        }
                        _ => {}
                    }
                }
                out.push(inline);
            }
            Node::SoftBreak => {
                flush(&mut text, &mut out);
                out.push(Inline::SoftBreak);
            }
            Node::LineBreak => {
                flush(&mut text, &mut out);
                out.push(Inline::LineBreak);
            }
            Node::Empty => {}
        }
    }
    flush(&mut text, &mut out);
    out
}

/// Split a text run into `Str` tokens separated by `Space` inlines, collapsing each run of
/// spaces to a single `Space`.
fn push_text_inlines(out: &mut Vec<Inline>, text: &str) {
    // ASCII spaces permit byte scanning and one copy per word.
    let bytes = text.as_bytes();
    // Reserve once for at most one `Space` per space and one `Str` per word.
    let spaces = memchr::memchr_iter(b' ', bytes).count();
    out.reserve(spaces * 2 + 1);
    let mut i = 0;
    while let Some(&byte) = bytes.get(i) {
        if byte == b' ' {
            while bytes.get(i) == Some(&b' ') {
                i += 1;
            }
            out.push(Inline::Space);
        } else {
            let start = i;
            while bytes.get(i).is_some_and(|&b| b != b' ') {
                i += 1;
            }
            if let Some(word) = text.get(start..i) {
                out.push(Inline::Str(Text::from(word)));
            }
        }
    }
}

pub(super) fn flanking(ch: u8, before: Option<char>, after: Option<char>) -> (bool, bool) {
    let before_ws = before.is_none_or(is_unicode_whitespace);
    let after_ws = after.is_none_or(is_unicode_whitespace);
    let before_punct = before.is_some_and(is_punctuation);
    let after_punct = after.is_some_and(is_punctuation);

    let left_flanking = !after_ws && (!after_punct || before_ws || before_punct);
    let right_flanking = !before_ws && (!before_punct || after_ws || after_punct);

    match ch {
        b'_' => {
            let can_open = left_flanking && (!right_flanking || before_punct);
            let can_close = right_flanking && (!left_flanking || after_punct);
            (can_open, can_close)
        }
        // `~`/`^` anchor only on whitespace; the rule-of-three guard still applies on top.
        b'~' | b'^' => (!after_ws, !before_ws),
        _ => (left_flanking, right_flanking),
    }
}

/// Open/close eligibility for a smart-quote run at a boundary. A run opens only when it is
/// left-flanking and not glued to a preceding letter or digit, and closes only when it is
/// right-flanking and not glued to a following letter or digit. The leftover-curly fallback then
/// turns an unmatched single quote into an apostrophe and an unmatched double quote into an opener.
pub(super) fn quote_flanking(_ch: u8, before: Option<char>, after: Option<char>) -> (bool, bool) {
    let before_ws = before.is_none_or(is_unicode_whitespace);
    let after_ws = after.is_none_or(is_unicode_whitespace);
    let before_punct = before.is_some_and(is_punctuation);
    let after_punct = after.is_some_and(is_punctuation);
    let before_alnum = before.is_some_and(char::is_alphanumeric);
    let after_alnum = after.is_some_and(char::is_alphanumeric);

    let left_flanking = !after_ws && (!after_punct || before_ws || before_punct);
    let right_flanking = !before_ws && (!before_punct || after_ws || after_punct);

    let can_open = left_flanking && !before_alnum;
    let can_close = right_flanking && !after_alnum;
    (can_open, can_close)
}

/// A Unicode punctuation character per the spec: an ASCII punctuation character or anything in the
/// Unicode `P` (punctuation) or `S` (symbol) general categories.
fn is_punctuation(ch: char) -> bool {
    use unicode_general_category::GeneralCategory::{
        ClosePunctuation, ConnectorPunctuation, CurrencySymbol, DashPunctuation, FinalPunctuation,
        InitialPunctuation, MathSymbol, ModifierSymbol, OpenPunctuation, OtherPunctuation,
        OtherSymbol,
    };
    if ch.is_ascii() {
        return is_ascii_punctuation(ch);
    }
    matches!(
        unicode_general_category::get_general_category(ch),
        ConnectorPunctuation
            | DashPunctuation
            | OpenPunctuation
            | ClosePunctuation
            | InitialPunctuation
            | FinalPunctuation
            | OtherPunctuation
            | MathSymbol
            | CurrencySymbol
            | ModifierSymbol
            | OtherSymbol
    )
}

#[cfg(test)]
#[path = "inline_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "inline_parse_tests.rs"]
mod inline_parse_tests;
