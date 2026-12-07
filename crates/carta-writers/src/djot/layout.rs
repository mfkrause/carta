//! Greedy line filling for inline content.

use crate::common::{display_width, offset_as_i64};

/// One unit of laid-out inline content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Item {
    /// Unbreakable text, glued to adjacent text.
    Text(String),
    /// A space where a line may break; runs collapse and a trailing one is dropped.
    Space,
    /// Text that renders as `{}` only at the start of a line.
    AfterBreak,
    /// A line break, ignored when nothing precedes it on the line.
    Newline,
    /// A newline inside literal text; it always ends the line.
    LineEnd,
}

/// Where the first line of filled content begins.
#[derive(Debug, Clone, Copy)]
pub(super) struct Start {
    /// Columns already used on the first line; negative when the first line has extra room.
    pub(super) column: i64,
    /// Whether the first line counts as a line start (false after a list marker or heading hashes).
    pub(super) fresh_line: bool,
    /// Whether lines begin at the page's first column, so a breaking space after text of no
    /// width (a tab) is still at a line start.
    pub(super) flush: bool,
    /// Columns of container prefix and indentation not yet laid down on a fresh first line.
    /// An opening space does not count them against the width. `None` below a line of the
    /// block's own (an attribute line), where an opening space never breaks.
    pub(super) hang: Option<usize>,
}

/// The marker rendered by [`Item::AfterBreak`].
const AFTER_BREAK: &str = "{}";

/// Lays `items` out into lines no wider than `width` where possible (`None` never wraps).
pub(super) fn fill(items: &[Item], width: Option<usize>, start: Start) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut column = start.column;
    let mut line_start = start.fresh_line;
    let mut pending_space = false;
    let mut index = 0;
    while let Some(item) = items.get(index) {
        match item {
            Item::Space => pending_space = true,
            Item::Newline | Item::LineEnd => {
                // A break with nothing before it on the line is a no-op.
                if !line.is_empty() || !line_start || *item == Item::LineEnd {
                    lines.push(std::mem::take(&mut line));
                }
                column = 0;
                line_start = true;
                pending_space = false;
            }
            Item::Text(_) | Item::AfterBreak => {
                if pending_space {
                    pending_space = false;
                    let chunk = chunk_width(items.get(index..).unwrap_or_default());
                    let at_line_start = line_start && line.is_empty() || start.flush && column == 0;
                    // An overflowing space opening the content still breaks, leaving an empty line.
                    let opening = start.fresh_line && lines.is_empty() && line.is_empty();
                    let hang = if opening { start.hang } else { Some(0) };
                    let overflows = width.zip(hang).is_some_and(|(limit, hang)| {
                        column
                            .saturating_add(1)
                            .saturating_add(offset_as_i64(chunk))
                            > offset_as_i64(limit).saturating_add(offset_as_i64(hang))
                    });
                    if overflows && (!line.is_empty() || !line_start || opening) {
                        lines.push(std::mem::take(&mut line));
                        column = 0;
                        line_start = true;
                    } else if !at_line_start {
                        line.push(' ');
                        column = column.saturating_add(1);
                        line_start = false;
                    }
                }
                let text = match item {
                    Item::Text(text) => text.as_str(),
                    _ if line_start && line.is_empty() => AFTER_BREAK,
                    _ => "",
                };
                line.push_str(text);
                column = column.saturating_add(offset_as_i64(display_width(text)));
                if !text.is_empty() {
                    line_start = false;
                }
            }
        }
        index = index.saturating_add(1);
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines
}

/// Width of the text and after-break items up to the next space or line break.
pub(super) fn chunk_width(items: &[Item]) -> usize {
    items
        .iter()
        .take_while(|item| matches!(item, Item::Text(_) | Item::AfterBreak))
        .map(|item| match item {
            Item::Text(text) => display_width(text),
            _ => 0,
        })
        .sum()
}

/// Width of each hard line of unwrapped `items`, counting every breakable space, even a trailing
/// one, and a `{}` while nothing of any width precedes it.
pub(super) fn measure(items: &[Item]) -> Vec<usize> {
    items
        .split(|item| matches!(item, Item::Newline | Item::LineEnd))
        .map(|line| {
            line.iter().fold(0usize, |width, item| {
                let extra = match item {
                    Item::Text(text) => display_width(text),
                    Item::Space => 1,
                    Item::AfterBreak if width == 0 => AFTER_BREAK.len(),
                    Item::AfterBreak | Item::Newline | Item::LineEnd => 0,
                };
                width.saturating_add(extra)
            })
        })
        .collect()
}

/// Splits text items at embedded newlines, which end lines wherever they fall.
pub(super) fn split_line_ends(items: Vec<Item>) -> Vec<Item> {
    if !items
        .iter()
        .any(|item| matches!(item, Item::Text(text) if text.contains('\n')))
    {
        return items;
    }
    let mut split = Vec::with_capacity(items.len());
    for item in items {
        match item {
            Item::Text(text) if text.contains('\n') => {
                for (index, part) in text.split('\n').enumerate() {
                    if index > 0 {
                        split.push(Item::LineEnd);
                    }
                    if !part.is_empty() {
                        split.push(Item::Text(part.to_owned()));
                    }
                }
            }
            other => split.push(other),
        }
    }
    split
}
