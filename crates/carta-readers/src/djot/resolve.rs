//! Turns parsed blocks into the document model: ids, references, footnotes, sections.

use std::collections::{BTreeMap, BTreeSet};

use carta_ast::{
    Attr, Block as Node, Format, Inline, ListAttributes, ListNumberDelim, ListNumberStyle,
    MathType, QuoteType, Target, Text,
};

use super::attr::Attributes;
use super::block::{Block, Info, Item, Kind};
use super::inline::{self, Destination, Group, Node as InlineNode};
use super::list::{Delimiter, Marker, Style};
use super::meld::Inlines;
use crate::char_class::is_space;
use crate::heading_ids::IdRegistry;

/// Converts a parsed document.
pub(super) fn document(mut blocks: Vec<Block>) -> Vec<Node> {
    let mut collector = Collector::default();
    collector.container(&mut blocks);
    let mut emitter = Emitter {
        references: collector.references,
        headings: collector.headings,
        footnotes: collector.footnotes,
        expanding: BTreeSet::new(),
    };
    emitter.blocks(blocks, false)
}

/// Assigns heading ids in the order blocks close and gathers definitions.
#[derive(Default)]
struct Collector {
    ids: IdRegistry,
    headings: BTreeMap<String, String>,
    references: BTreeMap<String, (String, Attributes)>,
    footnotes: BTreeMap<String, Vec<Block>>,
}

impl Collector {
    fn container(&mut self, blocks: &mut [Block]) {
        carta_core::with_stack(|| self.container_nested(blocks));
    }

    fn container_nested(&mut self, blocks: &mut [Block]) {
        let mut open: Vec<(usize, usize)> = Vec::new();
        for index in 0..blocks.len() {
            let level = match blocks.get(index) {
                Some(Block {
                    kind: Kind::Heading { level, .. },
                    ..
                }) => *level,
                Some(_) => {
                    if let Some(block) = blocks.get_mut(index) {
                        self.block(block);
                    }
                    continue;
                }
                None => continue,
            };
            while let Some(&(open_level, heading)) = open.last()
                && open_level >= level
            {
                open.pop();
                if let Some(block) = blocks.get_mut(heading) {
                    self.heading(block);
                }
            }
            open.push((level, index));
        }
        while let Some((_, heading)) = open.pop() {
            if let Some(block) = blocks.get_mut(heading) {
                self.heading(block);
            }
        }
    }

    fn heading(&mut self, block: &mut Block) {
        let Block {
            attrs,
            kind: Kind::Heading { text, .. },
        } = block
        else {
            return;
        };
        let mut key = String::new();
        inline::plain(&inline::parse_keeping_marks(text), true, &mut key);
        let id = if let Some(id) = attrs.id() {
            self.ids.reserve_native(id);
            id.to_owned()
        } else {
            // A non-breaking space keeps its words together in the id.
            let id = self.unique_id(&key.replace(inline::ESCAPED_SPACE, ""));
            attrs.set("id", id.clone());
            id
        };
        // Only the byte order mark that starts the text is no part of the heading's key.
        let key = match key.strip_prefix('\u{feff}') {
            Some(rest) => rest.to_owned(),
            None => key,
        };
        self.headings.insert(key, id);
    }

    fn unique_id(&mut self, plain: &str) -> String {
        let spaced: String = plain
            .chars()
            .map(|ch| {
                if "!#$%&()*+,./<=>@[\\]^`{|}~".contains(ch) {
                    ' '
                } else {
                    ch
                }
            })
            .collect();
        let joined = spaced
            .split(is_space)
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
            .join("-");
        // A leading byte order mark goes only once the words are joined.
        let base = match joined.strip_prefix('\u{feff}').unwrap_or(&joined) {
            "" => "sec".to_owned(),
            base => base.to_owned(),
        };
        self.ids.assign_with_separator(base, '-')
    }

    fn block(&mut self, block: &mut Block) {
        match &mut block.kind {
            Kind::Quote(children) | Kind::Div { children, .. } => self.container(children),
            Kind::List {
                items, continued, ..
            } => {
                for item in items {
                    self.container(&mut item.blocks);
                }
                if *continued {
                    return;
                }
            }
            Kind::Footnote { label, children } => {
                self.container(children);
                self.footnotes
                    .insert(label.clone(), std::mem::take(children));
            }
            Kind::Reference { label, url } => {
                self.references
                    .insert(label.clone(), (url.clone(), block.attrs.clone()));
            }
            Kind::Table {
                caption, replaced, ..
            } => {
                self.container(replaced);
                if let Some(caption) = caption {
                    self.container(caption);
                }
            }
            _ => {}
        }
        if let Some(id) = block.attrs.id() {
            self.ids.reserve_native(id);
        }
    }
}

/// Converts blocks once ids and definitions are known.
struct Emitter {
    references: BTreeMap<String, (String, Attributes)>,
    headings: BTreeMap<String, String>,
    footnotes: BTreeMap<String, Vec<Block>>,
    /// Labels of notes being expanded, so a note never contains itself.
    expanding: BTreeSet<String>,
}

/// An open section while a container's blocks are grouped.
struct Section {
    level: usize,
    attrs: Attributes,
    title: Vec<Inline>,
    blocks: Vec<Node>,
}

impl Emitter {
    /// Emits a container's blocks, grouping headings into nested sections.
    pub(super) fn blocks(&mut self, blocks: Vec<Block>, tight: bool) -> Vec<Node> {
        carta_core::with_stack(|| self.blocks_nested(blocks, tight))
    }

    fn blocks_nested(&mut self, blocks: Vec<Block>, tight: bool) -> Vec<Node> {
        let mut output = Vec::new();
        let mut sections: Vec<Section> = Vec::new();
        for block in blocks {
            if let Kind::Heading { level, text } = &block.kind {
                while sections
                    .last()
                    .is_some_and(|section| section.level >= *level)
                {
                    Self::close_section(&mut sections, &mut output);
                }
                sections.push(Section {
                    level: *level,
                    attrs: block.attrs.clone(),
                    title: self.inline_text(text),
                    blocks: Vec::new(),
                });
                continue;
            }
            match sections.last_mut() {
                Some(section) => {
                    let nodes = self.block(block, false);
                    section.blocks.extend(nodes);
                }
                None => output.extend(self.block(block, tight)),
            }
        }
        while !sections.is_empty() {
            Self::close_section(&mut sections, &mut output);
        }
        output
    }

    fn close_section(sections: &mut Vec<Section>, output: &mut Vec<Node>) {
        let Some(section) = sections.pop() else {
            return;
        };
        let mut attr = section.attrs.to_attr();
        attr.classes.push(Text::from("section"));
        let mut children = vec![Node::Header(
            i64::try_from(section.level).unwrap_or(i64::MAX),
            Box::default(),
            section.title,
        )];
        children.extend(section.blocks);
        let node = Node::Div(Box::new(attr), children);
        match sections.last_mut() {
            Some(parent) => parent.blocks.push(node),
            None => output.push(node),
        }
    }

    fn block(&mut self, block: Block, tight: bool) -> Vec<Node> {
        let Block { attrs, kind } = block;
        let node = match kind {
            Kind::Paragraph(text) => {
                let inlines = self.inline_text(&text);
                // An attributed paragraph keeps `Para` inside its wrapper even in a tight list.
                if tight && attrs.is_empty() {
                    Node::Plain(inlines)
                } else {
                    Node::Para(inlines)
                }
            }
            Kind::Code {
                info: Info::Language(language),
                text,
            } => {
                let mut attr = attrs.to_attr();
                attr.classes.push(Text::from(language.as_str()));
                return vec![Node::CodeBlock(Box::new(attr), Text::from(text.as_str()))];
            }
            Kind::Code {
                info: Info::Raw(format),
                text,
            } => Node::RawBlock(
                carta_ast::Format(Text::from(format.as_str())),
                Text::from(text.as_str()),
            ),
            Kind::ThematicBreak => Node::HorizontalRule,
            Kind::Table { rows, caption, .. } => {
                let attr = attrs.to_attr();
                let caption = caption.map(|blocks| self.blocks(blocks, false));
                return vec![Node::Table(Box::new(super::table::build(
                    &rows,
                    caption,
                    attr,
                    &mut |text| self.cell_text(text),
                )))];
            }
            Kind::Quote(children) => Node::BlockQuote(self.blocks(children, false)),
            Kind::List {
                marker,
                items,
                loose,
                ..
            } => self.list(marker, items, loose),
            Kind::Div { class, children } => {
                let mut fence = Attributes::default();
                if let Some(class) = class {
                    fence.set("class", class);
                }
                fence.extend(attrs);
                let attr = fence.to_attr();
                let children = self.blocks(children, false);
                return vec![Node::Div(Box::new(attr), children)];
            }
            Kind::Heading { .. }
            | Kind::Footnote { .. }
            | Kind::Reference { .. }
            | Kind::Unattached => {
                return Vec::new();
            }
        };
        vec![Self::wrap(&attrs, node)]
    }

    fn wrap(attrs: &Attributes, node: Node) -> Node {
        if attrs.is_empty() {
            return node;
        }
        let mut attr = attrs.to_attr();
        attr.attributes
            .insert(0, (Text::from("wrapper"), Text::from("1")));
        Node::Div(Box::new(attr), vec![node])
    }

    fn task_item(&mut self, item: Item, tight: bool) -> Vec<Node> {
        let mut blocks = self.blocks(item.blocks, tight);
        let Some(checked) = item.task else {
            return blocks;
        };
        let mut inlines = vec![Inline::Str(Text::from(if checked { "[X]" } else { "[ ]" }))];
        match blocks.first_mut() {
            Some(Node::Plain(first) | Node::Para(first)) => {
                inlines.push(Inline::Space);
                inlines.append(first);
                *first = inlines;
            }
            _ => blocks.insert(
                0,
                if tight {
                    Node::Plain(inlines)
                } else {
                    Node::Para(inlines)
                },
            ),
        }
        blocks
    }

    fn list(&mut self, marker: Marker, items: Vec<Item>, loose: bool) -> Node {
        let tight = !loose;
        match marker {
            Marker::Bullet(_) | Marker::Task(..) => Node::BulletList(
                items
                    .into_iter()
                    .map(|item| self.task_item(item, tight))
                    .collect(),
            ),
            Marker::Ordered(enumerator) => {
                let (style, start) = enumerator.resolve();
                let attributes = ListAttributes {
                    start,
                    style: match style {
                        Style::Decimal => ListNumberStyle::Decimal,
                        Style::LowerRoman => ListNumberStyle::LowerRoman,
                        Style::UpperRoman => ListNumberStyle::UpperRoman,
                        Style::LowerAlpha => ListNumberStyle::LowerAlpha,
                        Style::UpperAlpha => ListNumberStyle::UpperAlpha,
                    },
                    delim: match enumerator.delimiter {
                        Delimiter::Period => ListNumberDelim::Period,
                        Delimiter::OneParen => ListNumberDelim::OneParen,
                        Delimiter::TwoParens => ListNumberDelim::TwoParens,
                    },
                };
                Node::OrderedList(
                    attributes,
                    items
                        .into_iter()
                        .map(|item| self.blocks(item.blocks, tight))
                        .collect(),
                )
            }
            Marker::Definition => Node::DefinitionList(
                items
                    .into_iter()
                    .map(
                        |Item {
                             blocks: mut item, ..
                         }| {
                            // Definitions of references and notes are invisible to the term slot.
                            let first = item.iter().position(|block| {
                                !matches!(
                                    block.kind,
                                    Kind::Reference { .. }
                                        | Kind::Footnote { .. }
                                        | Kind::Unattached
                                )
                            });
                            let term = match first.and_then(|index| Some((index, item.get(index)?)))
                            {
                                Some((
                                    index,
                                    Block {
                                        kind: Kind::Paragraph(text),
                                        ..
                                    },
                                )) => {
                                    let term = self.inline_text(text);
                                    item.remove(index);
                                    term
                                }
                                _ => Vec::new(),
                            };
                            (term, vec![self.blocks(item, tight)])
                        },
                    )
                    .collect(),
            ),
        }
    }
}

impl Emitter {
    fn inline_text(&mut self, text: &str) -> Vec<Inline> {
        let mut output = Inlines::default();
        self.inlines(inline::parse_nodes(text), &mut output);
        output.finish()
    }

    fn cell_text(&mut self, text: &str) -> Vec<Inline> {
        let mut nodes = inline::parse_cell(text);
        // Trim before undefined notes vanish, so the space before such a note stays.
        while let Some(InlineNode::Text(last)) = nodes.last_mut() {
            let kept = last.trim_end_matches(' ').len();
            if kept > 0 {
                last.truncate(kept);
                break;
            }
            nodes.pop();
        }
        let mut output = Inlines::default();
        self.inlines(nodes, &mut output);
        output.finish()
    }

    fn nested(&mut self, nodes: Vec<InlineNode>) -> Vec<Inline> {
        let mut output = Inlines::default();
        self.inlines(nodes, &mut output);
        output.finish()
    }

    fn inlines(&mut self, nodes: Vec<InlineNode>, output: &mut Inlines) {
        carta_core::with_stack(|| self.inlines_nested(nodes, output));
    }

    fn inlines_nested(&mut self, nodes: Vec<InlineNode>, output: &mut Inlines) {
        for node in nodes {
            let inline = match node {
                InlineNode::Text(text) => {
                    output.push_text(&text);
                    continue;
                }
                InlineNode::Nbsp => Inline::Str(Text::from("\u{a0}")),
                InlineNode::LineBreak => Inline::LineBreak,
                InlineNode::Group(group, content, attributes) => {
                    self.group(group, content, &attributes)
                }
                InlineNode::Wrapped(attributes, content) => {
                    let mut attr = attributes.to_attr();
                    attr.attributes
                        .insert(0, (Text::from("wrapper"), Text::from("1")));
                    let inner = self.nested(content);
                    // An undefined note or a mark-only word leaves a wrapper empty; both vanish.
                    if inner.is_empty() {
                        continue;
                    }
                    Inline::Span(Box::new(attr), inner)
                }
                InlineNode::Code(text, attributes) => {
                    Inline::Code(Box::new(attr_with(&attributes, None)), Text::from(text))
                }
                InlineNode::Math(display, text) => Inline::Math(
                    if display {
                        MathType::DisplayMath
                    } else {
                        MathType::InlineMath
                    },
                    Text::from(text),
                ),
                InlineNode::Raw(format, text) => {
                    Inline::RawInline(Format(Text::from(format)), Text::from(text))
                }
                InlineNode::Link {
                    image,
                    content,
                    destination,
                    attributes,
                } => {
                    let (url, attr) = self.link_target(destination, &content, &attributes);
                    let inner = self.nested(content);
                    let target = Box::new(Target {
                        url: Text::from(url),
                        title: Text::default(),
                    });
                    if image {
                        Inline::Image(Box::new(attr), inner, target)
                    } else {
                        Inline::Link(Box::new(attr), inner, target)
                    }
                }
                InlineNode::Autolink {
                    email,
                    address,
                    attributes,
                } => {
                    let url = if email {
                        format!("mailto:{address}")
                    } else {
                        address.clone()
                    };
                    Inline::Link(
                        Box::new(attr_with(
                            &attributes,
                            Some(if email { "email" } else { "uri" }),
                        )),
                        vec![Inline::Str(Text::from(address))],
                        Box::new(Target {
                            url: Text::from(url),
                            title: Text::default(),
                        }),
                    )
                }
                InlineNode::Symbol(name, attributes) => match crate::emoji::lookup(&name) {
                    Some(emoji) => {
                        let mut attr = Box::new(attr_with(&attributes, Some("emoji")));
                        attr.attributes
                            .push((Text::from("data-emoji"), Text::from(name)));
                        Inline::Span(attr, vec![Inline::Str(Text::from(emoji))])
                    }
                    None => Inline::Span(
                        Box::new(attr_with(&attributes, Some("symbol"))),
                        vec![Inline::Str(Text::from(name))],
                    ),
                },
                InlineNode::Note(label) => {
                    let Some(blocks) = self.note(&label) else {
                        continue;
                    };
                    Inline::Note(blocks)
                }
            };
            output.push(inline);
        }
    }

    fn group(&mut self, group: Group, content: Vec<InlineNode>, attributes: &Attributes) -> Inline {
        let inner = self.nested(content);
        match group {
            Group::Emph => Inline::Emph(inner),
            Group::Strong => Inline::Strong(inner),
            Group::Superscript => Inline::Superscript(inner),
            Group::Subscript => Inline::Subscript(inner),
            Group::Quoted(double) => Inline::Quoted(
                if double {
                    QuoteType::DoubleQuote
                } else {
                    QuoteType::SingleQuote
                },
                inner,
            ),
            Group::Edit(class) => Inline::Span(Box::new(attr_with(attributes, Some(class))), inner),
            Group::Span => Inline::Span(Box::new(attr_with(attributes, None)), inner),
        }
    }

    /// The URL and merged attributes of a link; a definition's attributes follow the link's.
    fn link_target(
        &self,
        destination: Destination,
        content: &[InlineNode],
        attributes: &Attributes,
    ) -> (String, Attr) {
        let mut attr = attributes.to_attr();
        let label = match destination {
            Destination::Url(url) => return (url, attr),
            Destination::Reference(label) if label.is_empty() => {
                let mut label = String::new();
                inline::plain(content, false, &mut label);
                label
            }
            Destination::Reference(label) => label,
        };
        if let Some((url, definition)) = self.references.get(&label) {
            let definition = definition.to_attr();
            if attr.id.is_empty() {
                attr.id = definition.id;
            }
            attr.classes.extend(definition.classes);
            attr.attributes.extend(definition.attributes);
            return (url.clone(), attr);
        }
        match self.headings.get(&label) {
            Some(id) => (format!("#{id}"), attr),
            None => (String::new(), attr),
        }
    }

    /// The converted blocks of a defined note; a note referenced inside itself expands to nothing.
    /// Each reference expands afresh, so a chain of notes costs time linear in the output.
    fn note(&mut self, label: &str) -> Option<Vec<Node>> {
        if self.expanding.contains(label) {
            return None;
        }
        let children = self.footnotes.get(label)?.clone();
        self.expanding.insert(label.to_owned());
        let blocks = self.blocks(children, false);
        self.expanding.remove(label);
        Some(blocks)
    }
}

fn attr_with(attributes: &Attributes, class: Option<&str>) -> Attr {
    let mut attr = attributes.to_attr();
    if let Some(class) = class {
        attr.classes.push(Text::from(class));
    }
    attr
}

#[cfg(test)]
mod tests {
    use carta_ast::{Block, Inline};

    use super::super::block;
    use super::document;

    fn section_ids(blocks: &[Block]) -> Vec<&str> {
        blocks
            .iter()
            .filter_map(|block| match block {
                Block::Div(attr, _) => Some(attr.id.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn escaped_space_joins_words_in_heading_ids() {
        for (input, expected) in [
            ("# no\\ break", vec!["nobreak"]),
            ("# a\\ \\ b c", vec!["ab-c"]),
            ("# a \\ b", vec!["a-b"]),
            ("# a\\ .b", vec!["a-b"]),
            ("# \\ y", vec!["y"]),
            (
                "# a\\ b\n\n# a b\n\n# ab\n\n# a\\ b",
                vec!["ab", "a-b", "ab-1", "ab-2"],
            ),
        ] {
            let blocks = document(block::parse(input));
            assert_eq!(section_ids(&blocks), expected, "{input:?}");
        }
    }

    #[test]
    fn heading_reference_with_escaped_space_needs_an_escaped_space() {
        let blocks = document(block::parse("# no\\ break\n\n[no\\ break][] [no break][]"));
        let [Block::Div(_, children)] = blocks.as_slice() else {
            panic!("{blocks:?}");
        };
        let Some(Block::Para(inlines)) = children.get(1) else {
            panic!("{children:?}");
        };
        let urls: Vec<&str> = inlines
            .iter()
            .filter_map(|inline| match inline {
                Inline::Link(_, _, target) => Some(target.url.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(urls, ["#nobreak", ""]);
    }
}
