//! Heading level shifts, section numbering, and table-of-contents construction.

use std::fmt::Write as _;

use crate::{Error, Result, budget, walk};
use carta_ast::{Attr, Block, Document, Inline, MetaValue, Target, Text};

/// A heading carrying this class keeps the counters unchanged and receives no number.
const UNNUMBERED: &str = "unnumbered";

/// Per-level section counters, advanced one heading at a time in document order. Numbers are joined
/// from `base`.
struct Counters {
    /// The counters that may be nonzero, by level in increasing order; every other level reads zero.
    counts: Vec<(i64, i64)>,
    /// The level a number's first segment counts: the document's shallowest heading level, or 1
    /// under a nonzero offset. Levels between this and a deeper heading that precedes its first
    /// appearance read as zero.
    base: i64,
    /// Bytes of numbers still allowed before the numbering is out of all proportion to the blocks.
    allowance: usize,
}

impl Counters {
    /// Counters for numbering `blocks`, starting from `offset` (one value per level from level 1).
    fn new(blocks: &[Block], offset: &[i64]) -> Self {
        let counts = (1..)
            .zip(offset.iter().copied())
            .filter(|(_, start)| *start != 0)
            .collect::<Vec<_>>();
        let base = if counts.is_empty() {
            min_heading_level(blocks)
        } else {
            1
        };
        Self {
            counts,
            base,
            allowance: budget::blocks_ceiling(blocks),
        }
    }

    /// Advance the counters for a heading of `level`, returning whether it is numbered (an
    /// unnumbered heading leaves the counters unchanged). The level's counter increments and every
    /// deeper level resets.
    fn advance(&mut self, level: i64, classes: &[Text]) -> bool {
        if classes.iter().any(|class| class == UNNUMBERED) {
            return false;
        }
        let kept = self.counts.partition_point(|(at, _)| *at <= level);
        self.counts.truncate(kept);
        match self.counts.last_mut() {
            Some((at, count)) if *at == level => *count = count.wrapping_add(1),
            _ => self.counts.push((level, 1)),
        }
        true
    }

    /// The dotted number of a heading of `level` that the counters just advanced past: the counters
    /// from `base` up to this level. A document whose shallowest heading is level 2 still numbers
    /// from `1`; a skipped level reads as a zero (`1` then a level-3 heading is `1.0.1`); and a
    /// heading deeper than the base level appearing before any heading reaches that base reads with
    /// leading zeros (a level-2 heading before the first level-1 heading is `0.1`).
    ///
    /// # Errors
    /// [`Error::OutputTooLarge`] when the numbers built so far outgrow the allowance.
    fn number(&mut self, level: i64) -> Result<Text> {
        let start = self.base.min(level);
        let listed = self
            .counts
            .iter()
            .filter(|(at, _)| (start..=level).contains(at));
        let length = usize::try_from(level.abs_diff(start))
            .ok()
            .and_then(|gaps| {
                // each segment past the first takes a dot; an unlisted one is a lone zero
                let zeros = gaps
                    .saturating_add(1)
                    .saturating_sub(listed.clone().count());
                listed
                    .clone()
                    .try_fold(gaps.checked_add(zeros)?, |length, (_, count)| {
                        length.checked_add(decimal_length(*count))
                    })
            })
            .filter(|length| *length <= self.allowance)
            .ok_or(Error::OutputTooLarge)?;
        self.allowance -= length;
        let mut number = String::with_capacity(length);
        let mut listed = listed.peekable();
        for at in start..=level {
            if at != start {
                number.push('.');
            }
            match listed.next_if(|(listed_at, _)| *listed_at == at) {
                Some((_, count)) => {
                    let _ = write!(number, "{count}");
                }
                None => number.push('0'),
            }
        }
        Ok(number.into())
    }
}

/// The number of characters `value` takes in decimal, sign included.
fn decimal_length(value: i64) -> usize {
    let digits = value
        .unsigned_abs()
        .checked_ilog10()
        .map_or(1, |exponent| exponent as usize + 1);
    digits + usize::from(value < 0)
}

/// The shallowest heading level anywhere in `blocks` (recursing through divisions), or 1 when the
/// document has no headings. This anchors section numbering: it is the level a number's first segment
/// counts from.
fn min_heading_level(blocks: &[Block]) -> i64 {
    fn walk(blocks: &[Block], min: &mut Option<i64>) {
        crate::with_stack(|| walk_nested(blocks, min));
    }

    fn walk_nested(blocks: &[Block], min: &mut Option<i64>) {
        for block in blocks {
            match block {
                Block::Header(level, _, _) => {
                    *min = Some(min.map_or(*level, |current| current.min(*level)));
                }
                Block::Div(_, inner) => walk(inner, min),
                _ => {}
            }
        }
    }
    let mut min = None;
    walk(blocks, &mut min);
    min.unwrap_or(1)
}

/// Shift every heading in `document` by `by` levels, everywhere it appears. A heading the shift would
/// carry above level 1 becomes a paragraph, except that the document's opening run of headings landing
/// exactly at level 0 is lifted out entirely: the last of them supplies the document's title, replacing
/// whatever title the metadata held. Anything other than such a heading ends that opening run, but
/// when it is a division whose first class is `section`, the run continues into that division's
/// opening blocks.
pub fn shift_heading_levels(document: &mut Document, by: i64) {
    if by == 0 {
        return;
    }
    if by < 0 {
        let mut title = lift_titles(&mut document.blocks, by);
        if let Some(Block::Div(attr, blocks)) = document.blocks.first_mut()
            && attr.classes.first().is_some_and(|class| class == "section")
        {
            title = lift_titles(blocks, by).or(title);
        }
        if let Some(inlines) = title {
            document
                .meta
                .insert(Text::from("title"), MetaValue::MetaInlines(inlines));
        }
    }
    walk::for_each_block(&mut document.blocks, &mut |block| {
        if let Block::Header(level, _, inlines) = block {
            *level = level.saturating_add(by);
            if *level < 1 {
                *block = Block::Para(std::mem::take(inlines));
            }
        }
    });
}

/// Remove the opening run of headings that a shift by `by` lands at level 0, returning the text of the
/// last one.
fn lift_titles(blocks: &mut Vec<Block>, by: i64) -> Option<Vec<Inline>> {
    let count = blocks
        .iter()
        .take_while(
            |block| matches!(block, Block::Header(level, _, _) if level.saturating_add(by) == 0),
        )
        .count();
    let mut lifted: Vec<Block> = blocks.drain(..count).collect();
    match lifted.last_mut() {
        Some(Block::Header(_, _, inlines)) => Some(std::mem::take(inlines)),
        _ => None,
    }
}

/// Splice section numbers into the headings of `blocks`, walking nested sections in document order. A
/// numbered heading gains a leading `header-section-number` span holding its number, a following
/// space, and a `number` key/value attribute; an unnumbered heading is left untouched.
///
/// Each level's counter starts at `offset` (one value per level from level 1; missing levels start
/// at zero), so the first level-1 heading under offset `[3]` is `4`. A level's offset applies only
/// until a shallower heading resets it. Any nonzero offset makes every number count from level 1,
/// even in a document whose shallowest heading is deeper.
///
/// # Errors
/// [`Error::OutputTooLarge`] when the numbers are out of all proportion to the blocks, as headings
/// many levels below the shallowest one make them.
pub fn number_sections(blocks: &mut [Block], offset: &[i64]) -> Result<()> {
    let mut counters = Counters::new(blocks, offset);
    number_in(blocks, &mut counters)
}

fn number_in(blocks: &mut [Block], counters: &mut Counters) -> Result<()> {
    crate::with_stack(|| number_in_nested(blocks, counters))
}

fn number_in_nested(blocks: &mut [Block], counters: &mut Counters) -> Result<()> {
    for block in blocks {
        match block {
            Block::Header(level, attr, inlines) => {
                if counters.advance(*level, &attr.classes) {
                    // An authored number overrides the display but still advances counters.
                    let number = if let Some((_, value)) =
                        attr.attributes.iter().find(|(key, _)| key == "number")
                    {
                        value.clone()
                    } else {
                        let computed = counters.number(*level)?;
                        attr.attributes
                            .insert(0, (Text::from("number"), computed.clone()));
                        computed
                    };
                    let span = Inline::Span(
                        Box::new(section_number_attr("header-section-number")),
                        vec![Inline::Str(number)],
                    );
                    inlines.splice(0..0, [span, Inline::Space]);
                }
            }
            Block::Div(_, inner) => number_in(inner, counters)?,
            _ => {}
        }
    }
    Ok(())
}

/// Build a nested bullet list linking to the document's headings down to `depth`, or `None` when no
/// heading qualifies. With `numbered`, each entry carries a leading `toc-section-number` span holding
/// the heading's number (computed exactly as [`number_sections`] does); without it, entries carry
/// only the heading text. With `anchors`, each entry's link carries its own `toc-`-prefixed id so it
/// can be linked back to; formats that cannot represent an inline identifier pass `false` to omit it.
/// Footnotes are dropped and links unwrapped, so an entry never nests an anchor or a note marker.
/// Numbers start from `offset` as for [`number_sections`].
///
/// # Errors
/// [`Error::OutputTooLarge`] as for [`number_sections`].
pub fn build_toc(
    blocks: &[Block],
    depth: usize,
    numbered: bool,
    anchors: bool,
    offset: &[i64],
) -> Result<Option<Block>> {
    let mut walk = EntryWalk {
        depth,
        numbered,
        anchors,
        counters: Counters::new(blocks, offset),
        entries: Vec::new(),
    };
    walk.collect(blocks)?;
    let items = nest(&walk.entries);
    Ok(if items.is_empty() {
        None
    } else {
        Some(Block::BulletList(items))
    })
}

/// One contents entry: the heading's level (for nesting) and the prepared inlines (a link to the
/// heading, or plain text when the heading carries no id to target).
struct Entry {
    level: i64,
    content: Vec<Inline>,
    unlisted: bool,
    /// Headings after the containing division cannot become children.
    max_children: usize,
}

/// The walk gathering contents entries in document order, as [`build_toc`] describes.
struct EntryWalk {
    depth: usize,
    numbered: bool,
    anchors: bool,
    counters: Counters,
    entries: Vec<Entry>,
}

impl EntryWalk {
    fn collect(&mut self, blocks: &[Block]) -> Result<()> {
        crate::with_stack(|| self.collect_nested(blocks))
    }

    fn collect_nested(&mut self, blocks: &[Block]) -> Result<()> {
        for block in blocks {
            match block {
                Block::Header(level, attr, inlines) => {
                    self.heading(*level, attr, &attr.id, inlines)?;
                }
                Block::Div(division, inner) => {
                    let start = self.entries.len();
                    // A division's identifier is the target of the heading that opens it without one.
                    if let Some((Block::Header(level, heading, title), rest)) = inner.split_first()
                        && heading.id.is_empty()
                        && !division.id.is_empty()
                    {
                        self.heading(*level, heading, &division.id, title)?;
                        self.collect(rest)?;
                    } else {
                        self.collect(inner)?;
                    }
                    // headings outside a section keep their numbers but stay out of the contents
                    if !holds_one_section(inner) {
                        self.entries.truncate(start);
                    }
                    let count = self.entries.len() - start;
                    for (index, entry) in self.entries.iter_mut().skip(start).enumerate() {
                        entry.max_children = entry.max_children.min(count - index - 1);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Count a heading and list it, targeting `id`, when its level is within the depth.
    fn heading(&mut self, level: i64, attr: &Attr, id: &str, inlines: &[Inline]) -> Result<()> {
        // every heading advances the counters, even those deeper than `depth` the list omits
        let counted = self.counters.advance(level, &attr.classes);
        if (1..=self.depth).contains(&usize::try_from(level).unwrap_or(0)) {
            let authored = attr
                .attributes
                .iter()
                .find(|(key, _)| key == "number")
                .map(|(_, value)| value.as_str());
            let computed = if counted && self.numbered && authored.is_none() {
                Some(self.counters.number(level)?)
            } else {
                None
            };
            let number = authored.or(computed.as_deref());
            self.entries.push(Entry {
                level,
                content: toc_entry(id, inlines, self.numbered, number, self.anchors),
                unlisted: number.is_none() && attr.classes.iter().any(|class| class == "unlisted"),
                max_children: usize::MAX,
            });
        }
        Ok(())
    }
}

/// Turn a flat, document-order list of entries into a nested bullet list: each entry's deeper-level
/// followers become its sub-list.
fn nest(entries: &[Entry]) -> Vec<Vec<Block>> {
    crate::with_stack(|| nest_nested(entries))
}

fn nest_nested(entries: &[Entry]) -> Vec<Vec<Block>> {
    let mut items = Vec::new();
    let mut rest = entries;
    while let Some((first, tail)) = rest.split_first() {
        let child_count = tail
            .iter()
            .take(first.max_children)
            .take_while(|entry| entry.level > first.level)
            .count();
        let (children, after) = tail.split_at(child_count);
        if first.unlisted {
            rest = after;
            continue;
        }
        let mut blocks = vec![Block::Plain(first.content.clone())];
        let children = nest(children);
        if !children.is_empty() {
            blocks.push(Block::BulletList(children));
        }
        items.push(blocks);
        rest = after;
    }
    items
}

/// The inlines for one contents entry. A numbered entry leads with a `toc-section-number` span and a
/// space. When the heading carries an id, the entry is a link targeting it and, with `anchors`, the
/// link also carries its own id (the heading id prefixed with `toc-`) so it can be linked back to.
/// When the heading has no id there is nothing to target, so the entry is plain text.
fn toc_entry(
    id: &str,
    inlines: &[Inline],
    numbered: bool,
    number: Option<&str>,
    anchors: bool,
) -> Vec<Inline> {
    let mut content = Vec::new();
    if let Some(number) = number.filter(|_| numbered) {
        content.push(Inline::Span(
            Box::new(section_number_attr("toc-section-number")),
            vec![Inline::Str(number.into())],
        ));
        content.push(Inline::Space);
    }
    content.extend(clean_toc_inlines(inlines));
    if id.is_empty() {
        return content;
    }
    let link_attr = Attr {
        id: if anchors {
            format!("toc-{id}").into()
        } else {
            Text::default()
        },
        classes: Vec::new(),
        attributes: Vec::new(),
    };
    vec![Inline::Link(
        Box::new(link_attr),
        content,
        Box::new(Target {
            url: format!("#{id}").into(),
            title: Text::default(),
        }),
    )]
}

/// Strip a heading's inlines for use in a contents entry: drop footnotes and replace each link with
/// its own content (an anchor cannot nest inside the entry's anchor), recursing through styled spans.
fn clean_toc_inlines(inlines: &[Inline]) -> Vec<Inline> {
    crate::with_stack(|| clean_toc_inlines_nested(inlines))
}

fn clean_toc_inlines_nested(inlines: &[Inline]) -> Vec<Inline> {
    let mut out = Vec::new();
    for inline in inlines {
        match inline {
            Inline::Note(_) => {}
            Inline::Link(_, inner, _) => out.extend(clean_toc_inlines(inner)),
            Inline::Emph(inner) => out.push(Inline::Emph(clean_toc_inlines(inner))),
            Inline::Underline(inner) => out.push(Inline::Underline(clean_toc_inlines(inner))),
            Inline::Strong(inner) => out.push(Inline::Strong(clean_toc_inlines(inner))),
            Inline::Strikeout(inner) => out.push(Inline::Strikeout(clean_toc_inlines(inner))),
            Inline::Superscript(inner) => out.push(Inline::Superscript(clean_toc_inlines(inner))),
            Inline::Subscript(inner) => out.push(Inline::Subscript(clean_toc_inlines(inner))),
            Inline::SmallCaps(inner) => out.push(Inline::SmallCaps(clean_toc_inlines(inner))),
            Inline::Quoted(quote, inner) => {
                out.push(Inline::Quoted(quote.clone(), clean_toc_inlines(inner)));
            }
            Inline::Cite(citations, inner) => {
                out.push(Inline::Cite(citations.clone(), clean_toc_inlines(inner)));
            }
            Inline::Span(attr, inner) => {
                out.push(Inline::Span(attr.clone(), clean_toc_inlines(inner)));
            }
            other => out.push(other.clone()),
        }
    }
    out
}

/// The leading class of a division that serves as its opening heading's section.
pub const SECTION_CLASS: &str = "section";

/// Turn each division that opens with a heading into that heading's section before
/// sectioned output is rendered. Divisions are reached from the top level through divisions only. A
/// division qualifies when every later heading in it is deeper, it is not a slide column, and its
/// identifier does not conflict with the heading's. The section's attributes lead with
/// [`SECTION_CLASS`], take the heading's identifier (or the division's), put the heading's classes
/// before the division's, and list the division's other key/value pairs before the heading's. The
/// heading keeps everything except its identifier.
#[must_use]
pub fn merge_heading_divs(blocks: &[Block]) -> std::borrow::Cow<'_, [Block]> {
    if blocks.iter().any(has_heading_div) {
        std::borrow::Cow::Owned(blocks.iter().map(merge_heading_div).collect())
    } else {
        std::borrow::Cow::Borrowed(blocks)
    }
}

/// Wrap each heading and the blocks of its section in a section division.
/// The headings are those reached from the top level through divisions, and a section runs up to
/// the next heading that opens a section at its level or above. The division's classes are
/// [`SECTION_CLASS`] then the heading's, and it carries the heading's identifier and key/value
/// pairs. The heading keeps all but its identifier. A division that already is its heading's
/// section (see [`merges_into_section`]) has only the blocks after its heading wrapped. Run after
/// [`merge_heading_divs`].
#[must_use]
pub fn wrap_sections(blocks: Vec<Block>) -> Vec<Block> {
    let ends = section_ends(&blocks);
    let stop = blocks.len();
    wrap_section_range(&mut blocks.into_iter().enumerate().peekable(), &ends, stop)
}

/// For each block, the index of the first later block opening a section at the level of the
/// heading it is, or above; the length for a block that is no heading or whose section runs on.
fn section_ends(blocks: &[Block]) -> Vec<usize> {
    let mut ends = vec![blocks.len(); blocks.len()];
    let mut open: Vec<(usize, i64)> = Vec::new();
    for (index, block) in blocks.iter().enumerate() {
        let Some(level) = opening_heading_level(block) else {
            continue;
        };
        while let Some(&(start, open_level)) = open.last()
            && open_level >= level
        {
            if let Some(end) = ends.get_mut(start) {
                *end = index;
            }
            open.pop();
        }
        if matches!(block, Block::Header(..)) {
            open.push((index, level));
        }
    }
    ends
}

/// Blocks numbered by their position in the sequence [`wrap_sections`] takes.
type NumberedBlocks = std::iter::Peekable<std::iter::Enumerate<std::vec::IntoIter<Block>>>;

/// [`wrap_sections`] over the blocks before position `stop`, a range no section in `ends` runs past.
fn wrap_section_range(blocks: &mut NumberedBlocks, ends: &[usize], stop: usize) -> Vec<Block> {
    crate::with_stack(|| {
        let mut out = Vec::new();
        while let Some((index, mut block)) = blocks.next_if(|(index, _)| *index < stop) {
            match &mut block {
                Block::Header(level, attr, inlines) => {
                    let end = ends.get(index).map_or(stop, |end| (*end).min(stop));
                    let section = Attr {
                        id: std::mem::take(&mut attr.id),
                        classes: std::iter::once(Text::from(SECTION_CLASS))
                            .chain(attr.classes.iter().cloned())
                            .collect(),
                        attributes: attr.attributes.clone(),
                    };
                    let heading =
                        Block::Header(*level, std::mem::take(attr), std::mem::take(inlines));
                    let mut children = vec![heading];
                    children.extend(wrap_section_range(blocks, ends, end));
                    out.push(Block::Div(Box::new(section), children));
                }
                Block::Div(attr, children) => {
                    let children = std::mem::take(children);
                    let wrapped = if merges_into_section(attr, &children) {
                        let mut children = children.into_iter();
                        let mut wrapped: Vec<Block> = children.next().into_iter().collect();
                        wrapped.extend(wrap_sections(children.collect()));
                        wrapped
                    } else {
                        wrap_sections(children)
                    };
                    out.push(Block::Div(std::mem::take(attr), wrapped));
                }
                _ => out.push(block),
            }
        }
        out
    })
}

/// Whether [`merge_heading_divs`] turns this division into its opening heading's section. The answer
/// is the same for the merged division it leaves.
#[must_use]
pub fn merges_into_section(attr: &Attr, blocks: &[Block]) -> bool {
    merged_heading(attr, blocks).is_some()
}

/// The opening heading of a section division, as [`merge_heading_divs`] leaves it.
#[must_use]
pub fn section_heading<'a>(
    attr: &Attr,
    blocks: &'a [Block],
) -> Option<(i64, &'a Attr, &'a [Inline])> {
    match blocks.first() {
        Some(Block::Header(level, heading, inlines))
            if attr
                .classes
                .first()
                .is_some_and(|class| class == SECTION_CLASS) =>
        {
            Some((*level, heading, inlines))
        }
        _ => None,
    }
}

/// A block that opens a section: a header, or a section division led by its header.
#[derive(Debug, Clone, Copy)]
pub struct SectionOpening<'a> {
    /// The header's level.
    pub level: i64,
    /// The header's own attributes.
    pub heading: &'a Attr,
    /// The section's attributes: the header's own, or the division's.
    pub section: &'a Attr,
    /// The header's text.
    pub title: &'a [Inline],
    /// A division's blocks after its header; `None` for a bare header, whose body follows it.
    pub body: Option<&'a [Block]>,
}

/// The section a block opens, if it opens one. A section division whose heading would not head its
/// section (see [`merges_into_section`]) opens none.
#[must_use]
pub fn section_opening(block: &Block) -> Option<SectionOpening<'_>> {
    match block {
        Block::Header(level, heading, title) => Some(SectionOpening {
            level: *level,
            heading,
            section: heading,
            title,
            body: None,
        }),
        Block::Div(section, children) => division_opening(section, children),
        _ => None,
    }
}

/// The section a division with attributes `section` and blocks `children` opens, as
/// [`section_opening`] finds it for that division.
#[must_use]
pub fn division_opening<'a>(
    section: &'a Attr,
    children: &'a [Block],
) -> Option<SectionOpening<'a>> {
    if !merges_into_section(section, children) {
        return None;
    }
    section_heading(section, children).map(|(level, heading, title)| SectionOpening {
        level,
        heading,
        section,
        title,
        body: Some(children.get(1..).unwrap_or_default()),
    })
}

/// The classes of `attr` without the [`SECTION_CLASS`] marker.
pub fn without_section_class(attr: &Attr) -> impl Iterator<Item = &Text> {
    attr.classes
        .iter()
        .filter(|class| class.as_str() != SECTION_CLASS)
}

fn has_heading_div(block: &Block) -> bool {
    crate::with_stack(|| match block {
        Block::Div(attr, inner) => {
            merged_heading(attr, inner).is_some() || inner.iter().any(has_heading_div)
        }
        _ => false,
    })
}

fn merge_heading_div(block: &Block) -> Block {
    crate::with_stack(|| {
        let Block::Div(attr, inner) = block else {
            return block.clone();
        };
        let mut inner = merge_heading_divs(inner).into_owned();
        let Some(section) = merged_section_attr(attr, &inner) else {
            return Block::Div(attr.clone(), inner);
        };
        if let Some(Block::Header(_, heading, _)) = inner.first_mut() {
            heading.id = Text::default();
        }
        Block::Div(Box::new(section), inner)
    })
}

/// The opening heading's attributes when the division qualifies to become its section.
fn merged_heading<'a>(attr: &Attr, blocks: &'a [Block]) -> Option<&'a Attr> {
    let Some(Block::Header(_, heading, _)) = blocks.first() else {
        return None;
    };
    let column = attr
        .classes
        .iter()
        .any(|class| class == "column" || class == "columns");
    let conflict = !attr.id.is_empty() && !heading.id.is_empty() && attr.id != heading.id;
    (!column && !conflict && holds_one_section(blocks)).then_some(&**heading)
}

/// Whether `blocks` open with a heading (looking through divisions) and hold no later heading at its
/// level or above.
fn holds_one_section(blocks: &[Block]) -> bool {
    let Some((first, rest)) = blocks.split_first() else {
        return false;
    };
    let Some(level) = opening_heading_level(first) else {
        return false;
    };
    !rest
        .iter()
        .any(|block| opening_heading_level(block).is_some_and(|inner| inner <= level))
}

/// The level of the heading a block opens with: the block itself, or the first block of a division,
/// looking through nested divisions.
#[must_use]
pub fn opening_heading_level(block: &Block) -> Option<i64> {
    let mut current = block;
    loop {
        match current {
            Block::Header(level, ..) => return Some(*level),
            Block::Div(_, children) => current = children.first()?,
            _ => return None,
        }
    }
}

fn merged_section_attr(attr: &Attr, blocks: &[Block]) -> Option<Attr> {
    let heading = merged_heading(attr, blocks)?;
    let mut classes = vec![Text::from(SECTION_CLASS)];
    for class in heading.classes.iter().chain(&attr.classes) {
        if !classes.contains(class) {
            classes.push(class.clone());
        }
    }
    let mut attributes: Vec<_> = attr
        .attributes
        .iter()
        .filter(|(key, _)| {
            !heading
                .attributes
                .iter()
                .any(|(existing, _)| existing == key)
        })
        .cloned()
        .collect();
    attributes.extend(heading.attributes.iter().cloned());
    Some(Attr {
        id: if heading.id.is_empty() {
            attr.id.clone()
        } else {
            heading.id.clone()
        },
        classes,
        attributes,
    })
}

fn section_number_attr(class: &str) -> Attr {
    Attr {
        id: Text::default(),
        classes: vec![class.into()],
        attributes: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carta_ast::Inline;

    fn build_toc(blocks: &[Block], depth: usize, numbered: bool, anchors: bool) -> Option<Block> {
        super::build_toc(blocks, depth, numbered, anchors, &[]).unwrap()
    }

    fn header(level: i64, classes: &[&str], text: &str) -> Block {
        Block::Header(
            level,
            Box::new(Attr {
                id: text.to_lowercase().replace(' ', "-").into(),
                classes: classes.iter().map(|class| (*class).into()).collect(),
                attributes: Vec::new(),
            }),
            vec![Inline::Str(text.into())],
        )
    }

    #[test]
    fn division_opening_a_shallower_heading_keeps_a_section_division_unmerged() {
        let division = |blocks: Vec<Block>| Block::Div(Box::default(), blocks);
        let paragraph = Block::Para(vec![Inline::Str("x".into())]);
        let blocks = |rest: Block| vec![header(2, &[], "A"), rest];
        let attr = Attr::default();
        assert!(!merges_into_section(
            &attr,
            &blocks(division(vec![division(vec![header(2, &[], "B")])]))
        ));
        assert!(merges_into_section(
            &attr,
            &blocks(division(vec![header(3, &[], "B"), header(1, &[], "C")]))
        ));
        assert!(merges_into_section(
            &attr,
            &blocks(division(vec![paragraph, header(1, &[], "C")]))
        ));
    }

    #[test]
    fn title_lifts_from_the_opening_section_division_only() {
        let section = |id: &str, blocks: Vec<Block>| {
            Block::Div(
                Box::new(Attr {
                    id: id.into(),
                    classes: vec!["section".into()],
                    attributes: Vec::new(),
                }),
                blocks,
            )
        };
        let mut document = Document {
            blocks: vec![
                header(1, &[], "Top"),
                section("a", vec![header(1, &[], "A"), header(1, &[], "B")]),
                section("c", vec![header(1, &[], "C")]),
            ],
            ..Document::default()
        };
        shift_heading_levels(&mut document, -1);
        assert_eq!(
            document.meta.get("title"),
            Some(&MetaValue::MetaInlines(vec![Inline::Str("B".into())]))
        );
        assert_eq!(
            document.blocks,
            [
                section("a", Vec::new()),
                section("c", vec![Block::Para(vec![Inline::Str("C".into())])]),
            ]
        );
    }

    fn number_of(block: &Block) -> Option<String> {
        if let Block::Header(_, attr, _) = block {
            attr.attributes
                .iter()
                .find(|(key, _)| key == "number")
                .map(|(_, value)| value.to_string())
        } else {
            None
        }
    }

    fn number_at(blocks: &[Block], index: usize) -> Option<String> {
        blocks.get(index).and_then(number_of)
    }

    #[test]
    fn numbers_increment_and_reset_by_level() {
        let mut blocks = vec![
            header(1, &[], "One"),
            header(2, &[], "One A"),
            header(2, &[], "One B"),
            header(3, &[], "Deep"),
            header(1, &[], "Two"),
        ];
        number_sections(&mut blocks, &[]).unwrap();
        let numbers: Vec<_> = blocks.iter().map(number_of).collect();
        assert_eq!(
            numbers,
            vec![
                Some("1".to_owned()),
                Some("1.1".to_owned()),
                Some("1.2".to_owned()),
                Some("1.2.1".to_owned()),
                Some("2".to_owned()),
            ]
        );
    }

    #[test]
    fn document_opening_at_level_two_numbers_from_one() {
        let mut blocks = vec![header(2, &[], "Start"), header(3, &[], "Child")];
        number_sections(&mut blocks, &[]).unwrap();
        assert_eq!(number_at(&blocks, 0), Some("1".to_owned()));
        assert_eq!(number_at(&blocks, 1), Some("1.1".to_owned()));
    }

    #[test]
    fn offset_starts_each_level_until_a_shallower_heading_resets_it() {
        let numbers = |levels: &[i64], offset: &[i64]| {
            let mut blocks: Vec<_> = levels
                .iter()
                .enumerate()
                .map(|(index, level)| header(*level, &[], &index.to_string()))
                .collect();
            number_sections(&mut blocks, offset).unwrap();
            blocks.iter().filter_map(number_of).collect::<Vec<_>>()
        };
        assert_eq!(
            numbers(&[2, 3, 1, 2], &[1, 4]),
            ["1.5", "1.5.1", "2", "2.1"]
        );
        // A nonzero offset at any level, even one no heading reaches, numbers from level 1.
        assert_eq!(numbers(&[2, 3, 2], &[0, 0, 0, 1]), ["0.1", "0.1.1", "0.2"]);
        assert_eq!(numbers(&[2, 3, 2], &[0, 0]), ["1", "1.1", "2"]);
        assert_eq!(numbers(&[1, 1], &[-2]), ["-1", "0"]);
        assert_eq!(
            numbers(&[1, 1], &[i64::MAX]),
            [i64::MIN.to_string(), (i64::MIN + 1).to_string()]
        );
    }

    #[test]
    fn skipped_level_reads_as_zero() {
        let mut blocks = vec![header(1, &[], "One"), header(3, &[], "Jump")];
        number_sections(&mut blocks, &[]).unwrap();
        assert_eq!(number_at(&blocks, 1), Some("1.0.1".to_owned()));
    }

    fn numbers_of_levels(levels: &[i64]) -> Result<Vec<String>> {
        let mut blocks: Vec<_> = levels
            .iter()
            .enumerate()
            .map(|(index, level)| header(*level, &[], &index.to_string()))
            .collect();
        number_sections(&mut blocks, &[])?;
        Ok(blocks.iter().filter_map(number_of).collect())
    }

    #[test]
    fn every_level_keeps_its_own_counter_past_six_and_below_one() {
        assert_eq!(
            numbers_of_levels(&[1, 7, 9, 2, 8]).unwrap(),
            [
                "1",
                "1.0.0.0.0.0.1",
                "1.0.0.0.0.0.1.0.1",
                "1.1",
                "1.1.0.0.0.0.0.1"
            ]
        );
        assert_eq!(
            numbers_of_levels(&[7, 7, 6, 7]).unwrap(),
            ["0.1", "0.2", "1", "1.1"]
        );
        assert_eq!(
            numbers_of_levels(&[2, 0, 3]).unwrap(),
            ["0.0.1", "1", "1.0.0.1"]
        );
    }

    #[test]
    fn numbers_out_of_proportion_to_the_document_are_refused() {
        assert!(matches!(
            numbers_of_levels(&[1, 1_000_000_000]),
            Err(Error::OutputTooLarge)
        ));
        assert!(matches!(
            numbers_of_levels(&[i64::MIN, i64::MAX]),
            Err(Error::OutputTooLarge)
        ));
        assert!(matches!(
            super::build_toc(
                &[header(i64::MIN, &[], "a"), header(1, &[], "b")],
                3,
                true,
                true,
                &[]
            ),
            Err(Error::OutputTooLarge)
        ));
    }

    #[test]
    fn deep_heading_before_its_base_level_reads_with_zero_ancestors() {
        let mut blocks = vec![
            header(2, &[], "Deep"),
            header(3, &[], "Deeper"),
            header(1, &[], "Top"),
        ];
        number_sections(&mut blocks, &[]).unwrap();
        assert_eq!(number_at(&blocks, 0), Some("0.1".to_owned()));
        assert_eq!(number_at(&blocks, 1), Some("0.1.1".to_owned()));
        assert_eq!(number_at(&blocks, 2), Some("1".to_owned()));
    }

    #[test]
    fn shallowest_level_anchors_numbering_even_when_levels_only_deepen() {
        let mut blocks = vec![header(6, &[], "Six"), header(5, &[], "Five")];
        number_sections(&mut blocks, &[]).unwrap();
        assert_eq!(number_at(&blocks, 0), Some("0.1".to_owned()));
        assert_eq!(number_at(&blocks, 1), Some("1".to_owned()));
    }

    #[test]
    fn unnumbered_heading_keeps_counter() {
        let mut blocks = vec![
            header(1, &[], "One"),
            header(2, &["unnumbered"], "Hidden"),
            header(2, &[], "Listed"),
        ];
        number_sections(&mut blocks, &[]).unwrap();
        assert_eq!(number_at(&blocks, 1), None);
        assert_eq!(number_at(&blocks, 2), Some("1.1".to_owned()));
    }

    #[test]
    fn numbered_heading_leads_with_a_span() {
        let mut blocks = vec![header(1, &[], "One")];
        number_sections(&mut blocks, &[]).unwrap();
        let Some(Block::Header(_, _, inlines)) = blocks.first() else {
            panic!("expected a header");
        };
        assert!(matches!(
            inlines.first(),
            Some(Inline::Span(attr, _)) if attr.classes == ["header-section-number"]
        ));
        assert!(matches!(inlines.get(1), Some(Inline::Space)));
    }

    #[test]
    fn explicit_number_is_kept_and_still_advances_the_counter() {
        let explicit = Block::Header(
            2,
            Box::new(Attr {
                id: "c".into(),
                classes: Vec::new(),
                attributes: vec![("number".into(), "7.3".into())],
            }),
            vec![Inline::Str("C".into())],
        );
        let mut blocks = vec![
            header(1, &[], "A"),
            header(2, &[], "B"),
            explicit,
            header(2, &[], "D"),
        ];
        number_sections(&mut blocks, &[]).unwrap();
        assert_eq!(number_at(&blocks, 2), Some("7.3".to_owned()));
        assert_eq!(number_at(&blocks, 3), Some("1.3".to_owned()));
        let Some(Block::Header(_, attr, inlines)) = blocks.get(2) else {
            panic!("expected a header");
        };
        assert_eq!(
            attr.attributes
                .iter()
                .filter(|(key, _)| key == "number")
                .count(),
            1
        );
        assert!(matches!(
            inlines.first(),
            Some(Inline::Span(_, span)) if span == &vec![Inline::Str("7.3".into())]
        ));
    }

    #[test]
    fn toc_omits_headings_beyond_depth() {
        let blocks = vec![
            header(1, &[], "One"),
            header(2, &[], "Two"),
            header(3, &[], "Three"),
        ];
        let Some(Block::BulletList(items)) = &build_toc(&blocks, 2, false, true) else {
            panic!("expected a contents list");
        };
        assert_eq!(items.len(), 1);
        let Some(Block::BulletList(children)) = items.first().and_then(|item| item.get(1)) else {
            panic!("expected a nested list");
        };
        assert_eq!(children.len(), 1);
        let Some(child) = children.first() else {
            panic!("expected a child item");
        };
        assert!(child.get(1).is_none());
    }

    #[test]
    fn empty_document_has_no_toc() {
        assert!(
            build_toc(
                &[Block::Para(vec![Inline::Str("hi".into())])],
                3,
                false,
                true
            )
            .is_none()
        );
    }

    #[test]
    fn toc_omits_unlisted_sections_without_hiding_later_divisions() {
        let urls = |blocks: &[Block], numbered| {
            let mut toc: Vec<_> = build_toc(blocks, 6, numbered, true).into_iter().collect();
            let mut urls = Vec::new();
            walk::for_each_link_target(&mut toc, &mut |target| urls.push(target.url.to_string()));
            urls
        };
        let blocks = vec![
            header(1, &["unlisted"], "Hidden"),
            header(2, &[], "Child"),
            header(1, &[], "Visible"),
        ];
        assert_eq!(urls(&blocks, false), ["#visible"]);
        assert_eq!(urls(&blocks, true), ["#hidden", "#child", "#visible"]);
        let blocks = vec![
            Block::Div(Box::default(), blocks.into_iter().take(2).collect()),
            header(2, &[], "Outside"),
            header(1, &[], "Visible"),
        ];
        assert_eq!(urls(&blocks, false), ["#outside", "#visible"]);
        let mut explicit = header(1, &["unnumbered", "unlisted"], "Explicit");
        if let Block::Header(_, attr, _) = &mut explicit {
            attr.attributes.push(("number".into(), "9".into()));
        }
        assert_eq!(urls(&[explicit], true), ["#explicit"]);
        assert!(
            build_toc(
                &[header(1, &["unnumbered", "unlisted"], "Hidden")],
                6,
                true,
                true
            )
            .is_none()
        );
        assert_eq!(
            build_toc(
                &[header(1, &[], "Parent"), header(2, &["unlisted"], "Hidden")],
                6,
                false,
                true
            ),
            build_toc(&[header(1, &[], "Parent")], 6, false, true)
        );
    }

    #[test]
    fn toc_entry_links_to_heading() {
        let blocks = vec![header(1, &[], "One")];
        let Some(Block::BulletList(items)) = &build_toc(&blocks, 3, true, true) else {
            panic!("expected a contents list");
        };
        let Some(Block::Plain(inlines)) = items.first().and_then(|item| item.first()) else {
            panic!("expected a plain item");
        };
        let Some(Inline::Link(attr, content, target)) = inlines.first() else {
            panic!("expected a link");
        };
        assert_eq!(attr.id, "toc-one");
        assert_eq!(target.url, "#one");
        assert!(matches!(
            content.first(),
            Some(Inline::Span(span_attr, _)) if span_attr.classes == ["toc-section-number"]
        ));
    }

    #[test]
    fn toc_entry_of_an_unnamed_opening_heading_targets_its_division() {
        let unnamed = Block::Header(1, Box::default(), vec![Inline::Str("One".into())]);
        let division = Block::Div(
            Box::new(Attr {
                id: "part".into(),
                classes: vec![SECTION_CLASS.into()],
                attributes: Vec::new(),
            }),
            vec![unnamed],
        );
        let Some(Block::BulletList(items)) = &build_toc(&[division], 3, false, true) else {
            panic!("expected a contents list");
        };
        let Some(Block::Plain(inlines)) = items.first().and_then(|item| item.first()) else {
            panic!("expected a plain item");
        };
        assert!(matches!(
            inlines.first(),
            Some(Inline::Link(attr, _, target)) if attr.id == "toc-part" && target.url == "#part"
        ));
    }

    #[test]
    fn toc_leaves_out_a_division_holding_two_sections_but_counts_its_headings() {
        let heading = |id: &str| {
            Block::Header(
                1,
                Box::new(Attr {
                    id: id.into(),
                    ..Attr::default()
                }),
                vec![Inline::Str(id.into())],
            )
        };
        let group = Block::Div(Box::default(), vec![heading("x"), heading("y")]);
        let blocks = [heading("a"), group, heading("z")];
        let Some(Block::BulletList(items)) = &build_toc(&blocks, 3, true, false) else {
            panic!("expected a contents list");
        };
        let numbers: Vec<_> = items
            .iter()
            .filter_map(|item| match item.first() {
                Some(Block::Plain(inlines)) => match inlines.first() {
                    Some(Inline::Link(_, content, _)) => match content.first() {
                        Some(Inline::Span(_, number)) => number.first().cloned(),
                        _ => None,
                    },
                    _ => None,
                },
                _ => None,
            })
            .collect();
        assert_eq!(numbers, [Inline::Str("1".into()), Inline::Str("4".into())]);
    }

    #[test]
    fn toc_drops_notes_and_unwraps_links() {
        let heading = Block::Header(
            1,
            Box::new(Attr {
                id: "h".into(),
                ..Attr::default()
            }),
            vec![
                Inline::Link(
                    Box::default(),
                    vec![Inline::Str("text".into())],
                    Box::new(Target {
                        url: "x".into(),
                        title: Text::default(),
                    }),
                ),
                Inline::Note(vec![Block::Para(vec![Inline::Str("note".into())])]),
            ],
        );
        let Some(Block::BulletList(items)) = &build_toc(&[heading], 3, false, true) else {
            panic!("expected a contents list");
        };
        let Some(Block::Plain(inlines)) = items.first().and_then(|item| item.first()) else {
            panic!("expected a plain item");
        };
        let Some(Inline::Link(_, content, _)) = inlines.first() else {
            panic!("expected a link");
        };
        assert_eq!(content, &vec![Inline::Str("text".into())]);
    }

    #[test]
    fn toc_without_anchors_omits_entry_ids() {
        let blocks = vec![header(1, &[], "One")];
        let Some(Block::BulletList(items)) = &build_toc(&blocks, 3, false, false) else {
            panic!("expected a contents list");
        };
        let Some(Block::Plain(inlines)) = items.first().and_then(|item| item.first()) else {
            panic!("expected a plain item");
        };
        let Some(Inline::Link(attr, _, target)) = inlines.first() else {
            panic!("expected a link");
        };
        assert!(attr.id.is_empty());
        assert_eq!(target.url, "#one");
    }

    #[test]
    fn toc_entry_without_an_id_is_plain_text() {
        let heading = Block::Header(1, Box::default(), vec![Inline::Str("Untitled".into())]);
        let Some(Block::BulletList(items)) = &build_toc(&[heading], 3, false, true) else {
            panic!("expected a contents list");
        };
        let Some(Block::Plain(inlines)) = items.first().and_then(|item| item.first()) else {
            panic!("expected a plain item");
        };
        assert_eq!(inlines, &vec![Inline::Str("Untitled".into())]);
    }

    /// The section tree of `blocks` as (identifier, children) pairs, headings as `#id`.
    fn outline(blocks: &[Block]) -> Vec<String> {
        blocks
            .iter()
            .map(|block| match block {
                Block::Div(attr, children) => {
                    format!("{}[{}]", attr.id, outline(children).join(" "))
                }
                Block::Header(level, attr, _) => format!("h{level}{}", attr.id),
                _ => "p".to_owned(),
            })
            .collect()
    }

    #[test]
    fn wrap_sections_ends_a_section_at_a_division_opening_with_a_shallower_heading() {
        let division = |blocks: Vec<Block>| Block::Div(Box::default(), blocks);
        let paragraph = Block::Para(Vec::new());
        let blocks = vec![
            header(1, &[], "a"),
            header(3, &[], "c"),
            paragraph.clone(),
            division(vec![division(vec![header(1, &[], "b")])]),
            division(vec![paragraph, header(1, &[], "d")]),
        ];
        assert_eq!(
            outline(&wrap_sections(merge_heading_divs(&blocks).into_owned())),
            ["a[h1 c[h3 p]]", "[b[h1]]", "[p d[h1]]"]
        );
    }

    #[test]
    fn wrap_sections_keeps_a_merged_division_as_its_heading_section() {
        let section = Block::Div(
            Box::new(Attr {
                id: "s".into(),
                classes: vec![SECTION_CLASS.into(), "x".into()],
                attributes: Vec::new(),
            }),
            vec![
                Block::Header(2, Box::default(), Vec::new()),
                header(3, &["y"], "t"),
            ],
        );
        let wrapped = wrap_sections(vec![section]);
        assert_eq!(outline(&wrapped), ["s[h2 t[h3]]"]);
        let Some(Block::Div(_, children)) = wrapped.first() else {
            panic!("expected the section");
        };
        let Some(Block::Div(attr, _)) = children.get(1) else {
            panic!("expected the nested section");
        };
        assert_eq!(attr.classes, vec![Text::from(SECTION_CLASS), "y".into()]);
    }
}
