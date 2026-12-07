//! Build nested EPUB sections and split chapters at the selected heading level.

use carta_ast::{Attr, Block, Inline, Text, slug, to_plain_text};
use carta_core::sections::{
    SECTION_CLASS, merge_heading_divs, opening_heading_level, section_heading, wrap_sections,
};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

/// Transform a flat block sequence into the nested section structure an EPUB body uses: each heading
/// reached from the top level through divisions is wrapped, with the blocks after it, in a section
/// `Div` (see [`wrap_sections`]). Unless the body opens with a level-one heading or a heading-led
/// division, the content before the first block opening a level-one section is gathered into a leading
/// section headed by the document title (an `unnumbered` section). Every section division led by its
/// heading, at any depth, that has no identifier gets one derived from its heading text, unique
/// against every identifier in the document.
pub(crate) fn make_sections(blocks: Vec<Block>, title: &[Inline]) -> Vec<Block> {
    let mut blocks = match merge_heading_divs(&blocks) {
        Cow::Owned(merged) => merged,
        Cow::Borrowed(_) => blocks,
    };
    let opens_section = match blocks.first() {
        Some(Block::Header(level, ..)) => *level == 1,
        Some(Block::Div(_, children)) => matches!(children.first(), Some(Block::Header(..))),
        _ => false,
    };
    let mut out = Vec::new();
    if !opens_section {
        let boundary = blocks
            .iter()
            .position(|block| opening_heading_level(block).is_some_and(|level| level <= 1))
            .unwrap_or(blocks.len());
        let rest = blocks.split_off(boundary);
        out.push(synthetic_section(
            title,
            std::mem::replace(&mut blocks, rest),
        ));
    }
    out.extend(wrap_sections(blocks));
    // seed with every explicit id in the document so a derived slug cannot duplicate an author's own
    let mut explicit = BTreeMap::new();
    super::record_ids(&out, "", &mut explicit);
    let mut seen: BTreeSet<String> = explicit.into_keys().collect();
    carta_core::walk::for_each_block(&mut out, &mut |block| {
        if let Block::Div(attr, children) = block
            && attr.id.is_empty()
            && let Some((.., inlines)) = section_heading(attr, children)
        {
            let id = section_id(inlines, &mut seen);
            attr.id = id;
        }
    });
    out
}

/// A slug derived from a section heading's text (falling back to `section` when that is empty), made
/// unique against the identifiers already assigned so every navigation link has a live target.
fn section_id(inlines: &[Inline], seen: &mut BTreeSet<String>) -> Text {
    let derived = slug(&to_plain_text(inlines));
    let base = if derived.is_empty() {
        String::from("section")
    } else {
        derived
    };
    Text::from(unique_id(base, seen))
}

fn unique_id(base: String, seen: &mut BTreeSet<String>) -> String {
    if seen.insert(base.clone()) {
        return base;
    }
    let mut suffix = 1u32;
    loop {
        let candidate = format!("{base}-{suffix}");
        if seen.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
    }
}

/// The leading section that carries content appearing before the document's first level-one section.
/// It is an `unnumbered` level-one section headed by the document title, which may be empty.
fn synthetic_section(title: &[Inline], preamble: Vec<Block>) -> Block {
    let section_attr = Attr {
        id: Text::default(),
        classes: vec![
            Text::from(SECTION_CLASS),
            Text::from("level1"),
            Text::from("unnumbered"),
        ],
        attributes: Vec::new(),
    };
    let heading = Block::Header(
        1,
        Box::new(Attr {
            id: Text::default(),
            classes: vec![Text::from("unnumbered")],
            attributes: Vec::new(),
        }),
        title.to_vec(),
    );
    let mut children = Vec::with_capacity(preamble.len() + 1);
    children.push(heading);
    children.extend(wrap_sections(preamble));
    Block::Div(Box::new(section_attr), children)
}

/// Whether a block is a section led by its heading at or above the split level, which begins its own
/// chapter file. Testing the level directly, rather than expecting the next level down, lifts a
/// section out even where the heading levels jump (an `H1` straight to an `H3`).
fn is_promotable_section(block: &Block, split_level: i64) -> bool {
    matches!(block, Block::Div(attr, children)
        if section_heading(attr, children).is_some_and(|(level, ..)| level <= split_level))
}

/// Break the sectioned blocks into chapters, one block list per output file. A section at a level up
/// to `split_level` gets its own file; deeper sections stay within their ancestor's file. Each run of
/// other top-level blocks shares one file.
pub(crate) fn split_chapters(blocks: Vec<Block>, split_level: i64) -> Vec<Vec<Block>> {
    let mut chapters: Vec<Vec<Block>> = Vec::new();
    let mut in_run = false;
    for block in blocks {
        if is_promotable_section(&block, split_level) {
            push_chapter(block, split_level, &mut chapters);
            in_run = false;
        } else if let Some(run) = chapters.last_mut().filter(|_| in_run) {
            run.push(block);
        } else {
            chapters.push(vec![block]);
            in_run = true;
        }
    }
    chapters
}

/// Append the chapters a single top-level section contributes. When the section sits above the split
/// level and holds sub-sections, those sub-sections are lifted into their own chapters and the
/// section keeps only its own leading content.
fn push_chapter(block: Block, split_level: i64, chapters: &mut Vec<Vec<Block>>) {
    if let Block::Div(attr, children) = &block
        && let Some((level, ..)) = section_heading(attr, children)
        && level < split_level
        && children
            .iter()
            .any(|c| is_promotable_section(c, split_level))
    {
        let mut own = Vec::new();
        let mut nested = Vec::new();
        for child in children {
            if is_promotable_section(child, split_level) {
                nested.push(child.clone());
            } else {
                own.push(child.clone());
            }
        }
        chapters.push(vec![Block::Div(attr.clone(), own)]);
        for child in nested {
            push_chapter(child, split_level, chapters);
        }
        return;
    }
    chapters.push(vec![block]);
}

#[cfg(test)]
mod tests {
    use super::{make_sections, section_id, unique_id};
    use carta_ast::{Attr, Block, Inline, Text};
    use std::collections::BTreeSet;

    fn heading(text: &str) -> Vec<Inline> {
        vec![Inline::Str(Text::from(text))]
    }

    fn header(level: i64, id: &str, text: &str) -> Block {
        Block::Header(
            level,
            Box::new(Attr {
                id: Text::from(id),
                ..Attr::default()
            }),
            heading(text),
        )
    }

    fn section_ids(blocks: &[Block]) -> Vec<String> {
        blocks
            .iter()
            .filter_map(|block| match block {
                Block::Div(attr, _) => Some(attr.id.to_string()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn unique_id_suffixes_repeated_bases() {
        let mut seen = BTreeSet::new();
        assert_eq!(unique_id(String::from("intro"), &mut seen), "intro");
        assert_eq!(unique_id(String::from("intro"), &mut seen), "intro-1");
        assert_eq!(unique_id(String::from("intro"), &mut seen), "intro-2");
        assert_eq!(unique_id(String::from("outro"), &mut seen), "outro");
    }

    #[test]
    fn section_id_derives_unique_slugs() {
        let mut seen = BTreeSet::new();
        assert_eq!(
            section_id(&heading("Getting Started"), &mut seen),
            "getting-started"
        );
        assert_eq!(
            section_id(&heading("Getting Started"), &mut seen),
            "getting-started-1"
        );
        assert_eq!(section_id(&heading("!!!"), &mut seen), "section");
    }

    #[test]
    fn make_sections_generates_and_disambiguates_ids() {
        let blocks = vec![
            header(1, "", "One"),
            header(1, "", "One"),
            header(1, "kept", "Three"),
        ];
        assert_eq!(
            section_ids(&make_sections(blocks.clone(), &[])),
            ["one", "one-1", "kept"]
        );
    }

    #[test]
    fn derived_slug_avoids_a_later_explicit_id() {
        let blocks = vec![
            header(1, "", "Installation"),
            header(1, "installation", "Setup"),
        ];
        assert_eq!(
            section_ids(&make_sections(blocks.clone(), &[])),
            ["installation-1", "installation"]
        );
    }

    #[test]
    fn nested_section_division_gets_a_derived_id() {
        let quoted = Block::Div(
            Box::new(Attr {
                classes: vec![Text::from("section")],
                ..Attr::default()
            }),
            vec![header(2, "", "Top")],
        );
        let blocks = vec![header(1, "", "Top"), Block::BlockQuote(vec![quoted])];
        let sectioned = make_sections(blocks.clone(), &[]);
        let [Block::Div(_, top)] = sectioned.as_slice() else {
            panic!("expected one section, got {sectioned:?}");
        };
        let Some(Block::BlockQuote(quote)) = top.get(1) else {
            panic!("expected the quote inside the section, got {top:?}");
        };
        assert_eq!(section_ids(quote), ["top-1"]);
    }

    #[test]
    fn split_promotes_a_section_even_when_heading_levels_jump() {
        use super::split_chapters;
        let blocks = vec![header(1, "", "Chapter"), header(3, "", "Deep")];
        let sectioned = make_sections(blocks.clone(), &[]);
        assert_eq!(split_chapters(sectioned.clone(), 3).len(), 2);
        assert_eq!(split_chapters(sectioned, 1).len(), 1);
    }
}
