//! Sections: a heading, or a div opening with one, renders as a heading carrying the merged
//! attributes, followed by the div's other blocks.

use carta_ast::{Attr, Block, Text};
use carta_core::sections::{
    SECTION_CLASS, merges_into_section, opening_heading_level, section_heading,
    without_section_class,
};

/// Whether `block` is a div that opens a section. At the top level that is a div that merges into
/// its heading's section, unless it is a fragment; inside a container (`nested`) the div's first
/// class must be `section`.
pub(super) fn opens_section(block: &Block, nested: bool) -> bool {
    let Block::Div(div, inner) = block else {
        return false;
    };
    if nested {
        section_heading(div, inner).is_some()
    } else {
        merges_into_section(div, inner) && !div.classes.iter().any(|class| class == "fragment")
    }
}

/// A section's heading with its merged attributes, and the blocks following it.
pub(super) struct Section<'block> {
    pub(super) heading: Block,
    pub(super) rest: &'block [Block],
    /// The section's own identifier (the div's, or the heading's), before key-value pairs merge.
    pub(super) id: &'block Text,
}

/// The section `block` renders as, if it is one; a top-level heading is a section of its own
/// that loses its `section` classes.
pub(super) fn section(block: &Block, nested: bool) -> Option<Section<'_>> {
    if let Block::Header(level, attr, inlines) = block {
        if nested {
            return None;
        }
        let pairs = section_pairs(&attr.id, &attr.classes, &attr.attributes, attr, false);
        return Some(Section {
            heading: Block::Header(*level, Box::new(pairs), inlines.clone()),
            rest: &[],
            id: &attr.id,
        });
    }
    if !opens_section(block, nested) {
        return None;
    }
    let Block::Div(div, inner) = block else {
        return None;
    };
    let (Block::Header(level, heading, inlines), rest) = inner.split_first()? else {
        return None;
    };
    let mut attributes: Vec<_> = div
        .attributes
        .iter()
        .filter(|(key, _)| key != "wrapper")
        .cloned()
        .collect();
    // At the top level the heading's own pairs merge in twice, as for a bare heading; of the
    // div's `class` pairs only the last counts, and none when the heading has its own.
    if !nested {
        let heading_class = heading
            .attributes
            .iter()
            .any(|(key, _)| key.as_str() == "class");
        let last = attributes
            .iter()
            .rposition(|(key, _)| key.as_str() == "class")
            .filter(|_| !heading_class);
        attributes = attributes
            .into_iter()
            .enumerate()
            .filter(|(index, (key, _))| key.as_str() != "class" || Some(*index) == last)
            .map(|(_, pair)| pair)
            .collect();
        attributes.extend(heading.attributes.iter().cloned());
    }
    // Inside a container the heading's own identifier gives way to the div's, even an empty one.
    let id = if nested || !div.id.is_empty() {
        &div.id
    } else {
        &heading.id
    };
    let pairs = if nested {
        let classes = div.classes.get(1..).unwrap_or_default();
        section_pairs(id, classes, &attributes, heading, false)
    } else {
        let mut classes: Vec<Text> = Vec::new();
        for class in without_section_class(heading).chain(without_section_class(div)) {
            if !classes.contains(class) {
                classes.push(class.clone());
            }
        }
        section_pairs(id, &classes, &attributes, heading, true)
    };
    Some(Section {
        heading: Block::Header(*level, Box::new(pairs), inlines.clone()),
        rest,
        id,
    })
}

/// The merged attribute pairs of a section heading, encoded as key-value pairs only so their
/// order survives. At the `top` level, heading classes added back replace the heading's own
/// `class` pair.
pub(super) fn section_pairs(
    id: &Text,
    classes: &[Text],
    pairs: &[(Text, Text)],
    heading: &Attr,
    top: bool,
) -> Attr {
    let mut merged: Vec<(Text, Text)> = Vec::new();
    if !id.is_empty() {
        merged.push(("id".into(), id.clone()));
    }
    let kept: Vec<&str> = classes
        .iter()
        .map(Text::as_str)
        .filter(|class| *class != SECTION_CLASS)
        .collect();
    if !kept.is_empty() {
        merged.push(("class".into(), kept.join(" ").into()));
    }
    for (key, value) in pairs {
        if key.as_str() == "class" {
            add_classes(&mut merged, value);
        } else {
            merged.retain(|(existing, _)| existing != key);
            merged.push((key.clone(), value.clone()));
        }
    }
    let had_class = merged.iter().any(|(key, _)| key.as_str() == "class");
    let added: Vec<&str> = heading
        .classes
        .iter()
        .filter(|class| !classes.contains(class))
        .map(Text::as_str)
        .collect();
    let readded = top && !added.is_empty();
    if !added.is_empty() {
        add_classes(&mut merged, &added.join(" "));
    }
    merged.retain(|(key, _)| {
        key.as_str() == "class" || heading.attributes.iter().all(|(other, _)| other != key)
    });
    // Inside a container, heading `class` pairs stay separate unless the div had classes; then
    // only the first of the heading's classes and `class` pairs joins them.
    let mut class_seen = !top && !added.is_empty();
    for (key, value) in &heading.attributes {
        if key.as_str() != "class" || !top && !had_class {
            merged.push((key.clone(), value.clone()));
        } else if !std::mem::replace(&mut class_seen, true) && !readded {
            add_classes(&mut merged, value);
        }
    }
    Attr {
        attributes: merged,
        ..Attr::default()
    }
}

/// Appends class `words` to the first `class` pair, or adds one at the end.
fn add_classes(merged: &mut Vec<(Text, Text)>, words: &str) {
    match merged.iter_mut().find(|(key, _)| key.as_str() == "class") {
        Some((_, value)) => *value = format!("{value} {words}").into(),
        None => merged.push(("class".into(), words.into())),
    }
}

/// Whether `block` ends a section opened by a heading of `level`: a heading as high, or a div
/// opening (through its first blocks) with one.
pub(super) fn ends_section(block: &Block, level: i64) -> bool {
    opening_heading_level(block).is_some_and(|other| other <= level)
}
