//! Block rendering into lines.

use std::collections::BTreeSet;

use carta_ast::{Block, Inline, ListAttributes, ListNumberStyle};
use carta_core::budget;

use super::State;
use super::attributes::{Pairs, Wrappers, auto_id, implied_id, is_wrapper};
use super::layout::{Item, Start, fill};
use super::sections::{ends_section, opens_section, section};
use crate::common::{attribute_value, display_width, offset_as_i64, wrap_delim};

impl State {
    /// Renders `blocks` separated by blank lines; blocks that render empty vanish.
    pub(super) fn blocks(&mut self, blocks: &[Block], width: Option<usize>) -> Vec<String> {
        self.blocks_with_gap(blocks, width).0
    }

    /// Renders `blocks` into lines, with what a caller needs to place the blank lines around them.
    /// It reports whether blocks rendering nothing precede the first line, the soft blank line the
    /// first block opens with, and, when no block renders a line, how many soft blank lines follow
    /// the first block.
    pub(super) fn blocks_with_gap(
        &mut self,
        blocks: &[Block],
        width: Option<usize>,
    ) -> (Vec<String>, bool, Option<String>, usize) {
        let outer = std::mem::take(&mut self.flow.leading_gap);
        let outer_soft = self.flow.leading_soft.take();
        let outer_softs = std::mem::take(&mut self.flow.trailing_softs);
        // The sequence's own soft end is left for the caller.
        self.flow.soft_end = false;
        self.flow.soft_run = 0;
        let mut lines = Vec::new();
        self.depth = self.depth.saturating_add(1);
        self.push_blocks(blocks, width, &Wrappers::None, &mut lines);
        self.depth = self.depth.saturating_sub(1);
        let gap = std::mem::replace(&mut self.flow.leading_gap, outer) && !lines.is_empty();
        let soft = std::mem::replace(&mut self.flow.leading_soft, outer_soft);
        let softs = std::mem::replace(&mut self.flow.trailing_softs, outer_softs);
        let softs = if lines.is_empty() { softs } else { 0 };
        (lines, gap, soft, softs)
    }

    /// Renders `blocks` inside a container, where section divs dissolve into their headings.
    pub(super) fn nested_blocks(&mut self, blocks: &[Block], width: Option<usize>) -> Vec<String> {
        let outer = self.scope.enter_container();
        let lines = self.blocks(blocks, width);
        self.scope.leave_container(outer);
        lines
    }

    /// Renders container `blocks` below a marker standing alone on its line; blocks rendering
    /// nothing before the first line, there or `before` them, leave a blank line.
    pub(super) fn blocks_below_marker(
        &mut self,
        blocks: &[Block],
        width: Option<usize>,
        before: bool,
    ) -> Vec<String> {
        let outer = self.scope.enter_container();
        let (mut lines, gap, soft, _) = self.blocks_with_gap(blocks, width);
        self.scope.leave_container(outer);
        if lines.is_empty() {
            return lines;
        }
        if gap || before {
            lines.insert(0, String::new());
        } else if let Some(soft) = soft {
            lines.insert(0, soft);
        }
        lines
    }

    /// Renders container `blocks` whose first line follows a marker (list item, note).
    pub(super) fn marked_blocks(&mut self, blocks: &[Block], width: Option<usize>) -> Vec<String> {
        let outer = self.scope.enter_container();
        self.flow.after_marker = true;
        let (mut lines, gap, soft, softs) = self.blocks_with_gap(blocks, width);
        self.flow.after_marker = false;
        self.flow.room = None;
        self.flow.overhang = 0;
        self.scope.leave_container(outer);
        if softs > 0 {
            // The marker line ends, then the soft blank line closes the container.
            self.flow.soft_end = true;
            self.flow.soft_run = softs;
            return vec![String::new(), String::new()];
        }
        if gap {
            // The marker line ends, then a blank line stands for the empty leading blocks.
            lines.splice(0..0, [String::new(), String::new()]);
        } else if let Some(soft) = soft {
            lines.splice(0..0, [String::new(), soft]);
        }
        lines
    }

    /// Appends rendered `blocks` to `lines`. A wrapper div's children join the sequence directly,
    /// each carrying the div's attributes.
    fn push_blocks(
        &mut self,
        blocks: &[Block],
        width: Option<usize>,
        extra: &Wrappers<'_>,
        lines: &mut Vec<String>,
    ) {
        // A top-level heading's section takes the following siblings up to a heading as high.
        let mut section_level = None;
        for block in blocks {
            if section_level.is_some_and(|level| ends_section(block, level)) {
                section_level = None;
                self.bullet_flag = false;
            }
            // Wrapper attributes go to a section's heading, not to the blocks inside it.
            let extra = if section_level.is_some() {
                &Wrappers::None
            } else {
                extra
            };
            if let Some(section) = section(block, self.scope.nested) {
                self.scope.section_id = Some(section.id.to_string());
                self.push_block(&section.heading, width, extra, lines);
                // The heading sits between an earlier list and one opening the section.
                self.bullet_flag = false;
                self.push_blocks(section.rest, width, &Wrappers::None, lines);
                self.bullet_flag = false;
                if let Block::Header(level, ..) = block {
                    section_level = Some(*level);
                }
                continue;
            }
            if let Block::Div(attr, inner) = block
                && is_wrapper(attr)
            {
                let mut pairs = Pairs::from_attr(attr);
                pairs.remove("wrapper");
                self.push_blocks(inner, width, &Wrappers::Layer(&pairs, extra), lines);
                continue;
            }
            self.push_block(block, width, extra, lines);
            // A bullet list (or a table written as one) flips the marker for an immediately
            // following list; anything else resets it.
            let listed = std::mem::take(&mut self.listed_table);
            self.bullet_flag =
                (listed || matches!(block, Block::BulletList(_))) && !self.bullet_flag;
        }
        // A heading's section closes like a section div, so a list after it starts afresh.
        if section_level.is_some() {
            self.bullet_flag = false;
        }
    }

    /// Appends one rendered block after a blank line; one rendering nothing leaves no trace.
    fn push_block(
        &mut self,
        block: &Block,
        width: Option<usize>,
        extra: &Wrappers<'_>,
        lines: &mut Vec<String>,
    ) {
        let after_soft = std::mem::take(&mut self.flow.soft_end);
        let after_run = std::mem::take(&mut self.flow.soft_run);
        let previous = std::mem::take(&mut self.flow.marker_space);
        self.flow.after_blank = !lines.is_empty()
            || self.flow.leading_gap
            || std::mem::take(&mut self.flow.blank_before);
        let rendered = self.block(block, width, extra);
        let soft_end = std::mem::take(&mut self.flow.soft_end);
        let soft_run = std::mem::take(&mut self.flow.soft_run);
        let marker_space = std::mem::take(&mut self.flow.marker_space)
            && matches!(
                block,
                Block::BulletList(_)
                    | Block::OrderedList(..)
                    | Block::DefinitionList(_)
                    | Block::BlockQuote(_)
                    | Block::Table(_)
            );
        self.flow.marker_space = previous;
        let soft = self.flow.soft.take();
        // A lone empty line (a quote of empty content) is a blank that merges with its neighbors.
        let blank = matches!(block, Block::BlockQuote(_))
            && rendered.as_deref().is_some_and(|rendered| rendered == [""]);
        // A soft end before a quote stays apart from it, or both would read as one quote.
        let opens_quote = rendered
            .as_ref()
            .and_then(|rendered| rendered.first())
            .is_some_and(|line| line.starts_with('>'));
        // A lone empty first line is content (spaces after a marker), not a separator.
        let ends_blank = lines.len() > 1 && lines.last().is_some_and(String::is_empty)
            || after_soft && !opens_quote;
        match rendered {
            Some(_) if blank && ends_blank => {
                self.flow.soft_end = after_soft;
                self.flow.soft_run = after_run.saturating_add(1);
            }
            Some(rendered) if !lines.is_empty() => {
                self.flow.marker_space = marker_space;
                self.flow.soft_end = soft_end;
                self.flow.soft_run = if blank { 1 } else { soft_run };
                let mut rendered = rendered.into_iter().peekable();
                if !ends_blank {
                    lines.push(String::new());
                }
                // A block opening with an empty line shares the blank line before it.
                rendered.next_if(String::is_empty);
                lines.extend(rendered);
            }
            Some(rendered) if !blank => {
                self.flow.marker_space = marker_space;
                self.flow.soft_end = soft_end;
                self.flow.soft_run = soft_run;
                self.flow.leading_soft = soft;
                let mut rendered = rendered.into_iter().peekable();
                // Blocks rendering nothing before absorb an opening blank line.
                if self.flow.leading_gap {
                    rendered.next_if(String::is_empty);
                }
                lines.extend(rendered);
            }
            Some(_) if lines.is_empty() => {
                if self.depth == 1 {
                    self.body_opening.empty_lines = self.body_opening.empty_lines.saturating_add(1);
                }
                // After other blocks rendering nothing, the soft blank line stays at the end.
                if self.flow.leading_gap {
                    self.flow.trailing_softs = self.flow.trailing_softs.saturating_add(1);
                }
                self.flow.leading_gap = true;
                self.flow.blank_only = true;
            }
            _ if lines.is_empty() => {
                // Only a gap before any empty line takes the place of a template line end.
                self.body_opening.gap |= self.depth == 1 && !self.flow.leading_gap;
                self.flow.leading_gap = true;
            }
            _ => {
                self.flow.soft_end = after_soft;
                self.flow.soft_run = after_run;
            }
        }
    }

    /// Renders one block, or `None` when it produces no output.
    fn block(
        &mut self,
        block: &Block,
        width: Option<usize>,
        extra: &Wrappers<'_>,
    ) -> Option<Vec<String>> {
        if budget::exhausted() {
            return None;
        }
        let after_marker = std::mem::take(&mut self.flow.after_marker);
        let after_blank = std::mem::take(&mut self.flow.after_blank);
        let room = self.flow.room.take();
        let overhang = std::mem::take(&mut self.flow.overhang);
        let overhang = if after_marker { overhang } else { 0 };
        let opening = std::mem::take(&mut self.opening);
        // Negative when a dropped quote prefix leaves the first line more room than the width.
        let column = width
            .zip(room)
            .filter(|_| after_marker)
            .map_or(offset_as_i64(opening), |(width, room)| {
                offset_as_i64(width) - room
            });
        let attr = if matches!(block, Block::Div(..)) {
            Vec::new()
        } else {
            extra.pairs().lines(width, column)
        };
        // Attribute lines take the marker's line, so a list below them opens a line of full width.
        let (list_room, list_overhang) = if attr.is_empty() {
            (room, overhang)
        } else {
            (None, 0)
        };
        let line_start = content_start(
            &attr,
            column,
            after_marker || opening > 0,
            self.flush(),
            self.hang(width),
        );
        let mut lines = match block {
            Block::Plain(inlines) | Block::Para(inlines) => {
                let items = self.inlines(inlines);
                let lines = fill_text(&items, width, line_start);
                // Spaces alone after a marker still count as content, keeping the marker's space;
                // soft breaks do not.
                if after_marker && lines.iter().all(String::is_empty) && !is_soft_items(&items) {
                    return Some(if attr.is_empty() {
                        vec![String::new()]
                    } else {
                        attr
                    });
                }
                lines
            }
            Block::Header(level, attr, inlines) => {
                return Some(self.header(*level, attr, inlines, width, extra, column));
            }
            Block::HorizontalRule => vec!["* * * *".to_owned()],
            Block::CodeBlock(attr, text) => {
                return Some(code_block(
                    text,
                    attr,
                    merged_attr(attr, extra, width, column),
                ));
            }
            Block::RawBlock(format, text) => {
                if format.0 != "djot" {
                    return (!attr.is_empty()).then_some(attr);
                }
                raw_lines(text)
            }
            Block::BlockQuote(blocks) => {
                // An opening quote's prefix is dropped, so its first line stays on the marker line;
                // attribute lines take that line instead.
                let marked = after_marker && attr.is_empty();
                return self.attributed_quote(blocks, width, attr, marked, room);
            }
            Block::BulletList(items) => {
                let marker = if self.bullet_flag { "+" } else { "-" };
                let markers = vec![marker.to_owned(); items.len()];
                self.flow.room = list_room;
                self.flow.overhang = list_overhang;
                self.list(items, &markers, width, false)
            }
            Block::OrderedList(attributes, items) => {
                let markers = ordered_markers(attributes, items.len());
                self.flow.room = list_room;
                self.flow.overhang = list_overhang;
                self.list(items, &markers, width, false)
            }
            Block::Div(attr, blocks) => self.div(attr, blocks, width, extra, column),
            Block::LineBlock(rows) => self.line_block(rows, width, line_start),
            Block::DefinitionList(entries) => {
                self.flow.room = list_room;
                self.flow.overhang = list_overhang;
                self.definition_list(entries, width)
            }
            Block::Figure(attr, caption, content) => {
                self.flow.after_marker = after_marker;
                self.flow.room = room;
                return self.figure(attr, &caption.long, content, width, extra);
            }
            Block::Table(table) => return Some(self.table(table, width, extra, column, overhang)),
        };
        // The separator before a text block swallows the line ends opening it.
        if after_blank && attr.is_empty() && is_text(block) {
            let leading = lines.iter().take_while(|line| line.is_empty()).count();
            lines.drain(..leading);
        }
        above_attr(attr, lines)
    }

    /// Renders a block quote below its attribute lines `attr`; `marked` when its first line shares
    /// a marker's line, which has `room` columns left.
    fn attributed_quote(
        &mut self,
        blocks: &[Block],
        width: Option<usize>,
        attr: Vec<String>,
        marked: bool,
        room: Option<i64>,
    ) -> Option<Vec<String>> {
        self.flow.after_marker = marked;
        self.flow.room = room.filter(|_| marked);
        let mut lines = self.block_quote(blocks, width);
        // An empty quote leaves the marker state unconsumed.
        self.flow.after_marker = false;
        self.flow.room = None;
        if lines == [""] && attr.is_empty() {
            return Some(lines);
        }
        // An attribute line, like a fence, shows the quote's opening blank line.
        if !attr.is_empty() {
            lines.splice(0..0, self.flow.soft.take());
        }
        above_attr(attr, lines)
    }

    /// Renders a figure as a div holding its content and a `caption` div.
    fn figure(
        &mut self,
        attr: &carta_ast::Attr,
        caption: &[Block],
        content: &[Block],
        width: Option<usize>,
        extra: &Wrappers<'_>,
    ) -> Option<Vec<String>> {
        let caption_div = Block::Div(
            Box::new(carta_ast::Attr {
                classes: vec!["caption".into()],
                ..carta_ast::Attr::default()
            }),
            caption.to_vec(),
        );
        let mut blocks = content.to_vec();
        blocks.push(caption_div);
        let outer = std::mem::replace(&mut self.scope.nested, true);
        let lines = self.block(&Block::Div(Box::new(attr.clone()), blocks), width, extra);
        self.scope.nested = outer;
        lines
    }

    /// Renders a fenced div; fences grow with the divs nested inside.
    fn div(
        &mut self,
        attr: &carta_ast::Attr,
        blocks: &[Block],
        width: Option<usize>,
        extra: &Wrappers<'_>,
        column: i64,
    ) -> Vec<String> {
        let fence = ":".repeat(3usize.saturating_add(fence_count(blocks, self.scope.nested)));
        // Fences grow with depth, so deep div chains are quadratic in output.
        budget::charge(fence.len().saturating_mul(2));
        let mut lines = merged_attr(attr, extra, width, column);
        lines.push(fence.clone());
        let (inner, gap, soft, _) = self.blocks_with_gap(blocks, width);
        let soft_end = std::mem::take(&mut self.flow.soft_end);
        if gap {
            lines.push(String::new());
        } else if let Some(soft) = soft {
            lines.push(soft);
        }
        if !is_hollow(blocks) {
            lines.extend(inner);
            if !lines.last().is_some_and(String::is_empty) && !soft_end {
                lines.push(String::new());
            }
        }
        lines.push(fence);
        lines
    }

    fn block_quote(&mut self, blocks: &[Block], width: Option<usize>) -> Vec<String> {
        let outer = self.scope.enter_container();
        let (inner, gap, soft, _) =
            self.blocks_with_gap(blocks, width.map(|w| w.saturating_sub(2)));
        self.scope.leave_container(outer);
        let soft_end = std::mem::take(&mut self.flow.soft_end);
        // Only a quote with no content blocks shows a bare prefix; empty content leaves nothing.
        if inner.iter().all(String::is_empty) {
            return if is_hollow(blocks) {
                vec![">".to_owned()]
            } else {
                vec![String::new()]
            };
        }
        budget::charge(inner.len().saturating_mul(2));
        // Content opening with empty blocks leads with a blank line inside the quote.
        let lead = if gap { Some(String::new()) } else { soft };
        self.flow.soft = lead.map(|line| quote_line(&line));
        self.flow.soft_end = soft_end || inner.last().is_some_and(String::is_empty);
        inner.into_iter().map(|line| quote_line(&line)).collect()
    }

    /// Renders line block rows joined by backslash breaks; trailing empty rows vanish.
    fn line_block(
        &mut self,
        rows: &[Vec<Inline>],
        width: Option<usize>,
        start: Start,
    ) -> Vec<String> {
        let mut lines = Vec::new();
        let count = rows.len();
        for (index, row) in rows.iter().enumerate() {
            let items = if index.saturating_add(1) < count {
                let mut row = row.clone();
                // Trimmed text still parts the content before it from the break.
                if trim_row(&mut row) {
                    row.push(Inline::Str(carta_ast::Text::default()));
                }
                let mut items = self.inlines_before_break(&row);
                items.push(Item::Text("\\".to_owned()));
                items
            } else {
                self.inlines(row)
            };
            if index == 0 {
                lines.extend(fill(&items, width, start));
                continue;
            }
            // A later row continues after a break, so its leading soft spaces never leave a blank.
            let leading = items
                .iter()
                .take_while(|item| **item == Item::Space)
                .count();
            let row_start = Start {
                column: 0,
                fresh_line: true,
                flush: start.flush,
                hang: Some(0),
            };
            lines.extend(fill(
                items.get(leading..).unwrap_or_default(),
                width,
                row_start,
            ));
        }
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        lines
    }

    /// Renders a heading: an optional attribute line, then the hashes and unindented text.
    fn header(
        &mut self,
        level: i64,
        attr: &carta_ast::Attr,
        inlines: &[Inline],
        width: Option<usize>,
        extra: &Wrappers<'_>,
        column: i64,
    ) -> Vec<String> {
        let level = usize::try_from(level).unwrap_or(0);
        budget::charge(level);
        if budget::exhausted() {
            return Vec::new();
        }
        let hashes = "#".repeat(level);
        let mut pairs = Pairs::from_attr(attr);
        extra.apply(&mut pairs);
        // A section's own identifier equal to the one its text implies is omitted, and every
        // heading omits the key it comes from.
        if let Some(id) = self.scope.section_id.take() {
            let key = auto_id(&self.heading_text(inlines));
            if implied_id(&key) == id {
                pairs.drop_ids(&BTreeSet::from([id]));
                self.implied_ids.insert(key);
            }
        }
        pairs.drop_ids(&self.implied_ids);
        self.kept_ids.extend(pairs.ids().map(str::to_owned));
        let mut lines = pairs.lines(width, column);
        // The space after the hashes breaks like any other and absorbs leading soft breaks.
        let mut items = vec![Item::Text(hashes), Item::Space];
        items.extend(self.inlines(inlines));
        lines.extend(fill(
            &items,
            width,
            Start {
                column: if lines.is_empty() { column } else { 0 },
                fresh_line: true,
                flush: self.flush(),
                hang: Some(0),
            },
        ));
        lines
    }

    /// The plain text a heading's identifier derives from; notes take labels as they are met.
    fn heading_text(&mut self, inlines: &[Inline]) -> String {
        let mut text = String::new();
        for inline in inlines {
            match inline {
                Inline::Str(value) | Inline::Code(_, value) => text.push_str(value),
                // Math stands apart from adjacent words, as if set between dollar signs.
                Inline::Math(_, value) => {
                    text.push('$');
                    text.push_str(value);
                    text.push('$');
                }
                Inline::Space | Inline::SoftBreak | Inline::LineBreak => text.push(' '),
                Inline::Emph(children)
                | Inline::Underline(children)
                | Inline::Strong(children)
                | Inline::Strikeout(children)
                | Inline::Superscript(children)
                | Inline::Subscript(children)
                | Inline::SmallCaps(children)
                | Inline::Cite(_, children)
                | Inline::Link(_, children, _)
                | Inline::Image(_, children, _)
                | Inline::Span(_, children) => text.push_str(&self.heading_text(children)),
                Inline::Quoted(kind, children) => {
                    let (open, close) = match kind {
                        carta_ast::QuoteType::DoubleQuote => ('\u{1c}', '\u{1d}'),
                        carta_ast::QuoteType::SingleQuote => ('\u{18}', '\u{19}'),
                    };
                    text.push(open);
                    text.push_str(&self.heading_text(children));
                    text.push(close);
                }
                Inline::RawInline(..) => {}
                Inline::Note(blocks) => {
                    // Inside a note definition the identifier pass takes no labels.
                    let label = if self.scope.in_note {
                        self.note_counter.saturating_add(1)
                    } else {
                        self.note(blocks)
                    };
                    text.push_str("[^");
                    text.push_str(&label.to_string());
                    text.push(']');
                }
            }
        }
        text
    }

    /// Renders list items behind their markers with hanging continuation lines. Items are
    /// separated by blank lines when `loose` is set or any item opens with a non-plain block.
    pub(super) fn list(
        &mut self,
        items: &[Vec<Block>],
        markers: &[String],
        width: Option<usize>,
        loose: bool,
    ) -> Vec<String> {
        let mut rendered = Vec::with_capacity(items.len());
        let mut narrow = Vec::with_capacity(items.len());
        let mut tails = Vec::with_capacity(items.len());
        let mut soft_ends = Vec::with_capacity(items.len());
        let mut tight = true;
        let mut first_room = self.flow.room.take();
        let mut first_overhang = std::mem::take(&mut self.flow.overhang);
        for (item, marker) in items.iter().zip(markers) {
            let indent = display_width(marker).saturating_add(1);
            let inner_width = width.map(|w| w.saturating_sub(indent));
            // Only a marker wider than its line pushes the content to the next line.
            let room = first_room.take().or_else(|| width.map(offset_as_i64));
            let overhang = std::mem::take(&mut first_overhang);
            let alone = room.is_some_and(|room| room < offset_as_i64(indent));
            narrow.push(alone);
            self.flow.marker_space = false;
            rendered.push(if alone {
                self.blocks_below_marker(item, inner_width, false)
            } else {
                self.flow.room = room.map(|room| room - offset_as_i64(indent));
                self.flow.overhang = overhang;
                self.marked_blocks(item, inner_width)
            });
            tails.push(std::mem::take(&mut self.flow.marker_space));
            soft_ends.push((
                std::mem::take(&mut self.flow.soft_end),
                std::mem::take(&mut self.flow.soft_run),
            ));
            // A lone nested list just set `list_tight`, so tightness costs no second walk.
            tight &= match item.as_slice() {
                [] | [Block::Plain(_), ..] => true,
                [Block::BulletList(_) | Block::OrderedList(..)] => self.list_tight,
                _ => false,
            };
        }
        self.list_tight = tight;
        let separated = loose || !tight;
        let mut lines: Vec<String> = Vec::new();
        let mut marker_space = false;
        let mut soft_end = false;
        let mut last_run = 0;
        for (((((item, marker), mut inner), alone), tail), (item_soft_end, run)) in items
            .iter()
            .zip(markers)
            .zip(rendered)
            .zip(narrow)
            .zip(tails)
            .zip(soft_ends)
        {
            marker_space = false;
            // A tight list drops the blank an item's empty trailing quote leaves, unless two do.
            last_run = run;
            let tight = !separated && run < 2;
            if tight && item_soft_end {
                inner.pop();
            }
            while tight && inner.len() > 1 && inner.last().is_some_and(String::is_empty) {
                inner.pop();
            }
            let after_soft = std::mem::replace(&mut soft_end, separated && item_soft_end);
            if separated
                && !after_soft
                && lines.last().is_some_and(|line: &String| !line.is_empty())
            {
                lines.push(String::new());
            }
            let indent = " ".repeat(display_width(marker).saturating_add(1));
            budget::charge(indent.len().saturating_mul(inner.len()));
            // A blank item in a loose list keeps the space after its marker.
            if (inner.is_empty() || is_void(item)) && (is_hollow(item) || !separated) {
                lines.push(marker.clone());
                soft_end = false;
                continue;
            }
            marker_space = if inner.is_empty() { !alone } else { tail };
            let mut inner = inner.into_iter();
            if alone {
                lines.push(marker.clone());
            } else {
                let first = inner.next().unwrap_or_default();
                lines.push(format!("{marker} {}", strip_quote_prefixes(&first, item)));
            }
            lines.extend(inner.map(|line| indented(line, &indent)));
            if marker_space && !separated {
                trim_marker_space(&mut lines);
                marker_space = false;
            }
        }
        self.flow.marker_space = marker_space;
        self.flow.soft_end = soft_end;
        self.flow.soft_run = last_run;
        lines
    }
}

impl State {
    /// Renders definition entries: `: term`, then each definition indented two columns; with an
    /// empty term the first definition starts on the marker line.
    fn definition_list(
        &mut self,
        entries: &[(Vec<Inline>, Vec<Vec<Block>>)],
        width: Option<usize>,
    ) -> Vec<String> {
        let mut lines = Vec::new();
        let inner_width = width.map(|w| w.saturating_sub(2));
        let loose = entries
            .iter()
            .any(|(_, definitions)| is_loose_entry(definitions));
        let mut first_room = self.flow.room.take();
        let mut first_overhang = std::mem::take(&mut self.flow.overhang);
        let mut marker_space = false;
        let mut soft_end = false;
        let mut last_run = 0;
        for (term, definitions) in entries {
            marker_space = false;
            last_run = 0;
            let after_soft = std::mem::take(&mut soft_end);
            if loose && !after_soft && lines.last().is_some_and(|line: &String| !line.is_empty()) {
                lines.push(String::new());
            }
            let room = first_room.take().or_else(|| width.map(offset_as_i64));
            // A marker wider than its line stands alone and the entry starts on the next line.
            let alone = room.is_some_and(|room| room < 2);
            let items = self.inlines(term);
            // As in lists, a loose entry keeps the marker's space unless it holds nothing at all.
            if is_soft_items(&items)
                && definitions.iter().all(|definition| is_void(definition))
                && (!loose
                    || term.is_empty()
                        && definitions.iter().all(|definition| is_hollow(definition)))
            {
                lines.push(":".to_owned());
                continue;
            }
            let start = Start {
                column: width
                    .zip(room)
                    .filter(|_| !alone)
                    .map_or(0, |(width, room)| offset_as_i64(width) - room),
                fresh_line: alone,
                flush: false,
                hang: Some(self.hang(inner_width)),
            };
            let mut parts = fill(&items, inner_width, start);
            let empty_term = items
                .iter()
                .all(|item| matches!(item, Item::Text(text) if text.is_empty()));
            // Without a term, definitions holding nothing at all leave no trace.
            let definitions = if empty_term {
                parts.clear();
                let hollow = definitions
                    .iter()
                    .take_while(|definition| is_hollow(definition))
                    .count();
                definitions.get(hollow..).unwrap_or_default()
            } else {
                definitions.as_slice()
            };
            self.flow.overhang = std::mem::take(&mut first_overhang);
            self.flow.room = room.map(|room| room - 2);
            let (entry_marker_space, entry_soft_end, run) =
                self.definitions(definitions, &mut parts, alone, inner_width);
            marker_space = entry_marker_space;
            soft_end = entry_soft_end;
            // As in lists, two empty trailing quotes keep their blank line.
            last_run = run;
            let tight = !loose && run < 2;
            if tight && std::mem::take(&mut soft_end) {
                parts.pop();
            }
            while tight && parts.len() > 1 && parts.last().is_some_and(String::is_empty) {
                parts.pop();
            }
            // Below a lone marker an empty term line is a blank, merging with a blank after it.
            if alone
                && parts.first().is_some_and(String::is_empty)
                && parts.get(1).is_none_or(String::is_empty)
            {
                parts.remove(0);
            }
            let opening: &[Block] = if empty_term {
                definitions.first().map_or(&[], Vec::as_slice)
            } else {
                &[]
            };
            let mut parts = parts.into_iter();
            match parts.next() {
                Some(first) if !alone => {
                    lines.push(format!(": {}", strip_quote_prefixes(&first, opening)));
                }
                Some(first) => {
                    lines.push(":".to_owned());
                    lines.push(indented(first, "  "));
                }
                None => lines.push(":".to_owned()),
            }
            lines.extend(parts.map(|line| indented(line, "  ")));
            if marker_space && !loose {
                trim_marker_space(&mut lines);
                marker_space = false;
            }
        }
        self.flow.marker_space = marker_space;
        self.flow.soft_end = soft_end;
        self.flow.soft_run = last_run;
        lines
    }

    /// Appends an entry's rendered `definitions` to `parts`, which holds the term's lines.
    /// `parts` is empty without a term. Returns whether the last line ends with a bare marker's
    /// space, whether it is a quote's soft blank line, and how many such quotes in a row end the
    /// last definition.
    fn definitions(
        &mut self,
        definitions: &[Vec<Block>],
        parts: &mut Vec<String>,
        alone: bool,
        inner_width: Option<usize>,
    ) -> (bool, bool, usize) {
        let mut room = self.flow.room.take();
        let mut marker_space = false;
        let mut soft_end = false;
        let mut run = 0;
        let mut overhang = std::mem::take(&mut self.flow.overhang);
        for (index, definition) in definitions.iter().enumerate() {
            let on_marker_line = parts.is_empty() && !alone;
            self.flow.marker_space = false;
            self.flow.blank_only = false;
            let inner = if on_marker_line {
                self.flow.room = room.take();
                self.flow.overhang = std::mem::take(&mut overhang);
                self.marked_blocks(definition, inner_width)
            } else if parts.is_empty() {
                self.blocks_below_marker(definition, inner_width, index > 0)
            } else {
                self.flow.blank_before = true;
                let lines = self.nested_blocks(definition, inner_width);
                self.flow.blank_before = false;
                lines
            };
            let blank_only = std::mem::take(&mut self.flow.blank_only);
            let definition_soft_end = std::mem::take(&mut self.flow.soft_end);
            let definition_run = std::mem::take(&mut self.flow.soft_run);
            if inner.is_empty() {
                // Definitions run together, so a blank-only one still separates.
                if blank_only
                    && !soft_end
                    && (parts.len() == 1
                        || parts.last().is_some_and(|part: &String| !part.is_empty()))
                {
                    parts.push(String::new());
                }
                // Without a term, the first definition holds the marker line even when empty.
                if on_marker_line && index == 0 {
                    parts.push(String::new());
                    marker_space = true;
                }
                continue;
            }
            marker_space = std::mem::take(&mut self.flow.marker_space);
            let mut inner = inner.into_iter().peekable();
            if !parts.is_empty() {
                // An empty term line beside the marker takes the blank; a trailing blank is shared.
                if parts.len() == 1 && !alone
                    || !soft_end && parts.last().is_some_and(|part: &String| !part.is_empty())
                {
                    parts.push(String::new());
                }
                inner.next_if(String::is_empty);
            }
            parts.extend(inner);
            soft_end = definition_soft_end;
            run = definition_run;
        }
        (marker_space, soft_end, run)
    }
}

/// Where a block's content starts: below its attribute lines at a line start, else at `column`,
/// after a marker or template text when `follows_text` is set; `flush` and `hang` as in [`Start`].
fn content_start(
    attr: &[String],
    column: i64,
    follows_text: bool,
    flush: bool,
    hang: usize,
) -> Start {
    if attr.is_empty() {
        Start {
            column,
            fresh_line: !follows_text,
            flush,
            hang: Some(hang),
        }
    } else {
        Start {
            column: 0,
            fresh_line: true,
            flush,
            hang: None,
        }
    }
}

/// Puts `attr` lines above rendered `lines`; content rendering nothing leaves the attributes alone.
fn above_attr(mut attr: Vec<String>, mut lines: Vec<String>) -> Option<Vec<String>> {
    if lines.iter().all(String::is_empty) {
        (!attr.is_empty()).then_some(attr)
    } else {
        attr.append(&mut lines);
        Some(attr)
    }
}

/// One line of block quote content behind its `>` prefix.
fn quote_line(line: &str) -> String {
    if line.is_empty() {
        ">".to_owned()
    } else {
        format!("> {line}")
    }
}

/// Drops trailing blanks from a line block row that a break follows; tells whether text went.
fn trim_row(row: &mut Vec<Inline>) -> bool {
    let mut trimmed = false;
    loop {
        match row.last_mut() {
            Some(Inline::Space) => trimmed = true,
            Some(Inline::Str(text)) => {
                let kept = super::inlines::trim_blanks(text).len();
                if kept > 0 {
                    trimmed |= kept < text.len();
                    text.truncate(kept);
                    return trimmed;
                }
                trimmed = true;
            }
            // Citations and wrapper spans adding no attributes render as their content.
            Some(Inline::Cite(_, children)) => {
                trimmed |= trim_row(children);
                if !children.is_empty() {
                    return trimmed;
                }
            }
            Some(Inline::Span(attr, children)) if adds_no_attributes(attr) => {
                trimmed |= trim_row(children);
                if !children.is_empty() {
                    return trimmed;
                }
            }
            _ => return trimmed,
        }
        row.pop();
    }
}

/// Whether `attr` marks a wrapper span that gives its content no attributes.
fn adds_no_attributes(attr: &carta_ast::Attr) -> bool {
    if !is_wrapper(attr) {
        return false;
    }
    let mut pairs = Pairs::from_attr(attr);
    pairs.remove("wrapper");
    pairs.is_empty()
}

/// Drops the `> ` prefixes of block quotes that open an item, since the first line already
/// carries the item's marker.
pub(super) fn strip_quote_prefixes<'line>(first: &'line str, blocks: &[Block]) -> &'line str {
    let mut line = first;
    let mut blocks = blocks;
    while let Some(Block::BlockQuote(inner)) = first_unwrapped(blocks) {
        // A quote of no content keeps its bare prefix.
        if first_unwrapped(inner).is_none() {
            break;
        }
        line = match line.strip_prefix("> ") {
            Some(rest) => rest,
            None if line == ">" => "",
            None => line,
        };
        blocks = inner;
    }
    line
}

/// The first block of `blocks` that is not a wrapper div, looking into wrapper divs in order.
pub(super) fn first_unwrapped(blocks: &[Block]) -> Option<&Block> {
    let mut pending = vec![blocks.iter()];
    while let Some(iter) = pending.last_mut() {
        match iter.next() {
            Some(Block::Div(attr, inner)) if is_wrapper(attr) => pending.push(inner.iter()),
            Some(block) => return Some(block),
            None => {
                pending.pop();
            }
        }
    }
    None
}

/// Renders a fenced code block below `lines`, naming the language of `attr`'s first `lang` value
/// after the opening fence. The fence is at least as long as the longest backtick run opening a
/// line, and longer than any line of backticks alone, which would close it.
fn code_block(text: &str, attr: &carta_ast::Attr, mut lines: Vec<String>) -> Vec<String> {
    let content = text.strip_suffix('\n').unwrap_or(text);
    let longest = content.split('\n').map(fence_need).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(3));
    match fence_language(attr) {
        Some(language) => lines.push(format!("{fence} {language}")),
        None => lines.push(fence.clone()),
    }
    if !text.is_empty() {
        lines.extend(content.split('\n').map(str::to_owned));
    }
    lines.push(fence);
    lines
}

/// The fence length a code `line` asks for.
fn fence_need(line: &str) -> usize {
    let indented = line.trim_start_matches([' ', '\t']);
    let rest = indented.trim_start_matches('`');
    let run = indented.len().saturating_sub(rest.len());
    if run > 0 && rest.trim_end_matches([' ', '\t', '\r']).is_empty() {
        run.saturating_add(1)
    } else if indented.len() == line.len() {
        run
    } else {
        0
    }
}

/// The first `lang` value of `attr` when it reads back as the language word of a code fence:
/// one word at most, without backticks, not opening with `=` (which marks a raw block).
fn fence_language(attr: &carta_ast::Attr) -> Option<&str> {
    let value = attribute_value(attr, "lang")?;
    let mut words = value.split([' ', '\t']).filter(|word| !word.is_empty());
    let one_word = words
        .next()
        .is_none_or(|word| !word.starts_with('=') && words.next().is_none());
    (!value.is_empty() && one_word && !value.contains(['`', '\n', '\r'])).then_some(value)
}

/// Renders `attr` with `extra` merged on top as attribute lines, the first starting at `column`.
pub(super) fn merged_attr(
    attr: &carta_ast::Attr,
    extra: &Wrappers<'_>,
    width: Option<usize>,
    column: i64,
) -> Vec<String> {
    let mut pairs = Pairs::from_attr(attr);
    extra.apply(&mut pairs);
    pairs.lines(width, column)
}

/// Number of div fences nested in `blocks` through divs and figures (a figure adds its caption's).
/// With `nested`, a section div opens a section rather than a fenced div, so its content is not
/// counted.
fn fence_count(blocks: &[Block], nested: bool) -> usize {
    // At the top level a heading opens a section holding the later blocks up to a division that
    // opens with a heading at its level or above.
    let mut section: Option<i64> = None;
    blocks
        .iter()
        .filter(|block| {
            if nested {
                return true;
            }
            if let Block::Header(level, ..) = block {
                if section.is_none_or(|open| *level <= open) {
                    section = Some(*level);
                }
                return false;
            }
            let Some(open) = section else {
                return true;
            };
            let ends = carta_core::sections::opening_heading_level(block)
                .is_some_and(|level| level <= open);
            if ends {
                section = None;
            }
            ends
        })
        .map(|block| match block {
            Block::Div(..) if opens_section(block, nested) => 0,
            Block::Div(attr, inner) if is_wrapper(attr) => fence_count(inner, nested),
            Block::Div(_, inner) => fence_count(inner, nested).saturating_add(1),
            Block::Figure(_, caption, content) => fence_count(content, true)
                .saturating_add(fence_count(&caption.long, true))
                .saturating_add(2),
            _ => 0,
        })
        .fold(0, usize::saturating_add)
}

/// The marker text for each of `count` ordered items.
pub(super) fn ordered_markers(attributes: &ListAttributes, count: usize) -> Vec<String> {
    let mut number = attributes.start;
    let mut markers = Vec::with_capacity(count);
    for _ in 0..count {
        let label = match attributes.style {
            ListNumberStyle::LowerAlpha => alpha(number, 'a'),
            ListNumberStyle::UpperAlpha => alpha(number, 'A'),
            ListNumberStyle::LowerRoman => roman(number, false),
            ListNumberStyle::UpperRoman => roman(number, true),
            _ => number.to_string(),
        };
        markers.push(wrap_delim(&label, attributes.delim));
        number = number.saturating_add(1);
    }
    markers
}

/// The letter `n - 1` places after `base`, without wrapping past `z`.
fn alpha(number: i64, base: char) -> String {
    i64::from(u32::from(base))
        .checked_add(number.saturating_sub(1))
        .and_then(|code| u32::try_from(code).ok())
        .and_then(char::from_u32)
        .map_or_else(|| "?".to_owned(), String::from)
}

/// Roman numeral for 1..=3999, empty for 0, and `?` otherwise.
fn roman(number: i64, upper: bool) -> String {
    match number {
        0 => String::new(),
        1..=3999 => crate::common::roman(number, upper),
        _ => "?".to_owned(),
    }
}

/// Prefixes a non-empty `line` with `indent`; blank lines stay empty.
pub(super) fn indented(line: String, indent: &str) -> String {
    if line.is_empty() {
        line
    } else {
        format!("{indent}{line}")
    }
}

/// Drops the space after a bare marker that ends `lines`.
fn trim_marker_space(lines: &mut [String]) {
    if let Some(last) = lines.last_mut()
        && last.ends_with(' ')
    {
        last.pop();
    }
}

/// Whether `inlines` hold nothing but soft breaks and empty text.
fn is_soft(inlines: &[Inline]) -> bool {
    inlines.iter().all(|inline| match inline {
        Inline::SoftBreak => true,
        Inline::Str(text) => text.is_empty(),
        _ => false,
    })
}

/// Whether layout `items` show nothing but soft breaks.
fn is_soft_items(items: &[Item]) -> bool {
    items.iter().all(|item| match item {
        Item::Text(text) => text.is_empty(),
        Item::Space | Item::Newline => true,
        Item::AfterBreak | Item::LineEnd => false,
    })
}

/// Fills paragraph `items` into lines; of two or more line ends closing them, the separator after
/// the block takes one more than filling drops.
fn fill_text(items: &[Item], width: Option<usize>, start: Start) -> Vec<String> {
    let mut lines = fill(items, width, start);
    if closing_line_ends(items) > 1 && lines.len() > 1 && lines.last().is_some_and(String::is_empty)
    {
        lines.pop();
    }
    lines
}

/// The lines of raw djot text: the first line end closing it ends its last line, and any more
/// stay as empty lines.
fn raw_lines(text: &str) -> Vec<String> {
    let text = text.strip_suffix('\n').unwrap_or(text);
    text.strip_suffix('\n')
        .unwrap_or(text)
        .split('\n')
        .map(str::to_owned)
        .collect()
}

/// Whether `block` renders as lines of text, whose opening line ends a separator swallows.
fn is_text(block: &Block) -> bool {
    matches!(
        block,
        Block::Plain(_) | Block::Para(_) | Block::LineBlock(_) | Block::RawBlock(..)
    )
}

/// How many literal line ends close `items`, past the spaces and soft breaks after them.
fn closing_line_ends(items: &[Item]) -> usize {
    items
        .iter()
        .rev()
        .filter(|item| !matches!(item, Item::Space | Item::Newline))
        .take_while(|item| matches!(item, Item::LineEnd))
        .count()
}

/// Whether `blocks` hold nothing but wrapper divs without content.
pub(super) fn is_hollow(blocks: &[Block]) -> bool {
    let mut pending = vec![blocks];
    while let Some(blocks) = pending.pop() {
        for block in blocks {
            match block {
                Block::Div(attr, inner) if is_wrapper(attr) => pending.push(inner),
                _ => return false,
            }
        }
    }
    true
}

/// Whether `blocks` are plain text that is soft breaks at most, so a marker before them stands bare.
fn is_void(blocks: &[Block]) -> bool {
    blocks.iter().all(|block| match block {
        Block::Plain(inlines) => is_soft(inlines),
        Block::Div(attr, inner) => is_wrapper(attr) && is_hollow(inner),
        _ => false,
    })
}

/// Whether a definition entry is loose, judged on its `definitions` run together.
fn is_loose_entry(definitions: &[Vec<Block>]) -> bool {
    let blocks: Vec<&Block> = definitions.iter().flatten().collect();
    match blocks.as_slice() {
        [] | [Block::Plain(_), ..] => false,
        [Block::BulletList(items) | Block::OrderedList(_, items)] => {
            !items.iter().all(|item| is_tight(item))
        }
        _ => true,
    }
}

/// Whether item `blocks` sit tight: empty, opening with plain text, or one list of tight items.
fn is_tight(blocks: &[Block]) -> bool {
    match blocks {
        [] | [Block::Plain(_), ..] => true,
        [Block::BulletList(items) | Block::OrderedList(_, items)] => {
            items.iter().all(|item| is_tight(item))
        }
        _ => false,
    }
}
