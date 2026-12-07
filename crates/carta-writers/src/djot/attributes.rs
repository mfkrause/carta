//! Attribute blocks (`{#id .class key="value"}`).

use std::collections::{BTreeSet, VecDeque};

use carta_ast::Attr;

use super::escaping::escape_text;
use crate::common::{attribute_value, display_width, offset_as_i64};

/// The space-separated parts of an attribute block: `#id`, `.class`, and `key="value"`.
pub(super) fn attr_parts(attr: &Attr) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    if !attr.id.is_empty() {
        parts.push(format!("#{}", attr.id));
    }
    for class in &attr.classes {
        parts.extend(class_words(class).map(|word| format!(".{word}")));
    }
    for (key, value) in &attr.attributes {
        match key.as_str() {
            "id" => parts.push(format!("#{value}")),
            "class" => parts.extend(class_words(value).map(|word| format!(".{word}"))),
            _ => parts.push(format!("{key}=\"{}\"", escape_text(value, false))),
        }
    }
    parts
}

/// The attributes of the wrappers around an element, innermost first.
#[derive(Debug, Clone, Copy)]
pub(super) enum Wrappers<'outer> {
    /// No wrapper.
    None,
    /// A wrapper's pairs inside further wrappers.
    Layer(&'outer Pairs, &'outer Wrappers<'outer>),
}

impl Wrappers<'_> {
    /// Merges each wrapper into `pairs` in turn, innermost first.
    pub(super) fn apply(&self, pairs: &mut Pairs) {
        let mut layer = self;
        while let Wrappers::Layer(wrapper, outer) = layer {
            pairs.merge(wrapper);
            layer = outer;
        }
    }

    /// The wrapper attributes given to an element without attributes of its own.
    pub(super) fn pairs(&self) -> Pairs {
        self.innermost(usize::MAX)
    }

    /// The attributes the `count` innermost wrappers give an element without attributes.
    pub(super) fn innermost(&self, count: usize) -> Pairs {
        let mut pairs = Pairs::default();
        let mut layer = self;
        for _ in 0..count {
            let Wrappers::Layer(wrapper, outer) = layer else {
                break;
            };
            pairs.merge(wrapper);
            layer = outer;
        }
        pairs
    }

    /// The number of wrappers.
    pub(super) fn depth(&self) -> usize {
        let mut depth = 0usize;
        let mut layer = self;
        while let Wrappers::Layer(_, outer) = layer {
            depth = depth.saturating_add(1);
            layer = outer;
        }
        depth
    }
}

/// An ordered attribute list: `id` and `class` pairs render as `#id` and `.class` words.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Pairs(Vec<(String, String)>);

impl Pairs {
    /// The pairs of `attr`: id, then all classes as one pair, then its key-value pairs.
    pub(super) fn from_attr(attr: &Attr) -> Self {
        let mut pairs = Vec::new();
        if !attr.id.is_empty() {
            pairs.push(("id".to_owned(), attr.id.to_string()));
        }
        if !attr.classes.is_empty() {
            let classes: Vec<&str> = attr.classes.iter().map(AsRef::as_ref).collect();
            pairs.push(("class".to_owned(), classes.join(" ")));
        }
        pairs.extend(
            attr.attributes
                .iter()
                .map(|(key, value)| (key.to_string(), value.to_string())),
        );
        Self(pairs)
    }

    /// Adds `other` on top: a key `other` already has keeps the value from `other`, except that
    /// own classes join the first `other` class pair, which then leads and replaces every other
    /// `other` class pair.
    pub(super) fn merge(&mut self, other: &Self) {
        let mut merged: VecDeque<(String, String)> = other.0.iter().cloned().collect();
        for (key, value) in self.0.iter().rev() {
            match merged.iter().find(|(existing, _)| existing == key) {
                Some((_, outer)) if key == "class" => {
                    let classes = format!("{value} {outer}");
                    merged.retain(|(existing, _)| existing != "class");
                    merged.push_front((key.clone(), classes));
                }
                Some(_) => {}
                None => merged.push_front((key.clone(), value.clone())),
            }
        }
        self.0 = merged.into();
    }

    /// The pairs as key-value attributes only, which render in this order.
    pub(super) fn to_attr(&self) -> Attr {
        Attr {
            attributes: self
                .0
                .iter()
                .map(|(key, value)| (key.as_str().into(), value.as_str().into()))
                .collect(),
            ..Attr::default()
        }
    }

    /// Whether no pair is left.
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Removes every pair with key `key`.
    pub(super) fn remove(&mut self, key: &str) {
        self.0.retain(|pair| pair.0 != key);
    }

    /// Drops every identifier that is in `ids`.
    pub(super) fn drop_ids(&mut self, ids: &BTreeSet<String>) {
        self.0
            .retain(|(key, value)| key != "id" || !ids.contains(value));
    }

    /// The identifiers among the pairs.
    pub(super) fn ids(&self) -> impl Iterator<Item = &str> {
        self.0
            .iter()
            .filter(|(key, _)| key == "id")
            .map(|(_, value)| value.as_str())
    }

    /// Renders the pairs as `{...}` lines no wider than `width` where possible, the first line
    /// starting at `column` and continuation lines indented one column; empty when no part remains.
    pub(super) fn lines(&self, width: Option<usize>, column: i64) -> Vec<String> {
        let parts = attr_parts(&self.to_attr());
        let count = parts.len();
        let mut lines = Vec::new();
        let mut line = String::new();
        for (index, part) in parts.into_iter().enumerate() {
            let open = if index == 0 { "{" } else { "" };
            let close = if index.saturating_add(1) == count {
                "}"
            } else {
                ""
            };
            // A newline inside a value continues on a hung line, like a wrap.
            let part = format!("{open}{part}{close}")
                .split('\n')
                .enumerate()
                .map(|(index, segment)| match (index, segment) {
                    (0, _) | (_, "") => segment.to_owned(),
                    _ => format!(" {segment}"),
                })
                .collect::<Vec<_>>()
                .join("\n");
            if index == 0 {
                line = part;
                continue;
            }
            let (current, used) = match line.rsplit_once('\n') {
                Some((_, last)) => (last, 0),
                None if lines.is_empty() => (line.as_str(), column),
                None => (line.as_str(), 0),
            };
            let first = part.split('\n').next().unwrap_or_default();
            let fits = width.is_none_or(|limit| {
                offset_as_i64(display_width(current))
                    .saturating_add(used)
                    .saturating_add(1)
                    .saturating_add(offset_as_i64(display_width(first)))
                    <= offset_as_i64(limit)
            });
            if fits {
                line.push(' ');
            } else {
                lines.push(std::mem::take(&mut line));
                line.push(' ');
            }
            line.push_str(&part);
        }
        if !line.is_empty() {
            lines.push(line);
        }
        lines
            .iter()
            .flat_map(|line| line.split('\n'))
            .map(str::to_owned)
            .collect()
    }
}

/// The key a reader derives a heading's identifier from: the words of its plain text between
/// whitespace and most ASCII punctuation, joined by `-`, or `sec` when there are none.
pub(super) fn auto_id(text: &str) -> String {
    let words: Vec<&str> = text
        .split(|character: char| {
            is_space(character) || "!#$%&()*+,./<=>@[\\]^`{|}~".contains(character)
        })
        .filter(|word| !word.is_empty())
        .collect();
    if words.is_empty() {
        "sec".to_owned()
    } else {
        words.join("-")
    }
}

/// The identifier a heading whose key is `key` implies: the key without one leading byte order
/// mark.
pub(super) fn implied_id(key: &str) -> &str {
    key.strip_prefix('\u{feff}').unwrap_or(key)
}

/// Whether `character` separates words: ASCII whitespace or a Unicode space separator, but not
/// a line or paragraph separator or NEL.
fn is_space(character: char) -> bool {
    character.is_whitespace() && !matches!(character, '\u{85}' | '\u{2028}' | '\u{2029}')
}

/// The class names in a space-separated class list.
fn class_words(classes: &str) -> impl Iterator<Item = &str> {
    classes.split(is_space).filter(|word| !word.is_empty())
}

/// Whether `attr` marks a wrapper container whose attributes distribute over its children: its
/// first `wrapper` key has the value `1`.
pub(super) fn is_wrapper(attr: &carta_ast::Attr) -> bool {
    attribute_value(attr, "wrapper") == Some("1")
}
