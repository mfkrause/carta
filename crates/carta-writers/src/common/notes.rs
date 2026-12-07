//! Footnote plumbing for the text writers: the marker-numbering host trait and the trailing-section
//! assembler.

use std::collections::VecDeque;

use super::{FILL_COLUMN, join_loose, push_after_closing, push_merging_blanks};
use carta_ast::{Block, Inline};

/// Numbers footnotes breadth-first: the notes of the running text in reading order, then the notes
/// their bodies hold, one level after another. A writer renders a note's body where its reference
/// is met, so a nested note is met before the notes that follow its parent. A first pass records
/// which note holds which ([`plan`](Self::plan)); a second pass then numbers each note finally.
///
/// Notes take slots in the order they are met: slot `n` is the `n`th note met, and slots past a
/// truncated length are forgotten on the next [`reserve`](Self::reserve).
#[derive(Debug, Default)]
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "html",
        feature = "jira",
        feature = "man",
        feature = "markdown",
        feature = "org",
        feature = "plain",
        feature = "rst"
    )),
    allow(dead_code)
)]
pub(crate) struct NoteOrder {
    /// The slot of the note whose body holds each slot's note.
    parents: Vec<Option<usize>>,
    /// The slot whose body is rendering.
    current: Option<usize>,
    /// The number of each slot from an earlier pass; empty while numbers follow the slots.
    numbers: Vec<usize>,
}

#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "html",
        feature = "jira",
        feature = "man",
        feature = "markdown",
        feature = "org",
        feature = "plain",
        feature = "rst"
    )),
    allow(dead_code)
)]
impl NoteOrder {
    /// Record that the next note takes `slot`, the count of notes held so far, and return its
    /// number.
    pub(crate) fn reserve(&mut self, slot: usize) -> usize {
        self.parents.truncate(slot);
        self.parents.push(self.current);
        self.numbers
            .get(slot)
            .copied()
            .unwrap_or_else(|| slot.saturating_add(1))
    }

    /// Mark the body of the note in `slot` as rendering, returning the outer state for
    /// [`leave`](Self::leave).
    pub(crate) fn enter(&mut self, slot: usize) -> Option<usize> {
        self.current.replace(slot)
    }

    /// Restore the state [`enter`](Self::enter) returned once the note's body is rendered.
    pub(crate) fn leave(&mut self, outer: Option<usize>) {
        self.current = outer;
    }

    /// The order for a second pass over the first `count` slots, or `None` when the numbers given
    /// are final: no note sits in another, or this pass already followed a plan.
    pub(crate) fn plan(&self, count: usize) -> Option<Self> {
        let parents = self.parents.get(..count).unwrap_or(&self.parents);
        if !self.numbers.is_empty() || parents.iter().all(Option::is_none) {
            return None;
        }
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); parents.len()];
        let mut queue = VecDeque::new();
        for (slot, parent) in parents.iter().enumerate() {
            match parent.and_then(|parent| children.get_mut(parent)) {
                Some(siblings) => siblings.push(slot),
                None => queue.push_back(slot),
            }
        }
        let mut numbers = vec![0; parents.len()];
        let mut next = 0;
        while let Some(slot) = queue.pop_front() {
            next += 1;
            if let Some(number) = numbers.get_mut(slot) {
                *number = next;
            }
            if let Some(nested) = children.get(slot) {
                queue.extend(nested);
            }
        }
        Some(Self {
            numbers,
            ..Self::default()
        })
    }

    /// Put the notes, held by slot, in the order of their numbers.
    pub(crate) fn arrange<T>(&self, notes: Vec<T>) -> Vec<T> {
        if self.numbers.is_empty() {
            return notes;
        }
        let mut numbered: Vec<(usize, T)> = notes
            .into_iter()
            .enumerate()
            .map(|(slot, note)| {
                let number = self.numbers.get(slot).copied().unwrap_or(slot + 1);
                (number, note)
            })
            .collect();
        numbered.sort_by_key(|(number, _)| *number);
        numbered.into_iter().map(|(_, note)| note).collect()
    }
}

/// A text writer that gathers footnotes inline and emits them as a trailing section. Each note is
/// referenced by a numbered `[n]` marker; its body is rendered offset so the marker shifts only the
/// first line's wrap point. The format supplies how a block and a marker-offset leading paragraph
/// render; the marker numbering and slot bookkeeping are shared here.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "plain"
    )),
    allow(dead_code)
)]
pub(crate) trait NotesHost {
    /// The accumulated note bodies, by slot.
    fn notes(&mut self) -> &mut Vec<String>;

    /// The numbering of the notes in [`notes`](Self::notes).
    fn note_order(&mut self) -> &mut NoteOrder;

    /// Render a block at the given fill width.
    fn render_block(&mut self, block: &Block, width: usize) -> String;

    /// Render a leading paragraph's text with its first line beginning `initial` columns in.
    fn render_offset_paragraph(
        &mut self,
        inlines: &[Inline],
        width: usize,
        initial: usize,
    ) -> String;

    /// The spaces per tab stop that note text is laid out with.
    fn tab_stop(&self) -> usize;

    /// The fill width a note's body lays out to: the document's configured column width.
    fn base_width(&self) -> usize {
        FILL_COLUMN
    }

    /// Whether a note's body keeps a blank line between its marker line and itself.
    fn note_opens_apart(&self, blocks: &[Block]) -> bool;

    /// Record a footnote: reserve its slot before rendering, fill the slot with the assembled body,
    /// and return the inline `[n]` marker.
    fn record_note(&mut self, blocks: &[Block]) -> String {
        self.numbered_note(blocks)
    }

    /// Record a footnote in the generic numbered form: a `[n]` reference marker and a matching
    /// `[n] body` definition whose first line is offset by the marker width. This is the layout a
    /// markdown dialect without the `footnotes` extension falls back to, so it stays reachable even
    /// when [`record_note`](Self::record_note) is overridden with a richer footnote syntax.
    fn numbered_note(&mut self, blocks: &[Block]) -> String {
        let index = self.notes().len();
        self.notes().push(String::new());
        let number = self.note_order().reserve(index);
        let marker = format!("[{number}]");
        let gap = note_label_gap(number, self.tab_stop());
        let outer = self.note_order().enter(index);
        let body = self.offset_note_body(blocks, marker.chars().count() + gap);
        self.note_order().leave(outer);
        // Only paragraph-led note bodies share the marker line.
        let starts_inline = matches!(blocks.first(), Some(Block::Plain(_) | Block::Para(_)));
        let rendered = if starts_inline {
            format!("{marker}{}{body}", " ".repeat(gap))
        } else if body.is_empty() {
            marker.clone()
        } else if self.note_opens_apart(blocks) {
            format!("{marker}\n\n{body}")
        } else {
            format!("{marker}\n{body}")
        };
        if let Some(slot) = self.notes().get_mut(index) {
            *slot = rendered;
        }
        marker
    }

    /// Render a footnote's body: the first block's opening line is offset by the marker width, every
    /// later block and continuation line sits at the margin.
    #[cfg_attr(not(any(feature = "gfm", feature = "markdown")), allow(dead_code))]
    fn note_body(&mut self, blocks: &[Block], initial: usize) -> String {
        self.offset_note_body(blocks, initial)
    }

    /// The marker-offset note body: the first block's opening line begins `initial` columns in and
    /// every later block sits at the margin. Kept separate from [`note_body`](Self::note_body) so an
    /// overriding writer can still reach the generic layout from [`numbered_note`](Self::numbered_note).
    fn offset_note_body(&mut self, blocks: &[Block], initial: usize) -> String {
        let width = self.base_width();
        let rendered = blocks
            .iter()
            .enumerate()
            .map(|(position, block)| {
                let text = if position == 0 {
                    self.note_block_offset(block, width, initial)
                } else {
                    self.render_block(block, width)
                };
                (block, text)
            })
            .collect();
        join_loose(rendered)
    }

    /// Render a block whose first line begins `initial` columns in. Only a leading paragraph wraps,
    /// so the offset is meaningful for it alone; other block kinds render at the margin.
    fn note_block_offset(&mut self, block: &Block, width: usize, initial: usize) -> String {
        match block {
            Block::Plain(inlines) | Block::Para(inlines) => {
                self.render_offset_paragraph(inlines, width, initial)
            }
            other => self.render_block(other, width),
        }
    }
}

/// The spaces between a note's label and its text: enough to pad the label `[^n]:` to one tab
/// stop, and at least one. A `[n]` label without the caret and colon keeps the same count.
#[cfg_attr(
    not(any(
        feature = "commonmark",
        feature = "gfm",
        feature = "markdown",
        feature = "plain"
    )),
    allow(dead_code)
)]
pub(crate) fn note_label_gap(number: usize, tab_stop: usize) -> usize {
    tab_stop
        .saturating_sub(number.to_string().len() + "[^]:".len())
        .max(1)
}

/// Append a gathered footnote section to a rendered body, keeping the closing blank lines.
/// Unlike [`append_notes`], blank lines closing the body merge with the blank line before the
/// notes, and blank lines closing the whole text stay.
#[cfg_attr(not(feature = "plain"), allow(dead_code))]
pub(crate) fn append_notes_keeping_blanks(body: String, notes: &[String]) -> String {
    let mut out = body;
    for note in notes {
        if out.trim_end_matches('\n').is_empty() {
            out.clone_from(note);
        } else {
            push_merging_blanks(&mut out, "\n\n", note);
        }
    }
    out
}

/// Append a gathered footnote section to a body whose closing blank lines are counted.
/// Unlike [`append_notes_keeping_blanks`], the body and each note carry the count of blank lines
/// closing them, which need not be empty lines (see [`push_after_closing`]).
#[cfg_attr(
    not(any(feature = "commonmark", feature = "gfm", feature = "markdown")),
    allow(dead_code)
)]
pub(crate) fn append_notes_after_closing(
    body: String,
    closing: usize,
    notes: &[(String, usize)],
) -> String {
    let mut out = body;
    let mut closing = closing;
    for (note, note_closing) in notes {
        if out.trim_end_matches('\n').is_empty() {
            out.clone_from(note);
        } else {
            push_after_closing(&mut out, closing, "\n\n", note);
        }
        closing = *note_closing;
    }
    out
}

/// Append a gathered footnote section to a rendered body, separated by a blank line, and trim the
/// trailing newlines. With no notes this just trims the body.
#[cfg_attr(not(feature = "org"), allow(dead_code))]
pub(crate) fn append_notes(body: String, notes: &[String]) -> String {
    let mut out = body;
    if !notes.is_empty() {
        let section = notes.join("\n\n");
        out = if out.is_empty() {
            section
        } else {
            format!("{out}\n\n{section}")
        };
    }
    out.trim_end_matches('\n').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_notes_number_after_the_notes_of_the_text() {
        // Met in rendering order: a, its notes b and c, b's note d, then e in the text.
        let mut order = NoteOrder::default();
        let mut met = vec![order.reserve(0)];
        let outer = order.enter(0);
        met.push(order.reserve(1));
        let inner = order.enter(1);
        met.push(order.reserve(2));
        order.leave(inner);
        met.push(order.reserve(3));
        order.leave(outer);
        met.push(order.reserve(4));
        assert_eq!(met, [1, 2, 3, 4, 5]);
        let plan = order.plan(5).unwrap();
        assert_eq!(plan.numbers, [1, 3, 5, 4, 2]);
        assert!(plan.plan(5).is_none());
        assert_eq!(
            plan.arrange(vec!['a', 'b', 'd', 'c', 'e']),
            ['a', 'e', 'b', 'c', 'd']
        );
    }

    #[test]
    fn notes_without_nesting_keep_their_numbers() {
        let mut order = NoteOrder::default();
        order.reserve(0);
        order.reserve(1);
        assert!(order.plan(2).is_none());
        // A slot freed by truncation is reserved afresh with no stale parent.
        let outer = order.enter(0);
        order.reserve(1);
        order.leave(outer);
        order.reserve(1);
        assert!(order.plan(2).is_none());
    }

    #[test]
    fn append_notes_sections() {
        assert_eq!(append_notes("body\n".to_owned(), &[]), "body");
        assert_eq!(
            append_notes("body".to_owned(), &["[1] note".to_owned()]),
            "body\n\n[1] note"
        );
        assert_eq!(
            append_notes(String::new(), &["[1] note".to_owned()]),
            "[1] note"
        );
    }
}
