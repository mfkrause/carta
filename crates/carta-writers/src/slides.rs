//! Split document blocks into presentation slides and sections.

use carta_ast::{Attr, Block, Inline};
use carta_core::sections::{opening_heading_level, section_opening};

/// The deepest header level, used as the slide level when no header introduces content.
pub(crate) const MAX_LEVEL: i64 = 6;

/// One unit of a segmented presentation.
pub(crate) enum Slide<'a> {
    /// A header shallower than the slide level: a sectioning marker.
    Section {
        level: i64,
        attr: &'a Attr,
        /// The section's attributes: the header's own, or those of the division it opens.
        section: &'a Attr,
        title: &'a [Inline],
        /// The blocks a section division holds before its first slide, shown with the title. A
        /// bare header's section has none.
        body: &'a [Block],
    },
    /// A frame: an optional title header at the slide level, then the contiguous block run that
    /// belongs to it. The body may contain headers deeper than the slide level.
    Frame {
        title: Option<FrameTitle<'a>>,
        body: &'a [Block],
    },
    /// A division that opens with a header at or above the slide level without becoming that
    /// header's section. It stays a container around the slides its blocks segment into.
    Division {
        attr: &'a Attr,
        /// The level of the header the division opens with.
        level: i64,
        slides: Vec<Slide<'a>>,
    },
}

/// The title header of a frame. Its header level always equals the slide level passed to
/// [`segment`], so it is not repeated here.
pub(crate) struct FrameTitle<'a> {
    pub(crate) attr: &'a Attr,
    /// The frame's attributes: the header's own, or those of the division it opens.
    pub(crate) section: &'a Attr,
    pub(crate) inlines: &'a [Inline],
}

/// The slide level for a block sequence: the shallowest level of any header immediately followed by
/// a block that is neither a header nor a horizontal rule, searching divisions too. When no header
/// introduces content, the level is the deepest header level.
#[must_use]
pub(crate) fn slide_level(blocks: &[Block]) -> i64 {
    fn shallowest(blocks: &[Block], mut least: i64) -> i64 {
        let mut nested = least;
        let mut rest = blocks;
        while let Some((first, tail)) = rest.split_first() {
            rest = tail;
            match (first, tail.first()) {
                (Block::Header(level, ..), Some(next))
                    if *level < least
                        && !matches!(next, Block::Header(..) | Block::HorizontalRule) =>
                {
                    least = *level;
                    rest = tail.get(1..).unwrap_or_default();
                }
                (Block::Div(_, inner), _) => nested = nested.min(shallowest(inner, least)),
                _ => {}
            }
        }
        least.min(nested)
    }
    carta_core::with_stack(|| shallowest(blocks, MAX_LEVEL))
}

/// Partition a presentation's blocks into slide units against `level`.
#[must_use]
pub(crate) fn segment(blocks: &[Block], level: i64) -> Vec<Slide<'_>> {
    carta_core::with_stack(|| segment_run(blocks, level, true))
}

/// Partition one block run. Horizontal rules separate frames only in the document's own top-level
/// run (`top`); inside a division they are ordinary content.
fn segment_run(blocks: &[Block], level: i64, top: bool) -> Vec<Slide<'_>> {
    let mut slides = Vec::new();
    let mut index = 0;
    while let Some(block) = blocks.get(index) {
        if let (Block::Div(attr, inner), Some(opening)) = (block, division_level(block, level)) {
            // A deck opening on a division whose heading sits in a further division starts empty.
            if top && index == 0 && matches!(inner.first(), Some(Block::Div(..))) {
                slides.push(Slide::Frame {
                    title: None,
                    body: &[],
                });
            }
            slides.push(Slide::Division {
                attr,
                level: opening,
                slides: carta_core::with_stack(|| segment_run(inner, level, false)),
            });
            index += 1;
            continue;
        }
        match section_opening(block) {
            Some(open) if open.level < level => {
                let body = open.body.unwrap_or_default();
                let (lead, rest) = body
                    .split_at_checked(frame_end(body, 0, level, false))
                    .unwrap_or((body, &[]));
                slides.push(Slide::Section {
                    level: open.level,
                    attr: open.heading,
                    section: open.section,
                    title: open.title,
                    body: lead,
                });
                slides.extend(carta_core::with_stack(|| segment_run(rest, level, false)));
                index += 1;
            }
            Some(open) if open.level == level => {
                let title = Some(FrameTitle {
                    attr: open.heading,
                    section: open.section,
                    inlines: open.title,
                });
                let (body, next) = if let Some(body) = open.body {
                    (body, index + 1)
                } else {
                    let end = frame_end(blocks, index + 1, level, top);
                    (blocks.get(index + 1..end).unwrap_or(&[]), end)
                };
                slides.push(Slide::Frame { title, body });
                index = next;
            }
            // A rule before a bare frame title only separates; the title opens the frame.
            _ if top
                && matches!(block, Block::HorizontalRule)
                && matches!(blocks.get(index + 1), Some(Block::Header(next, ..)) if *next == level) =>
            {
                index += 1;
            }
            _ => {
                // Any other top-level rule opens a frame of its own, which stays empty when nothing follows.
                let start = index + usize::from(top && matches!(block, Block::HorizontalRule));
                let end = frame_end(blocks, start, level, top);
                slides.push(Slide::Frame {
                    title: None,
                    body: blocks.get(start..end).unwrap_or(&[]),
                });
                index = end;
            }
        }
    }
    slides
}

/// The end (exclusive) of a frame body starting at `start`: the first section opening at or above
/// the slide level, slide-holding division, or (in the top-level run) horizontal rule.
fn frame_end(blocks: &[Block], start: usize, level: i64, top: bool) -> usize {
    let mut index = start;
    while let Some(block) = blocks.get(index) {
        if (top && matches!(block, Block::HorizontalRule))
            || section_opening(block).is_some_and(|open| open.level <= level)
            || division_level(block, level).is_some()
        {
            break;
        }
        index += 1;
    }
    index
}

/// The opening header level of a division that holds slides: one that opens, through any nested
/// divisions, with a header at or above the slide level yet is no section of its own. Column
/// layouts never qualify.
fn division_level(block: &Block, level: i64) -> Option<i64> {
    let Block::Div(attr, _) = block else {
        return None;
    };
    let column = attr
        .classes
        .iter()
        .any(|class| class == "column" || class == "columns");
    if column || section_opening(block).is_some() {
        return None;
    }
    opening_heading_level(block).filter(|opening| *opening <= level)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(level: i64, id: &str) -> Block {
        Block::Header(
            level,
            Box::new(Attr {
                id: id.to_owned().into(),
                ..Attr::default()
            }),
            vec![Inline::Str(id.to_owned().into())],
        )
    }

    fn para(text: &str) -> Block {
        Block::Para(vec![Inline::Str(text.to_owned().into())])
    }

    #[test]
    fn slide_level_defaults_to_max_without_content() {
        assert_eq!(slide_level(&[header(1, "a"), header(2, "b")]), MAX_LEVEL);
    }

    #[test]
    fn slide_level_is_shallowest_content_bearing_header() {
        let blocks = vec![
            header(1, "a"),
            header(2, "b"),
            para("y"),
            header(3, "c"),
            para("z"),
        ];
        assert_eq!(slide_level(&blocks), 2);
    }

    #[test]
    fn slide_level_drops_to_one_for_content_under_top_header() {
        let blocks = vec![header(1, "a"), para("x"), header(2, "b"), para("y")];
        assert_eq!(slide_level(&blocks), 1);
    }

    #[test]
    fn segment_splits_sections_and_frames() {
        let blocks = vec![
            header(1, "a"),
            header(2, "b"),
            para("y"),
            header(1, "d"),
            header(2, "e"),
            para("w"),
        ];
        let level = slide_level(&blocks);
        assert_eq!(level, 2);
        let slides = segment(&blocks, level);
        assert_eq!(slides.len(), 4);
        assert!(matches!(
            slides.first(),
            Some(Slide::Section { level: 1, .. })
        ));
        assert!(matches!(
            slides.get(1),
            Some(Slide::Frame { title: Some(_), body }) if body.len() == 1
        ));
        assert!(matches!(
            slides.get(2),
            Some(Slide::Section { level: 1, .. })
        ));
        assert!(matches!(
            slides.get(3),
            Some(Slide::Frame { title: Some(_), body }) if body.len() == 1
        ));
    }

    #[test]
    fn horizontal_rule_breaks_into_titleless_frames() {
        let blocks = vec![para("above"), Block::HorizontalRule, para("below")];
        let slides = segment(&blocks, slide_level(&blocks));
        assert_eq!(slides.len(), 2);
        for slide in &slides {
            assert!(matches!(slide, Slide::Frame { title: None, body } if body.len() == 1));
        }
    }

    #[test]
    fn horizontal_rule_opens_an_empty_frame_unless_a_slide_heading_follows() {
        let blocks = vec![
            header(1, "a"),
            para("x"),
            Block::HorizontalRule,
            Block::HorizontalRule,
            header(1, "b"),
            para("y"),
        ];
        let slides = segment(&blocks, slide_level(&blocks));
        assert_eq!(slides.len(), 3);
        assert!(matches!(
            slides.get(1),
            Some(Slide::Frame { title: None, body }) if body.is_empty()
        ));
        assert!(matches!(
            slides.get(2),
            Some(Slide::Frame { title: Some(_), .. })
        ));
    }

    #[test]
    fn deep_header_without_title_opens_titleless_frame() {
        let blocks = vec![
            header(3, "c"),
            para("x"),
            header(1, "a"),
            header(2, "b"),
            para("y"),
        ];
        let level = slide_level(&blocks);
        assert_eq!(level, 2);
        let slides = segment(&blocks, level);
        assert!(
            matches!(slides.first(), Some(Slide::Frame { title: None, body }) if body.len() == 2)
        );
    }

    fn division(id: &str, class: &str, blocks: Vec<Block>) -> Block {
        Block::Div(
            Box::new(Attr {
                id: id.to_owned().into(),
                classes: vec![class.into()],
                attributes: Vec::new(),
            }),
            blocks,
        )
    }

    #[test]
    fn rule_before_a_heading_division_opens_an_empty_frame() {
        let section = division("a", "section", vec![header(2, ""), para("x")]);
        let blocks = vec![Block::HorizontalRule, section];
        let slides = segment(&blocks, 2);
        assert!(matches!(
            slides.as_slice(),
            [
                Slide::Frame {
                    title: None,
                    body: []
                },
                Slide::Frame { title: Some(_), .. }
            ]
        ));
    }

    #[test]
    fn division_with_two_same_level_headings_holds_their_frames() {
        let inner = vec![
            header(1, ""),
            para("x"),
            Block::HorizontalRule,
            para("y"),
            header(1, "b"),
            para("z"),
        ];
        let blocks = vec![division("g", "note", inner)];
        let slides = segment(&blocks, slide_level(&blocks));
        let [
            Slide::Division {
                level: 1, slides, ..
            },
        ] = slides.as_slice()
        else {
            panic!("expected one division");
        };
        // inside a division a rule is content, not a frame break
        assert!(matches!(
            slides.as_slice(),
            [Slide::Frame { body, .. }, Slide::Frame { .. }] if body.len() == 3
        ));
    }

    #[test]
    fn section_division_keeps_its_leading_blocks_with_its_title() {
        let sub = division("s", "section", vec![header(2, ""), para("body")]);
        let part = vec![header(1, ""), Block::HorizontalRule, para("lead"), sub];
        let blocks = vec![division("p", "section", part)];
        let slides = segment(&blocks, slide_level(&blocks));
        assert!(matches!(
            slides.as_slice(),
            [Slide::Section { level: 1, body, .. }, Slide::Frame { title: Some(_), .. }]
                if body.len() == 2
        ));
    }
}
