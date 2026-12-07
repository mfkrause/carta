//! Inline parsing of paragraph, heading, caption and cell text.
//!
//! One left-to-right scan produces a flat token list and an opener stack; matching a closer
//! marks its opener and turns every opener above it into literal text. The tree is built from
//! the tokens afterwards, so nesting depth never costs native stack during the scan.

use std::collections::{BTreeMap, BTreeSet};

use super::attr::{self, Attributes};
use crate::char_class::is_letter_or_number;
use crate::smart_fold::{fold_dash_run_thirds, fold_ellipsis_run};

/// Where a link or image points.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Destination {
    /// An inline destination.
    Url(String),
    /// A reference label; empty for the collapsed form `[text][]`.
    Reference(String),
}

/// A container kind built from a matched opener and closer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Group {
    Emph,
    Strong,
    Superscript,
    Subscript,
    Quoted(bool),
    /// Insert, delete or mark, named by its class.
    Edit(&'static str),
    Span,
}

/// A parsed inline node, before references and footnotes are resolved.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Node {
    Text(String),
    LineBreak,
    /// An escaped space.
    Nbsp,
    Group(Group, Vec<Node>, Attributes),
    /// Attributes on a node that has none of its own.
    Wrapped(Attributes, Vec<Node>),
    Code(String, Attributes),
    Math(bool, String),
    Raw(String, String),
    Link {
        image: bool,
        content: Vec<Node>,
        destination: Destination,
        attributes: Attributes,
    },
    Autolink {
        email: bool,
        address: String,
        attributes: Attributes,
    },
    Symbol(String, Attributes),
    Note(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Plain(u8),
    Explicit(u8),
    Edit(u8),
    Quote(u8),
    Bracket { image: bool },
}

#[derive(Debug)]
enum Token {
    /// Literal text; `special` marks a chunk made from one punctuation construct. An empty
    /// ordinary chunk held only a dropped byte order mark; an attribute still wraps it.
    Text(String, bool),
    Node(Node),
    Open {
        kind: Kind,
        literal: &'static str,
        matched: bool,
        /// Pushed after its close attempt failed against an adjacent plain opener.
        failed: bool,
    },
    Close {
        group: Group,
        destination: Option<Destination>,
        image: bool,
        attributes: Attributes,
        /// Closes an opener marked `failed`; such a group drops the attributes after it.
        sealed: bool,
    },
    /// An attribute for the trailing text, applied once unmatched openers are text.
    Attach(Attributes),
    /// A word whose attribute was dropped; it ends the text run like a wrapped word.
    /// `open_regions` counts the failure regions that start inside it and end after it.
    Dropped {
        attributes: Attributes,
        text: String,
        open_regions: usize,
    },
    /// Ends the text run an attribute may wrap, where an attribute after whitespace was dropped.
    RunEnd,
    /// Where a failed closer turned openers into text, with the token index of the lowest;
    /// text after it never joins a wrapper from inside that region. `closer` marks a region
    /// whose last text is the failed closer itself.
    FailEnd {
        start: usize,
        closer: bool,
    },
    /// Where the lowest opener of a `FailEnd` region stood, placed while settling.
    FailStart,
}

struct Scanner<'a> {
    text: &'a str,
    position: usize,
    tokens: Vec<Token>,
    /// Token indices of live openers, innermost last.
    openers: Vec<usize>,
    /// Live openers per kind, so a kind with none skips the stack scan.
    live_counts: BTreeMap<Kind, usize>,
    after_space: bool,
    /// Matching `)` offset per `(` offset, computed on the first `](`.
    parens: Option<BTreeMap<usize, usize>>,
    /// Where the latest attribute ended.
    attribute_end: Option<usize>,
    /// Where the empty attributes right after a line end stop; the chunk there starts the line.
    line_start: Option<usize>,
    /// Keeps the byte order marks that start source chunks.
    keep_marks: bool,
    /// Offsets of the pipes that end table cells, when scanning a table row.
    separators: Option<Vec<usize>>,
    /// The latest raw format search: where it started and the offset that ended it.
    format_search: Option<(usize, usize)>,
    /// The latest note label search: where it started and the offset that ended it.
    label_search: Option<(usize, usize)>,
}

/// The offset of the first of `stops` at or after `start`, or the text's end.
///
/// `search` holds the previous search; a start inside its stop-free span reuses its end, which
/// keeps a long run of openers that each search ahead linear.
fn stop_after(
    text: &str,
    start: usize,
    stops: [char; 4],
    search: &mut Option<(usize, usize)>,
) -> usize {
    if let Some((from, end)) = *search
        && (from..=end).contains(&start)
    {
        return end;
    }
    let end = text
        .get(start..)
        .and_then(|tail| tail.find(stops))
        .map_or(text.len(), |offset| start + offset);
    *search = Some((start, end));
    end
}

fn is_space(byte: Option<u8>) -> bool {
    byte.is_none_or(|byte| matches!(byte, b' ' | b'\t' | b'\n'))
}

/// Parses inline content into the reader's node tree.
///
/// Trailing spaces are dropped; a final line end (left by a trailing whitespace-only line)
/// still ends a hard break or an unclosed verbatim but adds no soft break of its own.
pub(super) fn parse_nodes(text: &str) -> Vec<Node> {
    scan(text.trim_end_matches([' ', '\t']), false)
}

/// Parses a table cell's text, the source right after its opening pipe, without its leading
/// spaces and tabs; trailing whitespace stays. Unindented content sees the pipe as the character
/// before it, so a single quote there is an apostrophe.
pub(super) fn parse_cell(text: &str) -> Vec<Node> {
    let row = format!("|{text}");
    let mut scanner = Scanner::new(&row, false);
    scanner.position = 1;
    scanner.skip_cell_indent();
    scanner.after_space = scanner.position > 1;
    scanner.run();
    build(settle(scanner.tokens, false))
}

/// Parses inline content like [`parse_nodes`] but keeps every byte order mark, as the text a
/// heading's key and identifier come from does.
pub(super) fn parse_keeping_marks(text: &str) -> Vec<Node> {
    scan(text.trim_end_matches([' ', '\t']), true)
}

fn scan(text: &str, keep_marks: bool) -> Vec<Node> {
    let mut scanner = Scanner::new(text, keep_marks);
    scanner.run();
    build(settle(scanner.tokens, keep_marks))
}

/// The offsets of the pipes in a table row's text (after its opening `|`) that end cells.
///
/// Each cell is scanned like inline text of its own, so a pipe inside verbatim, an autolink,
/// an attribute, or a link's destination or reference or note label does not end it.
pub(super) fn cell_separators(text: &str) -> Vec<usize> {
    let mut scanner = Scanner::new(text, false);
    scanner.separators = Some(Vec::new());
    scanner.skip_cell_indent();
    scanner.run();
    scanner.separators.unwrap_or_default()
}

impl<'a> Scanner<'a> {
    fn new(text: &'a str, keep_marks: bool) -> Self {
        Self {
            text,
            position: 0,
            tokens: Vec::new(),
            openers: Vec::new(),
            live_counts: BTreeMap::new(),
            after_space: true,
            parens: None,
            attribute_end: None,
            line_start: None,
            keep_marks,
            separators: None,
            format_search: None,
            label_search: None,
        }
    }

    /// Ends the cell at the current pipe and starts the next one afresh.
    fn separate(&mut self) {
        if let Some(separators) = &mut self.separators {
            separators.push(self.position);
        }
        self.position += 1;
        self.tokens.clear();
        self.openers.clear();
        self.live_counts.clear();
        self.attribute_end = None;
        self.after_space = true;
        self.skip_cell_indent();
    }

    fn skip_cell_indent(&mut self) {
        while matches!(self.byte(0), Some(b' ' | b'\t')) {
            self.position += 1;
        }
    }

    fn byte(&self, offset: usize) -> Option<u8> {
        self.text.as_bytes().get(self.position + offset).copied()
    }

    fn rest(&self) -> &str {
        self.text.get(self.position..).unwrap_or_default()
    }

    /// `text` without the byte order mark that starts its chunk, unless marks are kept.
    fn drop_mark<'t>(&self, text: &'t str) -> &'t str {
        match text.strip_prefix('\u{feff}') {
            Some(rest) if !self.keep_marks => rest,
            _ => text,
        }
    }

    fn previous_char(&self) -> Option<char> {
        self.text.get(..self.position)?.chars().next_back()
    }

    fn literal(&mut self, text: &str, special: bool) {
        match self.tokens.last_mut() {
            Some(Token::Text(existing, false)) if !special => existing.push_str(text),
            _ => self.tokens.push(Token::Text(text.to_owned(), special)),
        }
    }

    fn run(&mut self) {
        while let Some(byte) = self.byte(0) {
            if byte == b'|' && self.separators.is_some() {
                self.separate();
                continue;
            }
            let before = self.position;
            match byte {
                b'\\' => self.escape(),
                b'`' => self.verbatim(None),
                b'$' => self.dollar(),
                b'_' | b'*' | b'^' | b'~' => self.delimiter(byte),
                b'{' => self.brace(),
                b'+' | b'=' if self.byte(1) == Some(b'}') => self.edit_closer(byte),
                b'-' => self.hyphens(),
                b'.' => self.dots(),
                b'"' | b'\'' => self.quote(byte),
                b'[' => self.open_bracket(),
                b'!' if self.byte(1) == Some(b'[') => {
                    self.push_opener(Kind::Bracket { image: true }, "![", 2);
                }
                b']' => self.close_bracket(),
                b'<' => self.autolink(),
                b':' => self.symbol(),
                _ => self.ordinary(),
            }
            if self.position == before {
                self.position += 1;
                self.literal(char::from(byte).encode_utf8(&mut [0; 4]), true);
            }
            if byte != b'\\' {
                self.after_space = self
                    .text
                    .get(..self.position)
                    .is_some_and(|done| done.ends_with([' ', '\t', '\n']));
            }
        }
    }

    fn ordinary(&mut self) {
        let length = self
            .rest()
            .bytes()
            .take_while(|byte| {
                !matches!(
                    byte,
                    b'!' | b'"'
                        | b'$'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b':'
                        | b'<'
                        | b'='
                        | b'>'
                        | b'['
                        | b'\\'
                        | b']'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'{'
                        | b'|'
                        | b'}'
                        | b'~'
                )
            })
            .count();
        let Some(chunk) = self.rest().get(..length).filter(|chunk| !chunk.is_empty()) else {
            return;
        };
        // Each source chunk drops one leading byte order mark; dropped attributes leave no token.
        let chunk_start = self.tokens.is_empty()
            || self.line_start == Some(self.position)
            || matches!(
                self.tokens.last(),
                Some(Token::Node(_) | Token::Close { .. })
            );
        // A final line holding only a byte order mark still counts as a line.
        let final_line_end = length == self.rest().len() && chunk.ends_with('\n');
        let mut segments = if self.keep_marks {
            vec![chunk.to_owned()]
        } else {
            split_line_marks(chunk)
        };
        self.position += length;
        if final_line_end && let Some(last) = segments.last_mut() {
            last.pop();
        }
        let mut segments = segments.into_iter();
        let first = segments.next().unwrap_or_default();
        match first.strip_prefix('\u{feff}') {
            Some(rest) if chunk_start && !self.keep_marks => {
                self.tokens.push(Token::Text(rest.to_owned(), false));
            }
            _ if !first.is_empty() => self.literal(&first, false),
            _ => {}
        }
        self.tokens
            .extend(segments.map(|segment| Token::Text(segment, false)));
    }

    fn escape(&mut self) {
        let after = self.rest().get(1..).unwrap_or_default();
        let spaces = after.len() - after.trim_start_matches([' ', '\t']).len();
        let next = after.as_bytes().get(spaces).copied();
        if next == Some(b'\n') {
            // The next line's indentation (a lazy line keeps it) belongs to the break.
            let indent = after.get(spaces + 1..).map_or(0, |line| {
                line.len() - line.trim_start_matches([' ', '\t']).len()
            });
            self.position += 2 + spaces + indent;
            self.tokens.push(Token::Node(Node::LineBreak));
            self.after_space = true;
        } else if spaces > 0 {
            self.position += 2;
            self.tokens.push(Token::Node(Node::Nbsp));
            self.after_space = true;
        } else if let Some(byte) = next.filter(u8::is_ascii_punctuation) {
            self.position += 2;
            self.literal(char::from(byte).encode_utf8(&mut [0; 4]), true);
            self.after_space = false;
        } else {
            self.position += 1;
            self.literal("\\", true);
            self.after_space = false;
        }
    }

    /// Scans a backtick run at the current position; `math` holds the display flag.
    fn verbatim(&mut self, math: Option<bool>) {
        let rest = self.rest();
        let fence = rest.bytes().take_while(|byte| *byte == b'`').count();
        let bytes = rest.as_bytes();
        let mut index = fence;
        let mut end = None;
        while let Some(&byte) = bytes.get(index) {
            match byte {
                b'`' => {
                    let run = bytes
                        .get(index..)
                        .unwrap_or_default()
                        .iter()
                        .take_while(|byte| **byte == b'`')
                        .count();
                    if run == fence {
                        end = Some(index);
                        break;
                    }
                    index += run;
                }
                _ => index += 1,
            }
        }
        let content_end = end.unwrap_or(rest.len());
        let mut content = rest.get(fence..content_end).unwrap_or_default();
        // One space goes on each side where spaces separate the fence from a content backtick.
        if content.starts_with(' ') && content.trim_start_matches(' ').starts_with('`') {
            content = content.get(1..).unwrap_or_default();
        }
        if content.ends_with(' ') && content.trim_end_matches(' ').ends_with('`') {
            content = content.get(..content.len() - 1).unwrap_or_default();
        }
        let content = self.drop_mark(content).to_owned();
        self.position += end.map_or(rest.len(), |end| end + fence);
        if self.rest().starts_with("{=") {
            let start = self.position + 2;
            let close = self.format_end(start);
            let text = self.text;
            if text.as_bytes().get(close) == Some(&b'}') {
                self.position = close + 1;
                if let Some(display) = math {
                    self.literal(if display { "$$" } else { "$" }, true);
                }
                let format = text.get(start..close).unwrap_or_default();
                let format = format.strip_prefix('\u{feff}').unwrap_or(format);
                self.tokens
                    .push(Token::Node(Node::Raw(format.to_owned(), content)));
                return;
            }
        }
        let node = match math {
            Some(display) => Node::Math(display, content),
            None => Node::Code(content, Attributes::default()),
        };
        self.tokens.push(Token::Node(node));
    }

    /// The offset of the first space, tab, line end or `}` at or after `start`, or the text's end.
    fn format_end(&mut self, start: usize) -> usize {
        stop_after(
            self.text,
            start,
            [' ', '\t', '\n', '}'],
            &mut self.format_search,
        )
    }

    fn dollar(&mut self) {
        let run = self.rest().bytes().take_while(|byte| *byte == b'$').count();
        if self.byte(run) != Some(b'`') {
            self.position += run;
            self.literal(&"$".repeat(run), true);
            return;
        }
        let display = run >= 2;
        let marker = if display { 2 } else { 1 };
        if run > marker {
            self.literal(&"$".repeat(run - marker), true);
        }
        self.position += run;
        self.verbatim(Some(display));
    }

    fn has_live(&self, kind: Kind) -> bool {
        self.live_counts.get(&kind).is_some_and(|count| *count > 0)
    }

    fn release(&mut self, token: usize) {
        if let Some(Token::Open { kind, .. }) = self.tokens.get(token)
            && let Some(count) = self.live_counts.get_mut(kind)
        {
            *count = count.saturating_sub(1);
        }
    }

    fn live(&self, kind: Kind) -> Option<usize> {
        if !self.has_live(kind) {
            return None;
        }
        self.openers.iter().rposition(|&token| {
            matches!(self.tokens.get(token), Some(Token::Open { kind: open, .. }) if *open == kind)
        })
    }

    /// Turns every live opener from stack slot `slot` upward into literal text.
    fn kill_from(&mut self, slot: usize) {
        for token in self.openers.split_off(slot) {
            self.release(token);
            if let Some(entry) = self.tokens.get_mut(token)
                && let Token::Open { literal, .. } = entry
            {
                *entry = Token::Text(dead_literal(literal).to_owned(), true);
            }
        }
    }

    /// Like `kill_from`, for a closer that failed here.
    fn fail_from(&mut self, slot: usize) {
        if let Some(&token) = self.openers.get(slot) {
            self.tokens.push(Token::FailEnd {
                start: token,
                closer: false,
            });
        }
        self.kill_from(slot);
    }

    fn push_opener(&mut self, kind: Kind, literal: &'static str, length: usize) {
        self.position += length;
        self.openers.push(self.tokens.len());
        *self.live_counts.entry(kind).or_default() += 1;
        self.tokens.push(Token::Open {
            kind,
            literal,
            matched: false,
            failed: false,
        });
    }

    /// Closes the live opener in stack slot `slot`; false when the content would be empty.
    fn close(&mut self, slot: usize, group: Group, length: usize, allow_empty: bool) -> bool {
        let Some(&token) = self.openers.get(slot) else {
            return false;
        };
        if !allow_empty && token + 1 == self.tokens.len() {
            return false;
        }
        let sealed = matches!(
            self.tokens.get(token),
            Some(Token::Open { failed: true, .. })
        );
        self.kill_from(slot + 1);
        self.release(token);
        self.openers.pop();
        if let Some(Token::Open { matched, .. }) = self.tokens.get_mut(token) {
            *matched = true;
        }
        self.position += length;
        self.tokens.push(Token::Close {
            group,
            destination: None,
            image: false,
            attributes: Attributes::default(),
            sealed,
        });
        true
    }

    /// The stack slot of the lowest live plain opener of `byte`.
    fn lowest_plain(&self, byte: u8) -> Option<usize> {
        self.openers.iter().position(|&token| {
            matches!(self.tokens.get(token), Some(Token::Open { kind: Kind::Plain(open), .. }) if *open == byte)
        })
    }

    fn delimiter(&mut self, byte: u8) {
        let group = plain_group(byte);
        if self.byte(1) == Some(b'}') {
            if let Some(slot) = self.live(Kind::Explicit(byte))
                && self.close(slot, group, 2, false)
            {
                return;
            }
            // A failed explicit closer takes the plain openers of its kind down with it.
            if self.has_live(Kind::Plain(byte))
                && let Some(slot) = self.lowest_plain(byte)
            {
                self.fail_from(slot);
            }
            self.position += 2;
            self.literal(explicit_closer_literal(byte), true);
            return;
        }
        if self.after_space
            && self.has_live(Kind::Plain(byte))
            && let Some(slot) = self.lowest_plain(byte)
        {
            self.kill_from(slot);
        }
        let mut failed = false;
        // Right after `{X`, a plain `X` makes an empty match instead of closing an older one.
        let after_explicit = matches!(
            self.tokens.last(),
            Some(Token::Open { kind: Kind::Explicit(open), .. }) if *open == byte
        );
        if !self.after_space && after_explicit {
            failed = true;
        } else if !self.after_space
            && let Some(slot) = self.live(Kind::Plain(byte))
        {
            if self.close(slot, group, 1, false) {
                return;
            }
            failed = true;
        }
        // An escaped space after the delimiter does not stop it from opening.
        if !is_space(self.byte(1)) {
            // The empty match against `{X` counts only while an older plain `X` is live.
            let failed = failed && (!after_explicit || self.has_live(Kind::Plain(byte)));
            self.push_opener(Kind::Plain(byte), plain_literal(byte), 1);
            if let Some(Token::Open { failed: flag, .. }) = self.tokens.last_mut() {
                *flag = failed;
            }
        } else if failed && let Some(slot) = self.lowest_plain(byte) {
            // A failed closer that cannot open takes every same-kind opener down with it.
            self.kill_from(slot);
        }
    }

    fn brace(&mut self) {
        let next = self.byte(1);
        // With no target and no attribute right before, `{-` and `{_` open a group, not a key.
        let opens = matches!(next, Some(b'-' | b'_'))
            && self.attribute_end != Some(self.position)
            && self.drops_attribute();
        if !opens && let attr::Scan::Complete(attributes, length) = attr::scan(self.rest()) {
            let at_line_start = self.line_start == Some(self.position);
            self.position += length;
            self.attribute_end = Some(self.position);
            if at_line_start && attributes.is_empty() {
                self.line_start = Some(self.position);
            }
            self.attach(attributes);
            return;
        }
        match next {
            Some(byte @ (b'_' | b'*' | b'^' | b'~')) if self.explicit_yields(byte) => {}
            Some(byte @ (b'_' | b'*' | b'^' | b'~')) => {
                self.push_opener(Kind::Explicit(byte), explicit_literal(byte), 2);
            }
            // `{X}` and `{XX}` are text before the closer `X}`.
            Some(byte @ (b'+' | b'=' | b'-'))
                if self.byte(2) == Some(b'}')
                    || (self.byte(2) == Some(byte) && self.byte(3) == Some(b'}')) => {}
            Some(byte @ (b'+' | b'=')) => self.push_opener(Kind::Edit(byte), edit_literal(byte), 2),
            Some(b'-') => self.push_opener(Kind::Edit(b'-'), "{-", 2),
            // `{"}` and `{'}` open a quote like `{"` and `{'`, taking the brace along.
            Some(quote @ (b'"' | b'\'')) => {
                let length = if self.byte(2) == Some(b'}') { 3 } else { 2 };
                let literal = if quote == b'"' { "{\"" } else { "{'" };
                self.push_opener(Kind::Quote(quote), literal, length);
            }
            _ => {}
        }
    }

    /// Whether the `{X` at the current position is text, leaving `X` to scan as a plain
    /// delimiter.
    ///
    /// That happens when `}` follows `{X` directly or after one more `X`, when nothing follows
    /// it, or when `X` can close a live plain opener and the token after the run of further
    /// `X` ends or closes something: whitespace or the end after a nonempty run, `}`, an
    /// attribute, or a closer of a live opener.
    fn explicit_yields(&self, byte: u8) -> bool {
        let rest = self.rest().get(2..).unwrap_or_default();
        let run = rest.bytes().take_while(|next| *next == byte).count();
        let after = rest.get(run..).unwrap_or_default();
        let next = after.as_bytes().first().copied();
        if (next == Some(b'}') && run <= 1) || (next.is_none() && run == 0) {
            return true;
        }
        if !self.has_live(Kind::Plain(byte)) {
            return false;
        }
        let explicit_close = after.as_bytes().get(1) == Some(&b'}');
        match next {
            None | Some(b'}') => true,
            Some(b' ' | b'\t' | b'\n') => run > 0,
            Some(b'{') => matches!(attr::scan(after), attr::Scan::Complete(..)),
            Some(b']') => {
                self.has_live(Kind::Bracket { image: false })
                    || self.has_live(Kind::Bracket { image: true })
            }
            Some(other @ (b'_' | b'*' | b'^' | b'~')) => {
                self.has_live(Kind::Plain(other))
                    || (explicit_close && self.has_live(Kind::Explicit(other)))
            }
            Some(other @ (b'+' | b'=' | b'-')) => {
                explicit_close && self.has_live(Kind::Edit(other))
            }
            Some(_) => false,
        }
    }

    fn edit_closer(&mut self, byte: u8) {
        if let Some(slot) = self.live(Kind::Edit(byte))
            && self.close(slot, Group::Edit(edit_class(byte)), 2, false)
        {
            return;
        }
        self.position += 2;
        self.literal(
            match byte {
                b'+' => "+}",
                b'-' => "-}",
                _ => "=}",
            },
            true,
        );
    }

    fn hyphens(&mut self) {
        let run = self.rest().bytes().take_while(|byte| *byte == b'-').count();
        let closes = self.byte(run) == Some(b'}');
        let count = if closes { run - 1 } else { run };
        if count > 0 {
            self.position += count;
            // A single hyphen stays literal.
            let dashes = if count == 1 {
                "-".to_owned()
            } else {
                fold_dash_run_thirds(count)
            };
            self.literal(&dashes, true);
        }
        if closes {
            self.edit_closer(b'-');
        }
    }

    fn dots(&mut self) {
        let run = self.rest().bytes().take_while(|byte| *byte == b'.').count();
        self.position += run;
        self.literal(&fold_ellipsis_run(run), true);
    }

    fn quote(&mut self, byte: u8) {
        let explicit_close = self.byte(1) == Some(b'}');
        let next = self.byte(1);
        let can_close = if byte == b'"' {
            !self.after_space || matches!(next, Some(b' ' | b'\t' | b'\n'))
        } else {
            !self.after_space
                && !self
                    .rest()
                    .get(1..)
                    .and_then(|tail| tail.chars().next())
                    .is_some_and(is_letter_or_number)
        };
        let length = if explicit_close { 2 } else { 1 };
        if (can_close || explicit_close)
            && let Some(slot) = self.live(Kind::Quote(byte))
            // A quote never closes across another live opener.
            && slot + 1 == self.openers.len()
            && self.close(slot, Group::Quoted(byte == b'"'), length, true)
        {
            return;
        }
        if explicit_close {
            self.position += 2;
            self.literal(
                if byte == b'"' {
                    "\u{201d}}"
                } else {
                    "\u{2019}"
                },
                true,
            );
            return;
        }
        let can_open = byte == b'"'
            || self.after_space
            || self
                .previous_char()
                .is_none_or(|ch| matches!(ch, '(' | '[' | '"' | '\''));
        if can_open {
            self.push_opener(Kind::Quote(byte), if byte == b'"' { "\"" } else { "'" }, 1);
        } else {
            self.position += 1;
            self.literal("\u{2019}", true);
        }
    }

    fn open_bracket(&mut self) {
        if self.byte(1) == Some(b'^') {
            let start = self.position + 2;
            let end = stop_after(
                self.text,
                start,
                [']', ' ', '\t', '\n'],
                &mut self.label_search,
            );
            if self
                .text
                .get(end..)
                .is_some_and(|tail| tail.starts_with(']'))
            {
                let label = self.text.get(start..end).unwrap_or_default().to_owned();
                self.position = end + 1;
                self.tokens.push(Token::Node(Node::Note(label)));
                return;
            }
        }
        self.push_opener(Kind::Bracket { image: false }, "[", 1);
    }

    fn close_bracket(&mut self) {
        if !self.has_live(Kind::Bracket { image: false })
            && !self.has_live(Kind::Bracket { image: true })
        {
            return;
        }
        let Some(slot) = self.openers.iter().rposition(|&token| {
            matches!(
                self.tokens.get(token),
                Some(Token::Open {
                    kind: Kind::Bracket { .. },
                    ..
                })
            )
        }) else {
            return;
        };
        let image = matches!(
            self.openers
                .get(slot)
                .and_then(|&token| self.tokens.get(token)),
            Some(Token::Open {
                kind: Kind::Bracket { image: true },
                ..
            })
        );
        let open = self.position + 1;
        let text = self.text;
        let after = text.get(open..).unwrap_or_default();
        let found = if after.starts_with('(') {
            let parens = self.parens.get_or_insert_with(|| match_parens(text));
            let end = parens.get(&open).map_or(0, |close| close - open + 1);
            inline_destination(after.get(..end).unwrap_or_default()).map(|(url, length)| {
                let url = url
                    .strip_prefix('\u{feff}')
                    .map_or(url.clone(), str::to_owned);
                (Some(Destination::Url(url)), 1 + length)
            })
        } else if let Some(tail) = after.strip_prefix('[') {
            // A label holds no `[`, escaped or not, and its line ends read as spaces.
            tail.find(['[', ']'])
                .filter(|&end| tail.get(end..).is_some_and(|rest| rest.starts_with(']')))
                .map(|end| {
                    let label = tail.get(..end).unwrap_or_default().replace('\n', " ");
                    (Some(Destination::Reference(label)), end + 3)
                })
        } else if after.starts_with('{')
            && (!image || matches!(attr::scan(after), attr::Scan::Complete(..)))
        {
            Some((None, 1))
        } else {
            None
        };
        let Some((destination, length)) = found else {
            // The failed `]` belongs to the region it ends.
            let start = self.openers.get(slot).copied();
            self.kill_from(slot);
            self.position += 1;
            self.literal("]", true);
            if let Some(start) = start {
                self.tokens.push(Token::FailEnd {
                    start,
                    closer: true,
                });
            }
            return;
        };
        let opener = self.openers.get(slot).copied();
        if image
            && destination.is_none()
            && let Some(Token::Open { literal, .. }) =
                opener.and_then(|token| self.tokens.get_mut(token))
        {
            // A span after `![` leaves the `!` as text.
            *literal = "!";
        }
        let image = image && destination.is_some();
        if self.close(slot, Group::Span, length, true)
            && let Some(Token::Close {
                destination: slot_destination,
                image: slot_image,
                ..
            }) = self.tokens.last_mut()
        {
            *slot_destination = destination;
            *slot_image = image;
        }
    }

    fn autolink(&mut self) {
        let rest = self.rest().get(1..).unwrap_or_default();
        let Some(end) = rest.find(['>', '<']) else {
            return;
        };
        if rest.as_bytes().get(end) != Some(&b'>') {
            return;
        }
        let address: String = self
            .drop_mark(rest.get(..end).unwrap_or_default())
            .chars()
            .filter(|ch| *ch != '\n')
            .collect();
        let email = match address.find([':', '@', '.']) {
            Some(index) => address.as_bytes().get(index) == Some(&b'@'),
            None => return,
        };
        self.position += end + 2;
        self.tokens.push(Token::Node(Node::Autolink {
            email,
            address,
            attributes: Attributes::default(),
        }));
    }

    fn symbol(&mut self) {
        let rest = self.rest().get(1..).unwrap_or_default();
        let length = rest
            .bytes()
            .take_while(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'+' | b'-'))
            .count();
        if length == 0 || rest.as_bytes().get(length) != Some(&b':') {
            return;
        }
        let name = rest.get(..length).unwrap_or_default().to_owned();
        self.position += length + 2;
        self.tokens
            .push(Token::Node(Node::Symbol(name, Attributes::default())));
    }

    /// Whether a non-empty attribute here has no target and vanishes.
    fn drops_attribute(&self) -> bool {
        matches!(
            self.tokens.last(),
            None | Some(
                Token::Close { sealed: true, .. }
                    | Token::Open {
                        kind: Kind::Bracket { .. } | Kind::Quote(_),
                        ..
                    }
            )
        )
    }

    /// Applies an inline attribute to the last node or trailing word.
    fn attach(&mut self, attributes: Attributes) {
        if attributes.is_empty() {
            match self.tokens.last() {
                // Even an empty attribute ends an emphasis or edit opener right before it.
                Some(Token::Open {
                    kind: Kind::Plain(_) | Kind::Explicit(_) | Kind::Edit(_),
                    ..
                }) => self.end_opener(),
                // The soft break stays wrappable, but whitespace after the attribute is a space.
                Some(Token::Text(text, _))
                    if text.trim_end_matches([' ', '\t']).ends_with('\n') =>
                {
                    self.tokens.push(Token::Text(String::new(), true));
                    self.line_start = Some(self.position);
                }
                Some(Token::Text(text, _)) if text.ends_with([' ', '\t']) => {
                    self.tokens.push(Token::RunEnd);
                }
                // An empty special chunk keeps the next text a chunk of its own.
                Some(Token::Text(..)) => self.tokens.push(Token::Text(String::new(), true)),
                _ => {}
            }
            return;
        }
        // Sealed groups drop the attribute; brackets and quotes drop it and stay open.
        if self.drops_attribute() {
            return;
        }
        match self.tokens.last_mut() {
            None => {}
            Some(
                Token::Close {
                    attributes: existing,
                    ..
                }
                | Token::Attach(existing),
            ) => existing.extend(attributes),
            Some(Token::Node(node)) => attach_to_node(node, attributes),
            // Text attachment waits until the openers before it are settled.
            Some(
                Token::Text(..)
                | Token::Dropped { .. }
                | Token::RunEnd
                | Token::FailEnd { .. }
                | Token::FailStart,
            ) => {
                self.tokens.push(Token::Attach(attributes));
            }
            Some(Token::Open { .. }) => {
                self.end_opener();
                self.tokens.push(Token::Attach(attributes));
            }
        }
    }

    /// Turns the top opener into text for an attribute right after it. A plain opener whose
    /// close attempt failed then fails as a closer too and takes its kind down with it.
    fn end_opener(&mut self) {
        let Some(top) = self.openers.len().checked_sub(1) else {
            return;
        };
        let slot = match self
            .openers
            .get(top)
            .and_then(|&token| self.tokens.get(token))
        {
            Some(Token::Open {
                kind: Kind::Plain(byte),
                failed: true,
                ..
            }) => self.lowest_plain(*byte).unwrap_or(top),
            _ => top,
        };
        self.kill_from(slot);
    }
}

fn is_break(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n')
}

/// The trailing text run of settled tokens that an attribute may wrap.
#[derive(Default)]
struct Run {
    /// The index of the run's first token.
    start: usize,
    /// The offset just past the last word break in the first token's text.
    last_break: Option<usize>,
    /// Whether that break ends a line.
    after_newline: bool,
    /// Whether the run starts at a chunk that held only a dropped byte order mark.
    after_mark: bool,
    /// Failure regions entered from their end.
    regions: usize,
    /// Whether text of such a region lies in the run.
    region_text: bool,
}

/// Finds the trailing text run; the scan stops at the last word break, so long runs stay linear.
fn trailing_run(tokens: &[Token]) -> Run {
    let mut run = Run {
        start: tokens.len(),
        ..Run::default()
    };
    // Whether nothing but a region's own failed closer lies between here and a failure end.
    let mut at_fail_end = false;
    let mut closer_pending = false;
    for (index, token) in tokens.iter().enumerate().rev() {
        match token {
            Token::Text(text, special) => {
                run.start = index;
                run.region_text |= run.regions > 0 && !text.is_empty();
                at_fail_end &= closer_pending && *special;
                closer_pending = false;
                if *special {
                    continue;
                }
                if text.is_empty() {
                    run.after_mark = true;
                    break;
                }
                if let Some(offset) = text.rfind(is_break) {
                    run.last_break = Some(offset + 1);
                    // A lazy line's indentation still leaves its first word at the line start.
                    run.after_newline = text
                        .get(..=offset)
                        .is_some_and(|line| line.trim_end_matches([' ', '\t']).ends_with('\n'));
                    break;
                }
            }
            Token::FailEnd { closer, .. } => {
                run.start = index;
                run.regions += 1;
                at_fail_end = true;
                closer_pending = *closer;
            }
            Token::FailStart => {
                run.start = index;
                run.regions = run.regions.saturating_sub(1);
                run.region_text &= run.regions > 0;
                at_fail_end = false;
            }
            // A failure region is one chunk, so a dropped attribute inside it ends no run.
            Token::RunEnd if run.regions > 0 => {}
            // A failed closer right after a dropped word makes that word text of the run.
            Token::Dropped {
                open_regions: 0, ..
            } if at_fail_end && !closer_pending => {
                run.start = index;
                at_fail_end = false;
            }
            _ => break,
        }
    }
    run
}

/// Applies an inline attribute to the trailing text run of `tokens`; `true` when the text that
/// follows starts a new source chunk.
fn attach_to_text(tokens: &mut Vec<Token>, attributes: Attributes, keep_marks: bool) -> bool {
    let Run {
        start: split,
        last_break,
        after_newline,
        after_mark,
        regions,
        region_text,
    } = trailing_run(tokens);
    let mut head = String::new();
    let mut word = String::new();
    // A failure region is one chunk, so the chunk holding the break runs to its outermost end.
    let mut depth = regions;
    let mut region_open = regions > 0;
    let mut break_chunk_tail = false;
    let mut later_chunks = false;
    // A dropped word the run took in starts the word like a special chunk, so it is never dropped.
    let mut dropped_start = false;
    // A wrapper from inside a failure region keeps the region's later text out.
    let joins = regions == 0 || !region_text;
    for (index, token) in tokens.drain(split..).enumerate() {
        let text = match token {
            Token::Text(text, _) => text,
            Token::Dropped { text, .. } => {
                dropped_start = true;
                word.push_str(&text);
                continue;
            }
            Token::FailEnd { .. } => {
                depth = depth.saturating_sub(1);
                region_open &= depth > 0;
                continue;
            }
            Token::FailStart => {
                depth += 1;
                continue;
            }
            _ => continue,
        };
        let tail = match last_break {
            Some(offset) if index == 0 => {
                head.push_str(text.get(..offset).unwrap_or_default());
                text.get(offset..).unwrap_or_default().to_owned()
            }
            _ => text,
        };
        if tail.is_empty() {
            continue;
        }
        if last_break.is_some() && (index == 0 || region_open) {
            break_chunk_tail = true;
        } else {
            later_chunks = true;
        }
        word.push_str(&tail);
    }
    // A trailing line break is a node of its own, so it takes the attribute.
    let newline = head.rfind('\n').filter(|&newline| {
        word.is_empty()
            && head
                .get(newline..)
                .is_some_and(|tail| tail.trim_matches(is_break).is_empty())
    });
    if let Some(newline) = newline {
        head.truncate(newline);
    }
    if !head.is_empty() {
        tokens.push(Token::Text(head, false));
    }
    if newline.is_some() {
        tokens.push(Token::Node(Node::Wrapped(
            attributes,
            vec![Node::Text("\n".to_owned())],
        )));
        return true;
    }
    if !after_newline && break_chunk_tail && later_chunks && !dropped_start {
        tokens.push(Token::Dropped {
            attributes,
            text: without_mark(word, !keep_marks),
            open_regions: depth,
        });
        return true;
    }
    if word.is_empty() && !after_mark {
        tokens.push(Token::RunEnd);
        return false;
    }
    // A word right after a run end is split off like a word after a space.
    let split_off =
        (last_break.is_some() && !after_newline) || matches!(tokens.last(), Some(Token::RunEnd));
    // A dropped word that takes this one in also takes in the ends of its failure regions.
    if joins
        && let Some(Token::Dropped {
            attributes: existing,
            open_regions,
            ..
        }) = tokens.last_mut()
        && *existing == attributes
    {
        *open_regions = open_regions.saturating_sub(regions) + depth;
    }
    wrap_word(tokens, attributes, word, joins, split_off && !keep_marks);
    true
}

/// Wraps a word split off for an attribute, or adds it to the equal wrapper right before it.
fn wrap_word(
    tokens: &mut Vec<Token>,
    attributes: Attributes,
    word: String,
    joins: bool,
    drops_mark: bool,
) {
    // Text right after text wrapped with the same attributes joins that wrapper.
    if joins
        && let Some((existing, text)) = joinable_text(tokens.last_mut())
        && *existing == attributes
    {
        text.push_str(&word);
    } else {
        // A word that was only a mark leaves an invisible wrapper a later equal word still joins.
        let word = without_mark(word, drops_mark);
        tokens.push(Token::Node(Node::Wrapped(
            attributes,
            vec![Node::Text(word)],
        )));
    }
}

/// The attributes and text of a text-only wrapper or dropped word, which an equal attribute on the
/// word right after it extends.
fn joinable_text(token: Option<&mut Token>) -> Option<(&Attributes, &mut String)> {
    match token? {
        Token::Node(Node::Wrapped(existing, children)) => match children.as_mut_slice() {
            [Node::Text(text)] if text != "\n" => Some((existing, text)),
            _ => None,
        },
        Token::Dropped {
            attributes: existing,
            text,
            ..
        } => Some((existing, text)),
        _ => None,
    }
}

/// Indices of the text tokens right after an attribute whose run reaches an equal attribute
/// without a word break, so the word joins the one the first attribute wraps.
fn joining_runs(tokens: &[Token], fail_starts: &BTreeSet<usize>) -> BTreeSet<usize> {
    let mut joining = BTreeSet::new();
    let mut run: Option<(usize, &Attributes)> = None;
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::Attach(attributes) => {
                if let Some((start, before)) = run
                    && before == attributes
                {
                    joining.insert(start);
                }
                run = Some((index + 1, attributes));
            }
            _ if fail_starts.contains(&index) => run = None,
            Token::Text(text, special) if *special || !text.contains([' ', '\t', '\n']) => {}
            Token::Open { matched: false, .. } => {}
            _ => run = None,
        }
    }
    joining
}

/// Splits a chunk where a line after the first starts, past its indentation, with a byte order
/// mark; the mark is dropped and the text after it, empty for a mark-only line, is a new chunk.
fn split_line_marks(chunk: &str) -> Vec<String> {
    let mut lines = chunk.split('\n');
    let mut segments = vec![lines.next().unwrap_or_default().to_owned()];
    for line in lines {
        let content = line.trim_start_matches([' ', '\t']);
        let mark_rest = content.strip_prefix('\u{feff}');
        if let Some(current) = segments.last_mut() {
            current.push('\n');
            current.push_str(line.get(..line.len() - content.len()).unwrap_or_default());
            if mark_rest.is_none() {
                current.push_str(content);
            }
        }
        if let Some(rest) = mark_rest {
            segments.push(rest.to_owned());
        }
    }
    segments
}

fn without_mark(word: String, drops_mark: bool) -> String {
    match word.strip_prefix('\u{feff}') {
        Some(rest) if drops_mark => rest.to_owned(),
        _ => word,
    }
}

/// Turns unmatched openers into text, then applies pending attributes to the text before them.
fn settle(tokens: Vec<Token>, keep_marks: bool) -> Vec<Token> {
    let fail_starts: BTreeSet<usize> = tokens
        .iter()
        .filter_map(|token| match token {
            Token::FailEnd { start, .. } => Some(*start),
            _ => None,
        })
        .collect();
    let joining = joining_runs(&tokens, &fail_starts);
    let mut settled = Vec::with_capacity(tokens.len());
    let mut chunk_start = false;
    for (index, token) in tokens.into_iter().enumerate() {
        if fail_starts.contains(&index) {
            settled.push(Token::FailStart);
        }
        match token {
            Token::Open {
                matched: false,
                literal,
                ..
            } => settled.push(Token::Text(dead_literal(literal).to_owned(), true)),
            Token::Open { matched: true, .. } => {
                settled.push(token);
                chunk_start = true;
                continue;
            }
            Token::Attach(attributes) => {
                chunk_start = attach_to_text(&mut settled, attributes, keep_marks);
                continue;
            }
            // A matched opener or a wrapped word ends a chunk; the next drops a byte order mark.
            Token::Text(text, special) if chunk_start && !keep_marks => {
                // A word that joins the wrapper before it continues that wrapper's chunk.
                let joins = joining.contains(&index) && joinable_text(settled.last_mut()).is_some();
                let text = match text.strip_prefix('\u{feff}') {
                    Some(rest) if !joins => rest.to_owned(),
                    _ => text,
                };
                settled.push(Token::Text(text, special));
            }
            token => settled.push(token),
        }
        chunk_start = false;
    }
    settled
}

fn attach_to_node(node: &mut Node, attributes: Attributes) {
    match node {
        Node::Group(_, _, existing)
        | Node::Wrapped(existing, _)
        | Node::Code(_, existing)
        | Node::Symbol(_, existing)
        | Node::Autolink {
            attributes: existing,
            ..
        }
        | Node::Link {
            attributes: existing,
            ..
        } => existing.extend(attributes),
        _ => {
            let inner = std::mem::replace(node, Node::LineBreak);
            *node = Node::Wrapped(attributes, vec![inner]);
        }
    }
}

/// Pairs each `(` with its `)`, honoring backslash escapes on the unjoined lines; a link
/// destination opening at a `(` ends exactly at its pair.
fn match_parens(text: &str) -> BTreeMap<usize, usize> {
    let mut pairs = BTreeMap::new();
    let mut stack = Vec::new();
    let mut chars = text.char_indices();
    while let Some((index, ch)) = chars.next() {
        match ch {
            '\\' => {
                chars.next();
            }
            '(' => stack.push(index),
            ')' => {
                if let Some(open) = stack.pop() {
                    pairs.insert(open, index);
                }
            }
            _ => {}
        }
    }
    pairs
}

/// Reads `text`, a `(destination)` whose closing parenthesis ends it; returns the URL and the
/// byte length of `text`. Line ends go before escapes resolve, so a backslash ending one line
/// escapes the character starting the next, and a final lone backslash is dropped.
fn inline_destination(text: &str) -> Option<(String, usize)> {
    let inner = text.strip_prefix('(')?.strip_suffix(')')?;
    let joined: String = inner.split('\n').collect();
    let mut url = String::with_capacity(joined.len());
    let mut chars = joined.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            url.extend(chars.next());
        } else {
            url.push(ch);
        }
    }
    Some((url, text.len()))
}

fn plain_group(byte: u8) -> Group {
    match byte {
        b'_' => Group::Emph,
        b'*' => Group::Strong,
        b'^' => Group::Superscript,
        _ => Group::Subscript,
    }
}

fn plain_literal(byte: u8) -> &'static str {
    match byte {
        b'_' => "_",
        b'*' => "*",
        b'^' => "^",
        _ => "~",
    }
}

fn explicit_literal(byte: u8) -> &'static str {
    match byte {
        b'_' => "{_",
        b'*' => "{*",
        b'^' => "{^",
        _ => "{~",
    }
}

fn explicit_closer_literal(byte: u8) -> &'static str {
    match byte {
        b'_' => "_}",
        b'*' => "*}",
        b'^' => "^}",
        _ => "~}",
    }
}

fn edit_literal(byte: u8) -> &'static str {
    if byte == b'+' { "{+" } else { "{=" }
}

fn edit_class(byte: u8) -> &'static str {
    match byte {
        b'+' => "inserted",
        b'-' => "deleted",
        _ => "mark",
    }
}

/// The text an unmatched opener leaves behind.
fn dead_literal(literal: &str) -> &str {
    match literal {
        "\"" | "{\"" => "\u{201c}",
        "'" | "{'" => "\u{2019}",
        other => other,
    }
}

fn build(tokens: Vec<Token>) -> Vec<Node> {
    let mut frames: Vec<Vec<Node>> = vec![Vec::new()];
    for token in tokens {
        let node = match token {
            Token::Text(text, _) if text.is_empty() => continue,
            Token::Text(text, _) | Token::Dropped { text, .. } => Node::Text(text),
            Token::Node(node) => {
                // A hard break, even a wrapped one, drops the spaces ending the chunk before it.
                let hard_break = match &node {
                    Node::Wrapped(_, inner) => matches!(inner.as_slice(), [Node::LineBreak]),
                    other => matches!(other, Node::LineBreak),
                };
                if hard_break
                    && let Some(Node::Text(text)) =
                        frames.last_mut().and_then(|frame| frame.last_mut())
                {
                    text.truncate(text.trim_end_matches([' ', '\t']).len());
                }
                node
            }
            Token::Open {
                matched: true,
                literal,
                ..
            } => {
                if literal == "!"
                    && let Some(frame) = frames.last_mut()
                {
                    frame.push(Node::Text(literal.to_owned()));
                }
                frames.push(Vec::new());
                continue;
            }
            Token::Open { literal, .. } => Node::Text(dead_literal(literal).to_owned()),
            Token::Attach(_) | Token::RunEnd | Token::FailEnd { .. } | Token::FailStart => {
                continue;
            }
            Token::Close {
                group,
                destination,
                image,
                attributes,
                ..
            } => {
                let content = if frames.len() > 1 {
                    frames.pop().unwrap_or_default()
                } else {
                    Vec::new()
                };
                match destination {
                    Some(destination) => Node::Link {
                        image,
                        content,
                        destination,
                        attributes,
                    },
                    None => match group {
                        Group::Span | Group::Edit(_) => Node::Group(group, content, attributes),
                        _ if attributes.is_empty() => {
                            Node::Group(group, content, Attributes::default())
                        }
                        _ => Node::Wrapped(
                            attributes,
                            vec![Node::Group(group, content, Attributes::default())],
                        ),
                    },
                }
            }
        };
        if let Some(frame) = frames.last_mut() {
            frame.push(node);
        }
    }
    while frames.len() > 1 {
        let inner = frames.pop().unwrap_or_default();
        if let Some(frame) = frames.last_mut() {
            frame.extend(inner);
        }
    }
    frames.pop().unwrap_or_default()
}

/// Stands for an escaped space in heading keys and reference labels, so it matches only another
/// escaped space; the reader drops every carriage return from its input.
pub(super) const ESCAPED_SPACE: char = '\r';

/// Appends the plain text of `nodes`: heading keys turn line ends into spaces, reference labels
/// drop them, and both turn an escaped space into [`ESCAPED_SPACE`].
pub(super) fn plain(nodes: &[Node], heading: bool, output: &mut String) {
    carta_core::with_stack(|| plain_nested(nodes, heading, output));
}

fn plain_nested(nodes: &[Node], heading: bool, output: &mut String) {
    for node in nodes {
        match node {
            Node::Text(text) => {
                for ch in text.chars() {
                    match ch {
                        '\n' if heading => output.push(' '),
                        '\n' => {}
                        _ => output.push(ch),
                    }
                }
            }
            Node::LineBreak if heading => output.push(' '),
            Node::LineBreak | Node::Raw(..) => {}
            Node::Nbsp => output.push(ESCAPED_SPACE),
            Node::Group(Group::Quoted(double), content, _) => {
                output.push(if *double { '\u{1c}' } else { '\u{18}' });
                plain(content, heading, output);
                output.push(if *double { '\u{1d}' } else { '\u{19}' });
            }
            Node::Group(_, content, _) | Node::Wrapped(_, content) | Node::Link { content, .. } => {
                plain(content, heading, output);
            }
            Node::Code(text, _) => output.push_str(text),
            Node::Math(display, text) => {
                let dollars = if *display { "$$" } else { "$" };
                output.push_str(dollars);
                output.push_str(text);
                output.push_str(dollars);
            }
            Node::Autolink { address, .. } => output.push_str(address),
            Node::Symbol(name, _) => {
                output.push(':');
                output.push_str(name);
                output.push(':');
            }
            Node::Note(label) => {
                output.push('[');
                output.push_str(label);
                output.push(']');
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn final_line_end_only_ends_a_hard_break_or_verbatim() {
        assert_eq!(parse_nodes("a \n"), vec![Node::Text("a ".to_owned())]);
        assert_eq!(
            parse_nodes("a\\\n"),
            vec![Node::Text("a".to_owned()), Node::LineBreak]
        );
        assert_eq!(
            parse_nodes("`a\n"),
            vec![Node::Code("a\n".to_owned(), Attributes::default())]
        );
    }

    #[test]
    fn group_after_explicit_opener_drops_attributes_only_over_a_live_plain_opener() {
        let wrapped = |text| matches!(parse_nodes(text).last(), Some(Node::Wrapped(..)));
        assert!(wrapped("x{__a_{.c}"));
        assert!(wrapped("*x {__a_{.c}"));
        assert!(!wrapped("_x {__a_{.c}"));
    }

    #[test]
    fn line_marks_go_past_indentation_but_not_on_the_first_line() {
        assert_eq!(
            split_line_marks("\u{feff}a\n \t\u{feff}\u{feff}b\n\u{feff}"),
            ["\u{feff}a\n \t", "\u{feff}b\n", ""]
        );
    }

    #[test]
    fn stop_search_reuses_only_starts_inside_its_stop_free_span() {
        let stops = [']', ' ', '\t', '\n'];
        let mut search = None;
        let text = "ab]cd e";
        assert_eq!(stop_after(text, 1, stops, &mut search), 2);
        assert_eq!(stop_after(text, 2, stops, &mut search), 2);
        assert_eq!(stop_after(text, 0, stops, &mut search), 2);
        assert_eq!(stop_after(text, 3, stops, &mut search), 5);
        assert_eq!(stop_after(text, 6, stops, &mut search), 7);
    }
}
