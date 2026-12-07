//! The block layout shared by the Markdown-family writer engines: how a block sequence is joined,
//! how definitions without definition syntax are laid out, and how a div wraps in HTML.

use carta_ast::{Block, Inline};

use super::needs_separator;
use crate::common::{
    BlockText, closing_newlines, is_blank_lines, opens_with_text_lines, push_after_closing,
};

/// The separator that keeps two blocks from merging (see [`BlockLayout::needs_separator`]).
const COMMENT_SEPARATOR: &str = "\n\n<!-- -->\n\n";

/// The opening a block sequence's first block is laid out with.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Lead {
    /// Whether the content hangs under a list marker or quote prefix, where a space that opens its
    /// first paragraph stays and an empty opening paragraph stays as an empty first line.
    pub(crate) hang: bool,
    /// The column the first line starts at, after a note's marker; an empty opening paragraph
    /// stays as an empty first line here too.
    pub(crate) initial: usize,
}

/// A joined block sequence (see [`join_blocks`]).
#[derive(Debug)]
pub(crate) struct Joined {
    pub(crate) text: String,
    /// The count of blank lines closing `text` (see [`BlockText::closing`]).
    pub(crate) closing: usize,
    /// Whether the sequence opened with an empty paragraph before other output, which leaves a
    /// blank line after a fence or term.
    #[cfg_attr(not(any(feature = "markdown", feature = "gfm")), allow(dead_code))]
    pub(crate) opened_empty: bool,
    /// Whether the sequence closes on the empty line a contentless block left, which a div fence
    /// keeps.
    #[cfg_attr(not(any(feature = "markdown", feature = "gfm")), allow(dead_code))]
    pub(crate) closes_on_empty_line: bool,
}

impl From<Joined> for BlockText {
    fn from(joined: Joined) -> Self {
        Self {
            text: joined.text,
            closing: joined.closing,
            soft_opening: false,
        }
    }
}

/// A writer's rendering of the blocks [`join_blocks`] lays out and the spacing rules that differ
/// between writers. The provided methods are the `CommonMark` writer's rules.
pub(crate) trait BlockLayout {
    /// Render a block of a sequence. `lead` is the sequence's own for its first rendered block and
    /// empty for every later one.
    fn sequence_block(&mut self, block: &Block, width: usize, lead: Lead) -> BlockText;

    /// Render one block of a definition as a sequence of its own, inside list content.
    fn definition_block(&mut self, block: &Block, width: usize) -> Joined;

    /// The line a term renders as without definition-list syntax, before its closing hard break.
    fn definition_term(&mut self, term: &[Inline]) -> String;

    /// Whether rendering is inside a list item, where a [`Block::Plain`] runs on into the block
    /// after it.
    fn in_item(&self) -> bool;

    /// Whether an HTML comment must separate `previous` from `block` so they do not merge.
    fn needs_separator(&self, previous: &Block, block: &Block) -> bool {
        needs_separator(previous, block)
    }

    /// Whether `block` keeps a blank line above it even after a [`Block::Plain`] it would otherwise
    /// run on from.
    fn stands_apart(&self, block: &Block) -> bool {
        matches!(block, Block::HorizontalRule)
    }

    /// Whether `block` follows `previous` on the next line for a reason of the writer's own.
    fn runs_on(&self, _previous: &Block, _block: &Block) -> bool {
        false
    }

    /// Whether `separator` after `previous` leaves a blank line above the next block, which that
    /// block's leading empty lines merge into.
    fn blank_above(&self, _previous: &Block, separator: &str) -> bool {
        separator != "\n"
    }

    /// Whether a definition keeps a blank line between its term line and itself.
    fn definition_opens_apart(&self, definition: &[Block]) -> bool {
        matches!(definition.first(), Some(Block::HorizontalRule))
    }
}

/// Render a block sequence, dropping blocks that produce no output. Blocks stand apart by a blank
/// line, except that inside a list item a [`Block::Plain`] runs straight on into the next block,
/// that a plain block runs on into a raw block or across a dropped one, and that certain neighbors
/// need an HTML-comment separator. A writer adds rules of its own through [`BlockLayout`].
pub(crate) fn join_blocks<H: BlockLayout>(
    host: &mut H,
    blocks: &[Block],
    width: usize,
    lead: Lead,
) -> Joined {
    let mut out = String::new();
    let mut previous: Option<&Block> = None;
    let mut dropped_raw_after_plain = false;
    let mut opens_empty = false;
    // A skipped empty paragraph still leaves its blank line before the next block.
    let mut skipped_para = false;
    let keeps_empty_opening = lead.hang || lead.initial > 0;
    // Blank lines closing `out`, which merge with the blank line of the next separator.
    let mut closing = 0;
    let mut closes_on_empty_line = false;
    for block in blocks {
        let block_lead = if previous.is_none() {
            lead
        } else {
            Lead::default()
        };
        let part = host.sequence_block(block, width, block_lead);
        let soft_opening = matches!(block, Block::Plain(_) | Block::Para(_)) && part.soft_opening;
        if part.text.is_empty() && previous.is_none() && !opens_empty {
            opens_empty = matches!(block, Block::Plain(_) | Block::Para(_));
            if opens_empty && keeps_empty_opening {
                previous = Some(block);
                continue;
            }
        }
        if part.text.is_empty() {
            // A dropped raw block leaves a plain paragraph joined to what follows by a newline.
            dropped_raw_after_plain |=
                matches!(block, Block::RawBlock(..)) && matches!(previous, Some(Block::Plain(_)));
            skipped_para |= previous.is_some() && matches!(block, Block::Para(_));
            continue;
        }
        if is_blank_lines(&part.text) {
            if previous.is_some() {
                for _ in closing..part.text.len() {
                    out.push('\n');
                }
                closing = closing.max(part.text.len());
                closes_on_empty_line = true;
                skipped_para = true;
            }
            continue;
        }
        let mut text = part.text.as_str();
        if let Some(previous) = previous {
            let separator = if host.needs_separator(previous, block) {
                COMMENT_SEPARATOR
            } else if skipped_para || host.stands_apart(block) {
                "\n\n"
            } else if dropped_raw_after_plain
                || (matches!(previous, Block::Plain(_))
                    && (host.in_item() || matches!(block, Block::RawBlock(..))))
                || host.runs_on(previous, block)
            {
                "\n"
            } else {
                "\n\n"
            };
            if soft_opening {
                text = text.strip_prefix('\n').unwrap_or(text);
            } else if host.blank_above(previous, separator) && opens_with_text_lines(block) {
                text = text.trim_start_matches('\n');
            }
            if separator.bytes().all(|byte| byte == b'\n') {
                push_after_closing(&mut out, closing, separator, "");
            } else {
                out.push_str(separator);
            }
        }
        dropped_raw_after_plain = false;
        skipped_para = false;
        out.push_str(text);
        closing = part.closing;
        closes_on_empty_line = false;
        previous = Some(block);
    }
    Joined {
        opened_empty: opens_empty && !out.is_empty(),
        text: out,
        closing,
        closes_on_empty_line,
    }
}

/// Render a definition list without definition-list syntax: each term is a line ending in a hard
/// break, and the blocks of its definitions follow, each a blank line from the next with no
/// separator between them.
pub(crate) fn bare_definition_list<H: BlockLayout>(
    host: &mut H,
    items: &[(Vec<Inline>, Vec<Vec<Block>>)],
    width: usize,
) -> BlockText {
    let groups = items
        .iter()
        .map(|(term, definitions)| {
            let term_line = host.definition_term(term);
            let mut bodies: Vec<(&Block, BlockText)> = definitions
                .iter()
                .flatten()
                .map(|block| {
                    let body = host.definition_block(block, width);
                    let text = if opens_with_text_lines(block) {
                        body.text.trim_start_matches('\n').to_owned()
                    } else {
                        body.text
                    };
                    (
                        block,
                        BlockText {
                            text,
                            closing: body.closing,
                            soft_opening: false,
                        },
                    )
                })
                .collect();
            let opens_empty = bodies.first().is_some_and(|(_, body)| body.text.is_empty());
            bodies.retain(|(_, body)| !body.text.is_empty());
            let mut body = BlockText::default();
            let mut previous: Option<&Block> = None;
            for (block, part) in bodies {
                if let Some(previous) = previous {
                    if host.needs_separator(previous, block) {
                        body.push("\n\n", &BlockText::new("<!-- -->".to_owned()));
                    }
                    body.push("\n\n", &part);
                } else {
                    body = part;
                }
                previous = Some(block);
            }
            if body.text.is_empty() {
                BlockText {
                    text: format!("{term_line}  "),
                    ..BlockText::default()
                }
            } else if opens_empty
                || definitions
                    .first()
                    .is_some_and(|first| host.definition_opens_apart(first))
            {
                BlockText {
                    text: format!("{term_line}  \n\n{}", body.text),
                    ..body
                }
            } else {
                BlockText {
                    text: format!("{term_line}  \n{}", body.text),
                    ..body
                }
            }
        })
        .collect();
    BlockText::join(groups, "\n\n")
}

/// Wrap a div's rendered content in an HTML `<div>` block opened by `open`.
pub(crate) fn html_div(open: &str, blocks: &[Block], body: &Joined) -> String {
    let text = if blocks.first().is_some_and(opens_with_text_lines) {
        body.text.trim_start_matches('\n')
    } else {
        &body.text
    };
    if text.is_empty() {
        return format!("{open}\n\n</div>");
    }
    let mut out = format!("{open}\n\n{text}");
    let closing = closing_newlines(&out).max(body.closing);
    push_after_closing(&mut out, closing, "\n\n", "</div>");
    out
}
