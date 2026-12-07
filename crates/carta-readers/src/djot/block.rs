//! Line-based block structure: containers, leaves, block attributes and list tightness.

use std::cell::Cell;

use super::attr::{self, Attributes, Scan};
use super::list::{Marker, parse_marker};

/// Spaces and tabs, the whitespace that separates and indents block syntax.
const WHITESPACE: [char; 2] = [' ', '\t'];

/// A parsed block with the block attributes written before it.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Block {
    pub(super) attrs: Attributes,
    pub(super) kind: Kind,
}

impl Clone for Block {
    fn clone(&self) -> Self {
        carta_core::with_stack(|| Self {
            attrs: self.attrs.clone(),
            kind: self.kind.clone(),
        })
    }
}

/// What a code fence's info word asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Info {
    /// A language class, empty when absent.
    Language(String),
    /// A raw block in this format.
    Raw(String),
}

/// One list item: its blocks and, for a task item, whether it is checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Item {
    pub(super) task: Option<bool>,
    pub(super) blocks: Vec<Block>,
}

/// Block kinds; inline content is kept as source text with indentation removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Kind {
    Paragraph(String),
    Heading {
        level: usize,
        text: String,
    },
    Code {
        info: Info,
        text: String,
    },
    ThematicBreak,
    Table {
        rows: Vec<String>,
        /// The caption's blocks; `None` without a caption.
        caption: Option<Vec<Block>>,
        /// Blocks of captions that a later caption replaced; only their ids and definitions count.
        replaced: Vec<Block>,
    },
    Quote(Vec<Block>),
    List {
        marker: Marker,
        items: Vec<Item>,
        loose: bool,
        /// The next list shares these attributes; their id counts as used once that list closes.
        continued: bool,
    },
    Div {
        class: Option<String>,
        children: Vec<Block>,
    },
    Footnote {
        label: String,
        children: Vec<Block>,
    },
    Reference {
        label: String,
        url: String,
    },
    /// Block attributes that reached no block; only their id counts, as a used identifier.
    Unattached,
}

#[derive(Debug)]
enum Container {
    Document,
    Quote,
    List {
        marker: Marker,
        items: Vec<Item>,
        loose: bool,
        last_blank: bool,
    },
    Item {
        column: usize,
        blank: bool,
        definition: bool,
        task: Option<bool>,
        /// Attribute blocks read directly in the item; for tightness each is a block of its own.
        attribute_blocks: usize,
        /// The latest block directly in the item is an attribute block.
        attributes_last: bool,
        /// A blank line followed the definition term slot; it loosens only a following item.
        term_blank: bool,
        /// The shallowest heading level among the item's blocks.
        section_level: Option<usize>,
        /// The latest child is a closed quote or reference, which a next block counts as
        /// separated from, like a blank line.
        separated: bool,
    },
    Div {
        fence: usize,
        class: Option<String>,
    },
    Footnote {
        label: String,
        column: usize,
    },
    /// The caption of the table whose rows it holds; the frame attributes are the table's.
    Caption {
        rows: Vec<String>,
        /// A blank line came between the rows and the caption.
        after_blank: bool,
        /// The display column of the caption's `^`.
        column: usize,
        replaced: Vec<Block>,
        /// A later `^` line replaced the caption; any line indented past the `^` then continues it.
        indented: bool,
    },
}

/// A new block of an item, as list tightness sees it.
#[derive(Debug, Clone, Copy)]
enum Child {
    List,
    Heading(usize),
    Other,
}

#[derive(Debug)]
struct Frame {
    container: Container,
    /// The container's block attributes; an item's go to every block opening a top-level section.
    attrs: Attributes,
    children: Vec<Block>,
}

#[derive(Debug)]
enum Leaf {
    Paragraph(Vec<String>),
    Heading {
        level: usize,
        lines: Vec<String>,
    },
    Code {
        fence: usize,
        /// The display column of the opening fence.
        column: usize,
        info: Info,
        lines: Vec<String>,
    },
    Table {
        rows: Vec<String>,
        blank: bool,
    },
    Reference {
        label: String,
        url: String,
    },
    /// Lines of a block that starts with `{`; `column` is where the brace stands.
    AttrLines {
        lines: Vec<String>,
        column: usize,
        /// The first line left the attribute unfinished.
        unfinished: bool,
    },
}

struct Parser {
    stack: Vec<Frame>,
    leaf: Option<(Leaf, Attributes)>,
    pending: Attributes,
    pending_blank: bool,
    /// Where a new list puts the pending attributes.
    pending_target: PendingTarget,
    /// The attributes the latest closed list took itself, before an item's attributes joined.
    closed_list_attrs: Attributes,
    /// Attributes a brace-led paragraph took; the next attribute block still extends them.
    leftover: Attributes,
    /// An attribute block was read since a block last took the pending attributes.
    attr_block: bool,
    /// The previous line was blank and left no leaf open, so another blank line changes nothing.
    settled_blank: bool,
    /// Open quotes, divs, notes and captions; without them a lazy line matches every open item.
    gated_frames: usize,
    attribute_lines: AttributeLines,
    columns: Columns,
}

/// Display columns of the line being parsed.
#[derive(Debug, Default)]
struct Columns {
    /// Whether the line holds a tab; without one, columns equal byte offsets.
    tabbed: bool,
    /// The byte offset last asked for and its column.
    last: Cell<(usize, usize)>,
}

impl Columns {
    fn reset(&mut self, line: &str) {
        self.tabbed = line.contains('\t');
        self.last.set((0, 0));
    }

    /// The display column at byte offset `byte` of `line`: every byte takes one column, except
    /// that a tab advances to the next tab stop (columns 3, 7, 11 and so on).
    fn at(&self, line: &str, byte: usize) -> usize {
        if !self.tabbed {
            return byte;
        }
        let (mut from, mut column) = self.last.get();
        if byte < from {
            (from, column) = (0, 0);
        }
        let end = byte.min(line.len());
        for &current in line.as_bytes().get(from..end).unwrap_or_default() {
            column = if current == b'\t' {
                (column + 1) / 4 * 4 + 3
            } else {
                column + 1
            };
        }
        self.last.set((end, column));
        column + (byte - end)
    }
}

/// Where a new list puts the pending attributes, decided by the outermost container closed since
/// the latest attribute block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingTarget {
    /// On the list itself; also when that container is a quote, div, note or caption.
    List,
    /// On the blocks of the list's first item, when that container is a list item.
    FirstItem,
}

/// Where a `{` line holding a whole attribute ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AttributeLines {
    /// At its own line end.
    Single,
    /// Only where its indented lines end, once any attribute block has continued past its first
    /// line.
    Indented,
}

/// Parses whole-document text (carriage returns removed, tabs expanded or kept) into blocks; an
/// unclosed code block takes one more empty line when the text ends in a newline.
pub(super) fn parse(text: &str) -> Vec<Block> {
    let mut parser = Parser {
        stack: vec![Frame {
            container: Container::Document,
            attrs: Attributes::default(),
            children: Vec::new(),
        }],
        leaf: None,
        pending: Attributes::default(),
        pending_blank: false,
        pending_target: PendingTarget::List,
        closed_list_attrs: Attributes::default(),
        leftover: Attributes::default(),
        attr_block: false,
        settled_blank: false,
        gated_frames: 0,
        attribute_lines: AttributeLines::Single,
        columns: Columns::default(),
    };
    let body = text.strip_suffix('\n').unwrap_or(text);
    if !body.is_empty() {
        for line in body.split('\n') {
            let blank = is_blank(line);
            if !(blank && parser.settled_blank) {
                parser.line(line);
            }
            parser.settled_blank = blank && parser.leaf.is_none();
        }
    }
    if text.ends_with('\n') && matches!(parser.leaf, Some((Leaf::Code { .. }, _))) {
        parser.line("");
    }
    parser.close_leaf();
    while parser.stack.len() > 1 {
        parser.close_frame();
    }
    parser
        .stack
        .pop()
        .map(|frame| frame.children)
        .unwrap_or_default()
}

/// The number of space and tab bytes at byte offset `from` of `line`.
fn indentation(line: &str, from: usize) -> usize {
    line.get(from..).map_or(0, |rest| {
        rest.bytes()
            .take_while(|byte| matches!(byte, b' ' | b'\t'))
            .count()
    })
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t')
}

fn rest_at(line: &str, from: usize) -> &str {
    line.get(from..).unwrap_or_default()
}

fn is_blank(text: &str) -> bool {
    text.bytes().all(|byte| matches!(byte, b' ' | b'\t'))
}

/// Whether `text` starts a caption: `^` followed by whitespace.
fn is_caption_line(text: &str) -> bool {
    text.strip_prefix('^')
        .is_some_and(|rest| rest.starts_with(WHITESPACE))
}

/// Whether the attribute that starts `text`, scanned as `scan`, stays unterminated past the line
/// end, so the next line continues it.
fn is_unfinished(text: &str, scan: &Scan) -> bool {
    *scan == Scan::Unterminated && attr::scan(&format!("{text}\n")) == Scan::Unterminated
}

/// Whether `text` starts with a block quote marker: `>` followed by whitespace or nothing.
fn is_quote_marker(text: &str) -> bool {
    text.starts_with('>') && text.as_bytes().get(1).is_none_or(|byte| is_space(*byte))
}

fn heading_level(text: &str) -> Option<usize> {
    let level = text.bytes().take_while(|byte| *byte == b'#').count();
    let after = text.as_bytes().get(level);
    (level > 0 && after.is_none_or(|byte| is_space(*byte))).then_some(level)
}

fn is_thematic_break(text: &str) -> bool {
    text.bytes()
        .all(|byte| matches!(byte, b'*' | b'-') || is_space(byte))
        && text.bytes().filter(|byte| !is_space(*byte)).count() >= 3
}

fn fence_length(text: &str, fence: u8) -> usize {
    text.bytes().take_while(|byte| *byte == fence).count()
}

/// The length of a run of fence characters followed only by whitespace; `None` for other text.
fn bare_fence(text: &str, fence: u8) -> Option<usize> {
    let length = fence_length(text, fence);
    is_blank(rest_at(text, length)).then_some(length)
}

/// A closing fence of at least `minimum` fence characters followed only by whitespace.
fn closes_fence(text: &str, fence: u8, minimum: usize) -> bool {
    bare_fence(text, fence).is_some_and(|length| length >= minimum)
}

/// A code fence opener: its backtick count and info word.
fn code_fence(text: &str) -> Option<(usize, &str)> {
    let backticks = fence_length(text, b'`');
    let word = fence_word(rest_at(text, backticks))?;
    (backticks >= 3 && !word.contains('`')).then_some((backticks, word))
}

/// The single word after a fence (empty for none); `None` when there is more than one word.
fn fence_word(text: &str) -> Option<&str> {
    let mut words = text.split(WHITESPACE).filter(|word| !word.is_empty());
    let word = words.next().unwrap_or_default();
    words.next().is_none().then_some(word)
}

/// The characters a reference definition line adds to its URL: all but whitespace and C0 controls.
fn url_characters(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars().filter(|character| *character > ' ')
}

/// `word` with one leading byte order mark dropped.
fn without_mark(word: &str) -> &str {
    word.strip_prefix('\u{feff}').unwrap_or(word)
}

/// A `[label]:` or `[^label]:` definition start: the label, whether it is a footnote, and
/// the bytes it covers.
fn definition_label(text: &str) -> Option<(&str, bool, usize)> {
    let inner = text.strip_prefix('[')?;
    let close = inner.find(']')?;
    let label = inner.get(..close)?;
    if label.contains('\n') || !inner.get(close + 1..)?.starts_with(':') {
        return None;
    }
    match label.strip_prefix('^') {
        Some(note) => (!note.is_empty()).then_some((note, true, close + 3)),
        None => (!label.is_empty()).then_some((label, false, close + 3)),
    }
}

/// Whether a line (already past matched containers) would start some block other than a
/// paragraph.
fn starts_block(text: &str) -> bool {
    let rest = text.trim_start_matches(WHITESPACE);
    if rest.is_empty() {
        return false;
    }
    rest.starts_with('{')
        || heading_level(rest).is_some()
        || is_thematic_break(rest)
        || code_fence(rest).is_some()
        || fence_length(rest, b':') >= 3
            && fence_word(rest_at(rest, fence_length(rest, b':'))).is_some()
        || super::table::is_row(rest)
        || definition_label(rest).is_some()
        || is_quote_marker(rest)
        || parse_marker(rest).is_some()
}

impl Parser {
    fn top(&mut self) -> Option<&mut Frame> {
        self.stack.last_mut()
    }

    fn take_pending(&mut self) -> Attributes {
        self.leftover = Attributes::default();
        self.attr_block = false;
        let pending = std::mem::take(&mut self.pending);
        if std::mem::take(&mut self.pending_blank) {
            Attributes::default()
        } else {
            pending
        }
    }

    /// Takes the pending attributes for a paragraph whose first line starts with `{`; every
    /// attribute read so far stays for the next attribute block.
    fn take_keeping(&mut self) -> Attributes {
        let mut kept = std::mem::take(&mut self.leftover);
        kept.extend(self.pending.clone());
        let attrs = self.take_pending();
        self.leftover = kept;
        attrs
    }

    fn deepest_item(&mut self) -> Option<&mut Container> {
        self.stack
            .iter_mut()
            .rev()
            .map(|frame| &mut frame.container)
            .find(|container| matches!(container, Container::Item { .. }))
    }

    /// Records a new child block for list tightness.
    fn note_child(&mut self, child: Child) {
        if let Some(Frame {
            container: Container::Item { term_blank, .. },
            ..
        }) = self.stack.last_mut()
        {
            *term_blank = false;
        }
        let len = self.stack.len();
        let (Some(item_frame), Some(list_frame)) = (
            self.stack.get(len.wrapping_sub(1)),
            self.stack.get(len.wrapping_sub(2)),
        ) else {
            return;
        };
        let (
            Container::Item {
                blank,
                attribute_blocks,
                section_level,
                separated,
                ..
            },
            Container::List { .. },
        ) = (&item_frame.container, &list_frame.container)
        else {
            return;
        };
        // Inside a section only a heading that ends it is the item's own next block.
        let in_section = section_level.is_some_and(|open| match child {
            Child::Heading(level) => level > open,
            Child::List | Child::Other => true,
        });
        if !*blank && !*separated {
            return;
        }
        if !matches!(child, Child::List)
            && !in_section
            && (*attribute_blocks > 0 || !item_frame.children.is_empty())
            && let Some(Frame {
                container: Container::List { loose, .. },
                ..
            }) = self.stack.get_mut(len - 2)
        {
            *loose = true;
        }
        if let Some(Frame {
            container: Container::Item {
                blank, separated, ..
            },
            ..
        }) = self.stack.last_mut()
        {
            *blank = false;
            *separated = false;
        }
    }

    /// A code block or div that its own closing fence ended, directly in an item, counts like a
    /// blank line after it: it loosens the list at the next block or item.
    fn fence_closed(&mut self) {
        if let Some(Frame {
            container:
                Container::Item {
                    blank,
                    term_blank,
                    definition,
                    attribute_blocks,
                    ..
                },
            children,
            ..
        }) = self.stack.last_mut()
        {
            if *definition && *attribute_blocks == 0 && children.len() == 1 {
                *term_blank = true;
            } else {
                *blank = true;
            }
        }
    }

    fn push_block(&mut self, mut block: Block) {
        if let Some(frame) = self.top() {
            if let Container::Item {
                section_level,
                separated,
                definition,
                attribute_blocks,
                attributes_last,
                ..
            } = &mut frame.container
            {
                *attributes_last = false;
                if opens_section(section_level, &block.kind) {
                    block.attrs.extend(frame.attrs.clone());
                }
                // Nothing counts as separated from a definition's term slot.
                *separated = matches!(block.kind, Kind::Quote(_) | Kind::Reference { .. })
                    && !(*definition && *attribute_blocks == 0 && frame.children.is_empty());
            }
            frame.children.push(block);
        }
    }

    fn open_leaf(&mut self, leaf: Leaf) {
        let attrs = self.take_pending();
        self.note_child(match leaf {
            Leaf::Heading { level, .. } => Child::Heading(level),
            _ => Child::Other,
        });
        self.leaf = Some((leaf, attrs));
    }

    fn close_leaf(&mut self) {
        let Some((leaf, mut attrs)) = self.leaf.take() else {
            return;
        };
        if let Leaf::AttrLines { lines, .. } = &leaf {
            let joined = lines.join("\n");
            if let Scan::Complete(attrs, length) = attr::scan(&joined)
                && rest_at(&joined, length)
                    .bytes()
                    .all(|byte| byte == b'\n' || is_space(byte))
            {
                self.add_pending(attrs);
                return;
            }
            attrs = self.take_keeping();
        }
        let kind = match leaf {
            Leaf::Paragraph(lines) | Leaf::AttrLines { lines, .. } => {
                Kind::Paragraph(lines.join("\n"))
            }
            Leaf::Heading { level, lines } => Kind::Heading {
                level,
                text: lines.join("\n"),
            },
            Leaf::Code { info, lines, .. } => Kind::Code {
                info,
                text: lines.iter().fold(String::new(), |mut text, line| {
                    text.push_str(line);
                    text.push('\n');
                    text
                }),
            },
            Leaf::Table { rows, .. } => Kind::Table {
                rows,
                caption: None,
                replaced: Vec::new(),
            },
            // The joined URL is one source chunk.
            Leaf::Reference { label, url, .. } => Kind::Reference {
                label,
                url: without_mark(&url).to_owned(),
            },
        };
        self.push_block(Block { attrs, kind });
    }

    fn push_frame(&mut self, frame: Frame) {
        if is_gated(&frame.container) {
            self.gated_frames += 1;
        }
        self.stack.push(frame);
    }

    fn close_frame(&mut self) {
        self.close_leaf();
        let Some(frame) = self.stack.pop() else {
            return;
        };
        if is_gated(&frame.container) {
            self.gated_frames = self.gated_frames.saturating_sub(1);
            self.pending_target = PendingTarget::List;
        }
        let kind = match frame.container {
            Container::Document => return,
            Container::Quote => Kind::Quote(frame.children),
            Container::List {
                marker,
                items,
                loose,
                ..
            } => {
                self.closed_list_attrs.clone_from(&frame.attrs);
                Kind::List {
                    marker,
                    items,
                    loose,
                    continued: false,
                }
            }
            Container::Item {
                blank,
                term_blank,
                task,
                section_level,
                attributes_last,
                ..
            } => {
                // A blank line after a table loosens later blocks of the item, not the next item.
                let ends_table = !attributes_last
                    && matches!(
                        frame.children.last(),
                        Some(Block {
                            kind: Kind::Table { .. },
                            ..
                        })
                    );
                let mut children = frame.children;
                let untaken = children.iter().all(|block| {
                    matches!(
                        block.kind,
                        Kind::Reference { .. } | Kind::Footnote { .. } | Kind::Unattached
                    )
                });
                if untaken {
                    push_unattached(&mut children, frame.attrs);
                }
                if let Some(Frame {
                    container:
                        Container::List {
                            items, last_blank, ..
                        },
                    ..
                }) = self.stack.last_mut()
                {
                    items.push(Item {
                        task,
                        blocks: children,
                    });
                    // An open section holds what follows its heading up to the item's end.
                    *last_blank = (blank || term_blank) && !ends_table && section_level.is_none();
                }
                self.pending_target = PendingTarget::FirstItem;
                return;
            }
            Container::Div { class, .. } => Kind::Div {
                class,
                children: frame.children,
            },
            Container::Footnote { label, .. } => Kind::Footnote {
                label,
                children: frame.children,
            },
            Container::Caption { rows, replaced, .. } => Kind::Table {
                rows,
                caption: Some(frame.children),
                replaced,
            },
        };
        self.push_block(Block {
            attrs: frame.attrs,
            kind,
        });
    }

    fn close_to(&mut self, depth: usize) {
        self.close_leaf();
        while self.stack.len() > depth.max(1) {
            self.close_frame();
        }
    }

    fn tip_is_paragraph(&self) -> bool {
        matches!(self.leaf, Some((Leaf::Paragraph(_), _)))
    }

    fn line(&mut self, line: &str) {
        self.columns.reset(line);
        let trimmed = rest_at(line, indentation(line, 0));
        if self.gated_frames == 0
            && self.tip_is_paragraph()
            && !trimmed.is_empty()
            && parse_marker(trimmed).is_none()
        {
            self.continue_leaf(line, 0, false);
            return;
        }
        let mut position = 0;
        let mut spaced = false;
        let mut matched = 1;
        let (mut scanned, mut indent, mut rest, mut colons) = (None, 0, "", None);
        while let Some(frame) = self.stack.get(matched) {
            // Divs consume nothing, so a deep div stack scans each position of the line once.
            if scanned != Some(position) {
                scanned = Some(position);
                indent = indentation(line, position);
                rest = rest_at(line, position + indent);
                colons = None;
            }
            let ok = match &frame.container {
                Container::Quote => {
                    if is_quote_marker(rest) {
                        spaced = rest.len() > 1;
                        position += indent + 1 + usize::from(spaced);
                        true
                    } else {
                        false
                    }
                }
                Container::List { marker, .. } => {
                    let item_ok = match self.stack.get(matched + 1).map(|frame| &frame.container) {
                        Some(Container::Item { column, .. }) => {
                            rest.is_empty()
                                || self.columns.at(line, position + indent) > *column
                                || self.tip_is_paragraph() && parse_marker(rest).is_none()
                        }
                        _ => false,
                    };
                    if !item_ok {
                        let joins = parse_marker(rest)
                            .is_some_and(|(next, _)| marker.joins(&next).is_some())
                            && !is_thematic_break(rest);
                        if joins {
                            matched += 1;
                        }
                        break;
                    }
                    matched += 1;
                    true
                }
                Container::Document | Container::Item { .. } => true,
                Container::Div { fence, .. } => {
                    let in_code = matches!(self.leaf, Some((Leaf::Code { .. }, _)));
                    let bare = *colons.get_or_insert_with(|| bare_fence(rest, b':'));
                    if !in_code && bare.is_some_and(|length| length >= *fence) {
                        self.close_div(matched);
                        return;
                    }
                    true
                }
                Container::Footnote { column, .. } => {
                    // A note's continuation lines lose all their indentation, even inside code.
                    let ok = rest.is_empty() || self.columns.at(line, position + indent) > *column;
                    if ok {
                        position += indent;
                        spaced = false;
                    }
                    ok
                }
                Container::Caption { .. } => {
                    let Some(ok) = self.caption_line(line, position + indent, matched) else {
                        return;
                    };
                    if ok {
                        (position, spaced) = (position + indent, false);
                    }
                    ok
                }
            };
            if !ok {
                break;
            }
            matched += 1;
        }
        let all_matched = matched >= self.stack.len();
        let rest = rest_at(line, position);
        if all_matched {
            if self.continue_leaf(line, position, spaced) {
                return;
            }
        } else if self.tip_is_paragraph() && !is_blank(rest) && !starts_block(rest) {
            if let Some((Leaf::Paragraph(lines), _)) = &mut self.leaf {
                // A lazy line keeps its indentation, the space after its last quote marker
                // included; only verbatim text and reference labels show it.
                lines.push(rest_at(line, position.saturating_sub(usize::from(spaced))).to_owned());
            }
            return;
        } else {
            self.close_unmatched(matched);
        }
        self.start_blocks(line, position);
    }

    /// Closes the div at stack depth `depth` by its fence.
    fn close_div(&mut self, depth: usize) {
        self.close_to(depth + 1);
        self.close_frame();
        self.fence_closed();
        // Like a blank line, the fence leaves pending attributes for a next attribute block only.
        if !self.pending.is_empty() {
            self.pending_blank = true;
        }
    }

    /// Matches a line against the open caption at stack depth `depth`, `start` being where the
    /// line's content begins; `None` when the caption took the line.
    fn caption_line(&mut self, line: &str, start: usize, depth: usize) -> Option<bool> {
        let rest = rest_at(line, start);
        if rest.is_empty() {
            return Some(true);
        }
        let Some(Frame {
            container:
                Container::Caption {
                    after_blank,
                    column,
                    indented,
                    ..
                },
            ..
        }) = self.stack.get(depth)
        else {
            return Some(false);
        };
        let (after_blank, column, indented) = (*after_blank, *column, *indented);
        let line_column = self.columns.at(line, start);
        if indented && line_column > column {
            return Some(true);
        }
        if is_caption_line(rest) {
            if line_column > column {
                // Indented past the caption's own `^`, the line is caption content.
                return Some(true);
            }
            // A caption line replaces the caption, pending attributes too.
            self.close_to(depth + 1);
            let dropped = self.take_pending();
            if let Some(Frame {
                container:
                    Container::Caption {
                        replaced,
                        column,
                        indented,
                        ..
                    },
                children,
                ..
            }) = self.stack.last_mut()
            {
                push_unattached(children, dropped);
                replaced.append(children);
                *column = line_column;
                *indented = true;
            }
            self.start_caption(line, start + 1);
            return None;
        }
        if !after_blank && self.tip_is_paragraph() && super::table::is_row(rest) {
            // A row line is caption text unless a blank line came before the caption.
            self.continue_leaf(line, start, false);
            return None;
        }
        Some(false)
    }

    /// Closes the frames from stack depth `matched` on, which a line did not match. A caption
    /// closed this way separates like a table closed by the next block, unless it was replaced.
    fn close_unmatched(&mut self, matched: usize) {
        let separates = match (
            self.stack.get(matched.wrapping_sub(1)),
            self.stack.get(matched),
        ) {
            (
                Some(parent),
                Some(Frame {
                    container:
                        Container::Caption {
                            indented: false, ..
                        },
                    ..
                }),
            ) => separates_in_item(parent),
            _ => false,
        };
        self.close_to(matched);
        if separates {
            self.mark_item_blank();
        }
    }

    /// Feeds the part of `line` from byte `position` on to the open leaf; `true` when the leaf
    /// consumed it. `spaced` marks a block quote prefix that took the whitespace after its `>`.
    fn continue_leaf(&mut self, line: &str, position: usize, spaced: bool) -> bool {
        let rest = rest_at(line, position);
        let indent = indentation(rest, 0);
        let content = rest_at(rest, indent);
        let Some((leaf, _)) = &mut self.leaf else {
            return false;
        };
        match leaf {
            Leaf::Code {
                fence,
                column,
                lines,
                ..
            } => {
                if closes_fence(content, b'`', *fence) {
                    self.close_leaf();
                    self.fence_closed();
                } else {
                    // Whitespace after the container prefix goes while it starts left of the fence.
                    let mut start = position.saturating_sub(usize::from(spaced));
                    while line
                        .as_bytes()
                        .get(start)
                        .is_some_and(|byte| is_space(*byte))
                        && self.columns.at(line, start) < *column
                    {
                        start += 1;
                    }
                    let line = rest_at(line, start);
                    // Only the first content line drops a leading byte order mark.
                    let line = if lines.is_empty() {
                        line.strip_prefix('\u{feff}').unwrap_or(line)
                    } else {
                        line
                    };
                    lines.push(line.to_owned());
                }
                true
            }
            Leaf::Paragraph(lines) => {
                if content.is_empty() {
                    self.close_leaf();
                    false
                } else {
                    lines.push(content.to_owned());
                    true
                }
            }
            Leaf::Heading { level, lines } => {
                if content.is_empty() {
                    self.close_leaf();
                    return false;
                }
                match heading_level_run(content) {
                    Some(run) if run == *level => {
                        let text = rest_at(content, run).trim_start_matches(WHITESPACE);
                        // Empty lines count as line ends once the heading has text.
                        if !text.is_empty() || !lines.is_empty() {
                            lines.push(text.to_owned());
                        }
                        true
                    }
                    Some(_) => {
                        self.close_leaf();
                        false
                    }
                    None => {
                        lines.push(content.to_owned());
                        true
                    }
                }
            }
            Leaf::Table { .. } => self.continue_table(line, position + indent),
            Leaf::Reference { url, .. } => {
                if !content.is_empty() && (indent > 0 || spaced) {
                    url.extend(url_characters(content));
                    return true;
                }
                self.close_leaf();
                false
            }
            Leaf::AttrLines { .. } => self.continue_attr_lines(line, position + indent),
        }
    }

    /// Feeds a line to the open brace-led block; `start` is where its content begins.
    fn continue_attr_lines(&mut self, line: &str, start: usize) -> bool {
        let content = rest_at(line, start);
        let Some((
            Leaf::AttrLines {
                lines,
                column,
                unfinished,
            },
            _,
        )) = &mut self.leaf
        else {
            return false;
        };
        // A whitespace-only line indented past the brace still belongs to the block.
        if self.columns.at(line, start) <= *column {
            self.close_leaf();
            return false;
        }
        if std::mem::take(unfinished) {
            self.attribute_lines = AttributeLines::Indented;
        }
        lines.push(content.to_owned());
        if content.starts_with('{') {
            // A brace line within the run is read like one that starts a block.
            match attr::scan(content) {
                Scan::Complete(..) if self.attribute_lines == AttributeLines::Single => {
                    self.close_leaf();
                }
                scan => *unfinished = is_unfinished(content, &scan),
            }
        }
        true
    }

    /// Feeds a line to the open table; `start` is where its content begins.
    fn continue_table(&mut self, line: &str, start: usize) -> bool {
        let content = rest_at(line, start);
        let Some((Leaf::Table { rows, blank }, _)) = &mut self.leaf else {
            return false;
        };
        if content.is_empty() {
            *blank = true;
            if !self.pending.is_empty() {
                self.pending_blank = true;
            }
            return true;
        }
        if is_caption_line(content) {
            let after_blank = *blank;
            let rows = std::mem::take(rows);
            let attrs = self.leaf.take().map(|(_, attrs)| attrs).unwrap_or_default();
            let column = self.columns.at(line, start);
            self.push_frame(Frame {
                container: Container::Caption {
                    rows,
                    after_blank,
                    column,
                    replaced: Vec::new(),
                    indented: false,
                },
                attrs,
                children: Vec::new(),
            });
            self.start_caption(line, start + 1);
            return true;
        }
        if !*blank && super::table::is_row(content) {
            rows.push(content.to_owned());
            return true;
        }
        let separates = self.top().is_some_and(|frame| separates_in_item(frame));
        self.close_leaf();
        if separates {
            self.mark_item_blank();
        }
        false
    }

    /// Parses the caption text after its `^` as the start of the caption's blocks; a caption
    /// with no text takes no lines.
    fn start_caption(&mut self, line: &str, position: usize) {
        if !is_blank(rest_at(line, position)) {
            self.start_blocks(line, position);
        }
    }

    /// Marks the deepest item as holding a blank line, unless it falls inside a definition's
    /// first block, which fills the term slot.
    fn mark_item_blank(&mut self) {
        if let Some(frame) = self
            .stack
            .iter_mut()
            .rev()
            .find(|frame| matches!(frame.container, Container::Item { .. }))
            && separates_in_item(frame)
            && let Container::Item { blank, .. } = &mut frame.container
        {
            *blank = true;
        }
    }

    /// A blank line before this attribute block does not drop the earlier ones.
    fn add_pending(&mut self, attrs: Attributes) {
        // Attributes merged directly, with no blank line between, are consumed and use up their id.
        if !self.pending_blank
            && let Some(frame) = self.stack.last_mut()
        {
            push_unattached(&mut frame.children, self.pending.clone());
        }
        self.pending_blank = false;
        self.pending_target = PendingTarget::List;
        self.attr_block = true;
        if let Some(Frame {
            container:
                Container::Item {
                    attribute_blocks,
                    attributes_last,
                    ..
                },
            ..
        }) = self.stack.last_mut()
        {
            *attribute_blocks = attribute_blocks.saturating_add(1);
            *attributes_last = true;
        }
        let mut merged = std::mem::take(&mut self.leftover);
        merged.extend(std::mem::take(&mut self.pending));
        merged.extend(attrs);
        self.pending = merged;
    }

    /// Records a line with no content; `quoted` when a `>` marker matched on it.
    fn blank_line(&mut self, quoted: bool) {
        if !self.pending.is_empty() {
            self.pending_blank = true;
        }
        let leaf = &self.leaf;
        if let Some(Frame {
            container:
                Container::Item {
                    definition: true,
                    term_blank,
                    attribute_blocks,
                    ..
                },
            children,
            ..
        }) = self.stack.last_mut()
        {
            // The term slot is the item's first block; an attribute block counts as one.
            let term = match (leaf, children.as_slice(), *attribute_blocks) {
                (Some((Leaf::Paragraph(_), _)), [], 0) | (None, [], 1) => true,
                (None, [first], 0) => !matches!(
                    first.kind,
                    Kind::Heading { .. } | Kind::Table { .. } | Kind::List { .. }
                ),
                _ => false,
            };
            if term {
                *term_blank = true;
                return;
            }
        }
        let absorbs = match &self.leaf {
            Some((Leaf::Heading { .. } | Leaf::Table { .. }, _)) => true,
            Some(_) => false,
            None => self.top().is_some_and(|frame| match frame.container {
                Container::Item {
                    definition,
                    attribute_blocks,
                    attributes_last,
                    ..
                } => match frame.children.as_slice() {
                    _ if attributes_last => false,
                    // A definition's first block fills the term slot, whatever its kind.
                    [_] if definition && attribute_blocks == 0 => true,
                    [.., last] => matches!(last.kind, Kind::Table { .. } | Kind::List { .. }),
                    // A blank line in a still empty item does not loosen the list.
                    [] => true,
                },
                // Blank lines inside a quote or a note do not loosen the items around it.
                Container::Quote => quoted,
                Container::Footnote { .. } | Container::Caption { .. } => true,
                _ => false,
            }),
        };
        if absorbs {
            return;
        }
        if !matches!(
            self.stack.last(),
            Some(Frame {
                container: Container::Div { .. },
                ..
            })
        ) && let Some(Container::Item { blank, .. }) = self.deepest_item()
        {
            *blank = true;
        }
    }

    /// Starts a leaf block (or an attribute block or div) at `rest`, which stands at display
    /// column `column`; `false` when none applies.
    fn start_leaf(&mut self, rest: &str, column: usize, may_break: bool) -> bool {
        if rest.starts_with('{') {
            self.note_child(Child::Other);
            match attr::scan(rest) {
                Scan::Complete(attrs, length)
                    if self.attribute_lines == AttributeLines::Single
                        && is_blank(rest_at(rest, length)) =>
                {
                    self.add_pending(attrs);
                }
                Scan::Complete(..) if self.attribute_lines == AttributeLines::Single => {
                    let attrs = self.take_keeping();
                    self.push_block(Block {
                        attrs,
                        kind: Kind::Paragraph(rest.to_owned()),
                    });
                }
                // A line that is no attribute block yet is decided once its indented lines end.
                scan => {
                    self.leaf = Some((
                        Leaf::AttrLines {
                            lines: vec![rest.to_owned()],
                            column,
                            unfinished: is_unfinished(rest, &scan),
                        },
                        Attributes::default(),
                    ));
                }
            }
            return true;
        }
        if let Some(level) = heading_level(rest) {
            let text = rest_at(rest, level).trim_start_matches(WHITESPACE);
            let lines = if text.is_empty() {
                Vec::new()
            } else {
                vec![text.to_owned()]
            };
            self.open_leaf(Leaf::Heading { level, lines });
            return true;
        }
        if may_break && is_thematic_break(rest) {
            let attrs = self.take_pending();
            self.note_child(Child::Other);
            self.push_block(Block {
                attrs,
                kind: Kind::ThematicBreak,
            });
            return true;
        }
        if let Some((backticks, word)) = code_fence(rest) {
            let info = match word.strip_prefix('=') {
                Some(format) => Info::Raw(without_mark(format).to_owned()),
                None => Info::Language(without_mark(word).to_owned()),
            };
            self.open_leaf(Leaf::Code {
                fence: backticks,
                column,
                info,
                lines: Vec::new(),
            });
            return true;
        }
        let colons = fence_length(rest, b':');
        if colons >= 3
            && let Some(word) = fence_word(rest_at(rest, colons))
        {
            let attrs = self.take_pending();
            self.note_child(Child::Other);
            self.push_frame(Frame {
                container: Container::Div {
                    fence: colons,
                    class: (!word.is_empty()).then(|| without_mark(word).to_owned()),
                },
                attrs,
                children: Vec::new(),
            });
            return true;
        }
        if super::table::is_row(rest) {
            self.open_leaf(Leaf::Table {
                rows: vec![rest.to_owned()],
                blank: false,
            });
            return true;
        }
        false
    }

    /// Opens an item, joining the open list when its marker is compatible.
    fn start_item(&mut self, marker: Marker, column: usize) {
        let joined = match self.stack.last_mut() {
            Some(Frame {
                container:
                    Container::List {
                        marker: current,
                        loose,
                        last_blank,
                        ..
                    },
                ..
            }) => current.joins(&marker).map(|narrowed| {
                *current = narrowed;
                if *last_blank {
                    *loose = true;
                }
            }),
            _ => None,
        };
        let held_back = joined.is_none() && self.pending_target == PendingTarget::FirstItem;
        if joined.is_none() {
            let after_list = matches!(
                self.stack.last().and_then(|frame| frame.children.last()),
                Some(Block {
                    kind: Kind::List { .. },
                    ..
                })
            );
            let attrs = if after_list && (held_back || !self.attr_block) {
                // A list right after a list shares the attributes it took.
                if let Some(Block {
                    kind: Kind::List { continued, .. },
                    ..
                }) = self
                    .stack
                    .last_mut()
                    .and_then(|frame| frame.children.last_mut())
                {
                    *continued = true;
                }
                self.closed_list_attrs.clone()
            } else if held_back {
                Attributes::default()
            } else {
                self.take_pending()
            };
            self.note_child(Child::List);
            self.push_frame(Frame {
                container: Container::List {
                    marker,
                    items: Vec::new(),
                    loose: false,
                    last_blank: false,
                },
                attrs,
                children: Vec::new(),
            });
        }
        // The attributes an earlier item left go to the blocks of this one, past blank lines.
        let carried = if joined.is_some() || held_back {
            self.take_pending()
        } else {
            Attributes::default()
        };
        self.push_frame(Frame {
            container: Container::Item {
                column,
                blank: false,
                attribute_blocks: 0,
                attributes_last: false,
                term_blank: false,
                section_level: None,
                separated: false,
                definition: matches!(marker, Marker::Definition),
                task: match marker {
                    Marker::Task(checked) => Some(checked),
                    _ => None,
                },
            },
            attrs: carried,
            children: Vec::new(),
        });
    }

    fn start_blocks(&mut self, line: &str, mut position: usize) {
        let mut opened = false;
        // Where a thematic break could start, so nested markers do not rescan the line.
        let break_from = line
            .bytes()
            .rposition(|byte| !matches!(byte, b'*' | b'-') && !is_space(byte))
            .map_or(0, |last| last + 1);
        loop {
            let start = position + indentation(line, position);
            let column = self.columns.at(line, start);
            let rest = rest_at(line, start);
            if rest.is_empty() {
                self.close_leaf();
                if !opened {
                    self.blank_line(!is_blank(line));
                }
                return;
            }
            if let Some(Frame {
                container: Container::List { marker, .. },
                ..
            }) = self.stack.last()
                && parse_marker(rest).is_none_or(|(next, _)| marker.joins(&next).is_none())
            {
                self.close_frame();
            }
            if self.start_leaf(rest, column, start >= break_from) {
                return;
            }
            if let Some((label, footnote, length)) = definition_label(rest) {
                let attrs = self.take_pending();
                self.note_child(Child::Other);
                if footnote {
                    self.push_frame(Frame {
                        container: Container::Footnote {
                            label: label.to_owned(),
                            column,
                        },
                        attrs,
                        children: Vec::new(),
                    });
                    position = start + length;
                    opened = true;
                    continue;
                }
                let url = url_characters(rest_at(rest, length)).collect();
                self.leaf = Some((
                    Leaf::Reference {
                        label: label.to_owned(),
                        url,
                    },
                    attrs,
                ));
                return;
            }
            if is_quote_marker(rest) {
                let attrs = self.take_pending();
                self.note_child(Child::Other);
                self.push_frame(Frame {
                    container: Container::Quote,
                    attrs,
                    children: Vec::new(),
                });
                position = start + 1 + usize::from(rest.len() > 1);
                opened = true;
                continue;
            }
            if let Some((marker, length)) = parse_marker(rest) {
                self.start_item(marker, column);
                position = start + length;
                opened = true;
                continue;
            }
            self.open_leaf(Leaf::Paragraph(vec![rest.to_owned()]));
            return;
        }
    }
}

/// Whether a lazy line must match the container like any other line, instead of continuing every
/// open item at once.
fn is_gated(container: &Container) -> bool {
    matches!(
        container,
        Container::Quote
            | Container::Div { .. }
            | Container::Footnote { .. }
            | Container::Caption { .. }
    )
}

/// Whether a separation directly inside `frame`, such as a table closed by a following block,
/// counts like a blank line in it: only in an item, and there not in a definition's term slot.
fn separates_in_item(frame: &Frame) -> bool {
    match frame.container {
        Container::Item {
            definition,
            attribute_blocks,
            ..
        } => !(definition && attribute_blocks == 0 && frame.children.is_empty()),
        _ => false,
    }
}

/// Whether `kind` opens a top-level section of an item whose shallowest heading so far is at
/// `section_level`: any block before the first heading, and a heading no deeper than every earlier
/// one, which then becomes the shallowest.
fn opens_section(section_level: &mut Option<usize>, kind: &Kind) -> bool {
    match kind {
        Kind::Reference { .. } | Kind::Footnote { .. } => false,
        Kind::Heading { level, .. } => {
            let opens = section_level.is_none_or(|open| *level <= open);
            if opens {
                *section_level = Some(*level);
            }
            opens
        }
        _ => section_level.is_none(),
    }
}

/// Records attributes that reached no block, so their id still counts as used.
fn push_unattached(children: &mut Vec<Block>, attrs: Attributes) {
    if attrs.id().is_some() {
        children.push(Block {
            attrs,
            kind: Kind::Unattached,
        });
    }
}

/// The length of a leading `#` run, if any.
fn heading_level_run(text: &str) -> Option<usize> {
    let run = fence_length(text, b'#');
    (run > 0).then_some(run)
}

#[cfg(test)]
mod tests {
    use super::{Block, Info, Kind, parse};

    #[test]
    fn preserved_tabs_act_as_whitespace_reaching_the_next_tab_stop() {
        let pairs = [
            ("-\ta\n", "- a\n"),
            ("1.\ta\n", "1. a\n"),
            (":\ta\n", ": a\n"),
            ("-\t[ ]\ta\n", "- [ ] a\n"),
            (">\t> a\n", "> > a\n"),
            ("#\ta\n", "# a\n"),
            ("\ta\n", "a\n"),
            ("***\t\n", "***\n"),
            ("```\tpy\nx\n```\t\n", "```py\nx\n```\n"),
            ("::: d\nx\n\t:::\n", "::: d\nx\n:::\n"),
            ("| a |\n^\tcap\n", "| a |\n^ cap\n"),
            ("[a]:\t/u\n\t/v\n", "[a]: /u\n /v\n"),
            // Tab stops sit at columns 3, 7 and 11, so a leading tab indents by three.
            ("  - a\n\n\tb\n", "  - a\n\n   b\n"),
            ("   - a\n\n\tb\n", "   - a\n\n   b\n"),
            ("   - a\n\n\t b\n", "   - a\n\n    b\n"),
            ("   - a\n\n   \tb\n", "   - a\n\n       b\n"),
        ];
        for (tabbed, spaced) in pairs {
            assert_eq!(parse(tabbed), parse(spaced), "{tabbed:?}");
        }
    }

    fn code(text: &str) -> Vec<Block> {
        vec![Block {
            attrs: super::Attributes::default(),
            kind: Kind::Code {
                info: Info::Language(String::new()),
                text: text.to_owned(),
            },
        }]
    }

    #[test]
    fn code_lines_lose_whole_tabs_that_start_before_the_fence_column() {
        assert_eq!(parse("  ```\n\tx\n  ```\n"), code("x\n"));
        assert_eq!(parse("   ```\n\t\tx\n   ```\n"), code("\tx\n"));
        assert_eq!(parse("\t```\n    x\n\t```\n"), code(" x\n"));
    }

    #[test]
    fn only_the_first_code_line_drops_a_byte_order_mark() {
        assert_eq!(
            parse("```\n\u{feff}x\n\u{feff}y\n```\n"),
            code("x\n\u{feff}y\n")
        );
        assert_eq!(parse("```\n\n\u{feff}y\n```\n"), code("\n\u{feff}y\n"));
    }
}
