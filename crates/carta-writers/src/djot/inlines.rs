//! Inline rendering into layout items.

use std::collections::BTreeMap;
use std::ops::ControlFlow;

use carta_ast::{Inline, MathType, QuoteType};

use super::State;
use super::attributes::{Pairs, Wrappers, attr_parts, is_wrapper};
use super::escaping::{escape_split, escape_text};
use super::layout::{Item, split_line_ends};

/// Delimited inline kinds whose nesting forces the braced delimiter form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Delimited {
    Emph,
    Strong,
    Superscript,
    Subscript,
    DoubleQuote,
    SingleQuote,
}

/// An attributed text group not yet pushed as items, which an adjacent equal group extends.
pub(super) struct Attributed {
    /// The unescaped text, with the unattributed text before the group up to `boundary`.
    text: String,
    boundary: usize,
    parts: Vec<String>,
    /// The wrapper nesting depth that `relative` is seen from: the shallowest one since the
    /// group's last text.
    level: usize,
    /// The attributes the wrappers deeper than `level` gave the group's last text.
    relative: Pairs,
    /// Whether every text unit pushed after the group so far joins the word of a later group,
    /// so that an equal later group still extends this one.
    glued: bool,
    /// Whether text was pushed after the group, which then no longer ends its wrapper.
    followed: bool,
    /// Whether a later group may take all of the group's text as its word.
    lendable: bool,
    /// The group pushed before this one, held back while this group may lend all of its text to
    /// a later group equal to it.
    prior: Option<Box<Attributed>>,
}

impl Attributed {
    /// A group of `text` with `parts` at wrapper depth `level`, after the unattributed text up
    /// to `boundary`.
    fn new(text: String, boundary: usize, parts: Vec<String>, level: usize) -> Self {
        Self {
            text,
            boundary,
            parts,
            level,
            relative: Pairs::default(),
            glued: true,
            followed: false,
            lendable: false,
            prior: None,
        }
    }

    /// Records a text unit pushed after the group; `joins` tells whether a later group's word
    /// takes all of it.
    fn follow(&mut self, joins: bool) {
        self.followed = true;
        self.glued &= joins;
    }

    /// Joins the adjacent `next` group to this one: all of it when both have equal attributes,
    /// else its last word when this group has no attributes of its own at that depth. `relative`
    /// holds the attributes the wrappers deeper than this group's level give `next`; the wrappers
    /// around both give them equal attributes anyway. Pushes what stays apart and returns the
    /// group left pending.
    fn join(mut self, mut next: Self, relative: &Pairs, items: &mut Vec<Item>) -> Self {
        if (!self.followed || self.glued) && self.relative == *relative {
            self.text.push_str(&next.text);
            next.text = self.text;
            next.boundary = self.boundary;
            next.lendable &= self.lendable;
            next.prior = self.prior;
            return next;
        }
        if !self.followed {
            if self.relative.is_empty() {
                let start = self
                    .text
                    .rfind([' ', '\t'])
                    .map_or(0, |index| index.saturating_add(1))
                    .max(self.boundary);
                if start < self.text.len() {
                    let word = self.text.split_off(start);
                    next.text = word + &next.text;
                    if start == self.boundary {
                        next.text = self.text + &next.text;
                        next.boundary = self.boundary;
                        if let Some(prior) = self.prior {
                            // Lending all of its text brings the group before it next to `next`.
                            if self.lendable {
                                return prior.join(next, relative, items);
                            }
                            prior.push(items);
                        }
                    } else {
                        self.push(items);
                    }
                    return next;
                }
            } else if relative.is_empty() && next.lendable && next.level == self.level {
                next.prior = Some(Box::new(self));
                return next;
            }
        }
        self.push(items);
        next
    }

    fn push(self, items: &mut Vec<Item>) {
        let mut chain = vec![self];
        while let Some(prior) = chain.last_mut().and_then(|group| group.prior.take()) {
            chain.push(*prior);
        }
        for group in chain.into_iter().rev() {
            // Spaces on both sides of the group's start break as two runs.
            let (before, after) = escape_split(&group.text, true, group.boundary);
            push_escaped(&before, items);
            push_escaped(&after, items);
            if !group.parts.is_empty() {
                push_attr("", &group.parts, items);
            }
        }
    }

    /// Lifts the group, and the groups held back before it, that sit at wrapper depth `depth`
    /// out of the wrapper giving `own`.
    fn leave(&mut self, depth: usize, own: &Pairs) {
        // Text after the group inside the wrapper ends it, out of a later group's reach.
        if self.followed {
            self.glued = false;
        }
        let mut group = Some(self);
        while let Some(current) = group {
            if current.level == depth {
                current.relative.merge(own);
                current.level = depth.saturating_sub(1);
            }
            group = current.prior.as_deref_mut();
        }
    }
}

impl State {
    /// Renders `inlines` into layout items.
    pub(super) fn inlines(&mut self, inlines: &[Inline]) -> Vec<Item> {
        self.inline_items(inlines, false)
    }

    /// Renders `inlines` that a hard break follows into layout items; the break swallows the
    /// blanks ending them.
    pub(super) fn inlines_before_break(&mut self, inlines: &[Inline]) -> Vec<Item> {
        self.inline_items(inlines, true)
    }

    fn inline_items(&mut self, inlines: &[Inline], break_after: bool) -> Vec<Item> {
        let mut items = Vec::new();
        let outer = self.attributed.take();
        let mut node = String::new();
        self.push_run(inlines, break_after, &mut node, &mut items);
        self.flush_attributed(&mut items);
        push_text_node(&node, &mut items);
        self.attributed = outer;
        split_line_ends(items)
    }

    fn push_inlines(&mut self, inlines: &[Inline], items: &mut Vec<Item>) {
        let mut node = String::new();
        self.push_run(inlines, false, &mut node, items);
        self.flush_attributed(items);
        push_text_node(&node, items);
    }

    /// Pushes `inlines`, collecting adjacent text into `node` before each other inline;
    /// `break_after` tells whether a hard break follows them.
    fn push_run(
        &mut self,
        inlines: &[Inline],
        break_after: bool,
        node: &mut String,
        items: &mut Vec<Item>,
    ) {
        let mut rest = inlines;
        while let Some((inline, tail)) = rest.split_first() {
            rest = tail;
            // A hard break swallows the space or trailing blanks right before it.
            let before_break = breaks_next(tail, break_after);
            // Any inline but a group, even one rendering nothing, separates attributed groups.
            let group = match inline {
                Inline::Cite(..) | Inline::Str(_) | Inline::Space => true,
                Inline::Span(attr, _) => is_wrapper(attr),
                _ => false,
            };
            if !group {
                self.flush_attributed(items);
            }
            if let Some(pending) = self.attributed.as_mut() {
                match inline {
                    Inline::Str(text) => pending.follow(joins_word(text)),
                    Inline::Space => pending.follow(false),
                    _ => {}
                }
            }
            match inline {
                Inline::Str(text) if before_break => node.push_str(trim_blanks(text)),
                Inline::Str(text) => node.push_str(text),
                Inline::Space if before_break => {}
                Inline::Space => node.push(' '),
                // Citations and wrapper spans render as their content, so text continues through.
                Inline::Cite(_, children) => {
                    let start = (node.len(), items.len());
                    let attr = &carta_ast::Attr::default();
                    self.wrapper_span(attr, children, &Wrappers::None, before_break, node, items);
                    if before_break {
                        trim_group_end(node, start, items.len());
                    }
                }
                Inline::Span(attr, children) if is_wrapper(attr) => {
                    let start = (node.len(), items.len());
                    let outer = &Wrappers::None;
                    self.wrapper_span(attr, children, outer, before_break, node, items);
                    if before_break {
                        trim_group_end(node, start, items.len());
                    }
                }
                other => {
                    push_text_node(&std::mem::take(node), items);
                    self.push_inline(other, items);
                }
            }
        }
    }

    fn push_inline(&mut self, inline: &Inline, items: &mut Vec<Item>) {
        match inline {
            Inline::Str(_) | Inline::Space => {}
            Inline::SoftBreak => items.push(match self.wrap {
                carta_core::WrapMode::Preserve => Item::Newline,
                _ => Item::Space,
            }),
            Inline::LineBreak => {
                items.push(Item::Text("\\".to_owned()));
                items.push(Item::Newline);
            }
            Inline::Emph(children) => self.delimited(Delimited::Emph, "_", children, items),
            Inline::Strong(children) => self.delimited(Delimited::Strong, "*", children, items),
            Inline::Superscript(children) => {
                self.delimited(Delimited::Superscript, "^", children, items);
            }
            Inline::Subscript(children) => {
                self.delimited(Delimited::Subscript, "~", children, items);
            }
            Inline::Quoted(QuoteType::DoubleQuote, children) => {
                self.delimited(Delimited::DoubleQuote, "\"", children, items);
            }
            Inline::Quoted(QuoteType::SingleQuote, children) => {
                self.delimited(Delimited::SingleQuote, "'", children, items);
            }
            Inline::Strikeout(children) => self.braced("-", children, items),
            Inline::Underline(children) => self.span(children, "{.underline}", items),
            Inline::SmallCaps(children) => self.span(children, "{.smallcaps}", items),
            Inline::Cite(_, children) => self.push_inlines(children, items),
            Inline::Code(attr, text) => push_code(attr, text, items),
            Inline::Math(kind, text) => {
                let sigil = match kind {
                    MathType::InlineMath => "$",
                    MathType::DisplayMath => "$$",
                };
                let close = push_verbatim(sigil, text, items);
                items.push(Item::Text(close));
            }
            Inline::RawInline(format, text) => {
                if format.0 == "djot" && !text.is_empty() {
                    items.push(Item::Text(text.to_string()));
                }
            }
            Inline::Link(attr, children, target) => {
                self.link("", attr, children, &target.url, &target.title, items);
            }
            Inline::Image(attr, children, target) => {
                self.link("!", attr, children, &target.url, &target.title, items);
            }
            Inline::Note(blocks) => {
                let label = self.note(blocks);
                self.referenced.push(label);
                items.push(Item::Text(format!("[^{label}]")));
            }
            Inline::Span(attr, children) => {
                if is_mark(attr) {
                    self.braced("=", children, items);
                } else if is_wrapper(attr) {
                    self.push_inlines(std::slice::from_ref(inline), items);
                } else {
                    self.bracketed_span(attr, children, items);
                }
            }
        }
    }

    /// Pushes a span in brackets followed by its attribute block.
    fn bracketed_span(
        &mut self,
        attr: &carta_ast::Attr,
        children: &[Inline],
        items: &mut Vec<Item>,
    ) {
        let parts = attr_parts(attr);
        let empty = *attr == carta_ast::Attr::default();
        items.push(Item::Text("[".to_owned()));
        self.push_inlines(children, items);
        if empty {
            items.push(Item::Text("]{}".to_owned()));
        } else {
            push_attr("]", &parts, items);
        }
    }

    fn delimited(
        &mut self,
        kind: Delimited,
        delimiter: &str,
        children: &[Inline],
        items: &mut Vec<Item>,
    ) {
        if self.open_delimiters.contains(&kind) || needs_braces(kind, children) {
            self.open_delimiters.push(kind);
            self.braced(delimiter, children, items);
        } else {
            self.open_delimiters.push(kind);
            items.push(Item::Text(delimiter.to_owned()));
            self.push_inlines(children, items);
            items.push(Item::Text(delimiter.to_owned()));
        }
        self.open_delimiters.pop();
    }

    fn braced(&mut self, delimiter: &str, children: &[Inline], items: &mut Vec<Item>) {
        items.push(Item::Text(format!("{{{delimiter}")));
        self.push_inlines(children, items);
        items.push(Item::Text(format!("{delimiter}}}")));
    }

    /// Renders a wrapper span: its attributes attach to each child, merging into the child's own
    /// attribute block when it has one, else following each child or run of text. A citation
    /// renders here too, as a wrapper giving no attributes.
    fn wrapper_span(
        &mut self,
        attr: &carta_ast::Attr,
        children: &[Inline],
        outer: &Wrappers<'_>,
        break_after: bool,
        node: &mut String,
        items: &mut Vec<Item>,
    ) {
        let mut own = Pairs::from_attr(attr);
        own.remove("wrapper");
        let wrappers = Wrappers::Layer(&own, outer);
        let depth = wrappers.depth();
        let pairs = wrappers.pairs();
        // Attributes rendering no part (an empty class) still set the text group apart.
        let attributed = !pairs.is_empty();
        let parts = attr_parts(&pairs.to_attr());
        let spliced;
        let children = if children
            .iter()
            .any(|inline| matches!(inline, Inline::Cite(..)))
        {
            spliced = splice_citations(children);
            spliced.as_slice()
        } else {
            children
        };
        let is_text = |inline: &Inline| matches!(inline, Inline::Str(_) | Inline::Space);
        let mut rest = children;
        while let Some(first) = rest.first() {
            let run = if is_text(first) {
                rest.iter().take_while(|inline| is_text(inline)).count()
            } else {
                1
            };
            let (group, tail) = rest.split_at_checked(run).unwrap_or((rest, &[]));
            rest = tail;
            let before_break = breaks_next(tail, break_after);
            if let Inline::Span(inner, grandchildren) = first
                && is_wrapper(inner)
            {
                self.wrapper_span(inner, grandchildren, &wrappers, before_break, node, items);
                continue;
            }
            if !is_text(first) {
                self.flush_attributed(items);
            }
            let implied = match first {
                Inline::Link(_, text, target) => self.implied_class(text, &target.url),
                _ => None,
            };
            // A citation gives its content no attributes, so that content renders untouched.
            let merges = run == 1 && is_wrapper(attr);
            if merges && let Some(merged) = merged_attributes(first, &wrappers, implied) {
                push_text_node(&std::mem::take(node), items);
                match first {
                    Inline::Link(_, children, target) => {
                        self.link("", &merged, children, &target.url, &target.title, items);
                    }
                    Inline::Image(_, children, target) => {
                        self.link("!", &merged, children, &target.url, &target.title, items);
                    }
                    Inline::Code(_, text) => push_code(&merged, text, items),
                    // A `wrapper` pair among the merged attributes is plain data.
                    Inline::Span(_, children)
                    | Inline::SmallCaps(children)
                    | Inline::Underline(children) => self.bracketed_span(&merged, children, items),
                    _ => {}
                }
                continue;
            }
            let boundary = node.len();
            let count = items.len();
            let previous = self.attributed.take();
            self.push_run(group, before_break, node, items);
            // Only a break after the whole span swallows every blank ending the group.
            if before_break && !breaks_next(tail, false) {
                trim_group_end(node, (boundary, count), items.len());
            }
            if !attributed {
                if let Some(mut previous) = previous {
                    // A group outside the wrapper meets its text as one unit, else word by word.
                    let joins = if previous.level < depth {
                        node.get(boundary..).is_some_and(joins_word)
                    } else {
                        joins_words(group)
                    };
                    previous.follow(joins);
                    self.attributed = Some(previous);
                }
                continue;
            }
            let lendable = joins_words(group);
            let mut group = Attributed::new(std::mem::take(node), boundary, parts.clone(), depth);
            group.lendable = lendable;
            if let Some(previous) = previous {
                let relative = wrappers.innermost(depth.saturating_sub(previous.level));
                group = previous.join(group, &relative, items);
            }
            if is_text(first) {
                self.attributed = Some(group);
            } else {
                group.push(items);
            }
        }
        // Seen from outside this wrapper, a pending group also carries its attributes.
        if let Some(pending) = self.attributed.as_mut()
            && pending.level == depth
        {
            pending.leave(depth, &own);
        }
    }

    /// Pushes the pending attributed text group, if any.
    fn flush_attributed(&mut self, items: &mut Vec<Item>) {
        if let Some(group) = self.attributed.take() {
            group.push(items);
        }
    }

    fn span(&mut self, children: &[Inline], attr: &str, items: &mut Vec<Item>) {
        items.push(Item::Text("[".to_owned()));
        self.push_inlines(children, items);
        items.push(Item::Text(format!("]{attr}")));
    }

    fn link(
        &mut self,
        bang: &str,
        attr: &carta_ast::Attr,
        children: &[Inline],
        url: &str,
        title: &str,
        items: &mut Vec<Item>,
    ) {
        // One pass over the outermost link classifies every link nested in it, so chains of
        // nested links stay linear.
        let outermost = self.link_classes.is_none();
        if outermost {
            self.link_classes = Some(link_classes(children));
        }
        let mut parts = Vec::new();
        if !title.is_empty() && !attr.attributes.iter().any(|(key, _)| key == "title") {
            parts.push(format!("title=\"{}\"", escape_text(title, false)));
        }
        let implied = if bang.is_empty() {
            self.implied_class(children, url)
        } else {
            None
        };
        if let Some(implied) = implied {
            let mut own = attr.clone();
            own.classes.retain(|class| class.as_str() != implied);
            parts.extend(attr_parts(&own));
        } else {
            parts.extend(attr_parts(attr));
        }
        if let Some(implied) = implied {
            // Notes in the hidden link text take labels and keep definitions, unreferenced.
            let referenced = self.referenced.len();
            self.inlines(children);
            self.referenced.truncate(referenced);
            let text = match implied {
                "email" => url.strip_prefix("mailto:").unwrap_or(url),
                _ => url,
            };
            // Measured apart from the bracket, a leading combining mark takes a column of its own.
            items.push(Item::Text("<".to_owned()));
            push_attr(&format!("{text}>"), &parts, items);
        } else {
            items.push(Item::Text(format!("{bang}[")));
            self.push_inlines(children, items);
            push_attr(&format!("]({url})"), &parts, items);
        }
        if outermost {
            self.link_classes = None;
        }
    }

    /// The class a link with text `children` and target `url` implies as an autolink, if any.
    fn implied_class(&self, children: &[Inline], url: &str) -> Option<&'static str> {
        let known = self
            .link_classes
            .as_ref()
            .filter(|_| !children.is_empty())
            .and_then(|classes| classes.get(&children.as_ptr().addr()));
        match known {
            Some(class) => *class,
            None => implied_class(&plain_text_within(children, url.len())?, url),
        }
    }
}

/// The class a link whose plain text is `text` implies as an autolink to `url`.
fn implied_class(text: &str, url: &str) -> Option<&'static str> {
    if text == url {
        Some("uri")
    } else if url.strip_prefix("mailto:") == Some(text) {
        Some("email")
    } else {
        None
    }
}

/// The implied autolink class of every link inside `inlines`, keyed by the address of its text.
fn link_classes(inlines: &[Inline]) -> BTreeMap<usize, Option<&'static str>> {
    let mut classes = BTreeMap::new();
    let mut out = String::new();
    // Each level carries its closing quote and, for a link, its text, target and text start.
    let mut pending = vec![(inlines.iter(), None, None)];
    while let Some((inlines, close, link)) = pending.last_mut() {
        let Some(inline) = inlines.next() else {
            if let Some(close) = *close {
                out.push(close);
            }
            if let Some((children, url, start)) = *link {
                let text = out.get(start..).unwrap_or_default();
                classes.insert(children, implied_class(text, url));
            }
            pending.pop();
            continue;
        };
        match inline {
            Inline::Str(text) | Inline::Code(_, text) | Inline::Math(_, text) => out.push_str(text),
            Inline::Space | Inline::SoftBreak | Inline::LineBreak => out.push(' '),
            Inline::Link(_, xs, target) => {
                let link = (xs.as_ptr().addr(), target.url.as_str(), out.len());
                pending.push((xs.iter(), None, Some(link)));
            }
            Inline::Emph(xs)
            | Inline::Underline(xs)
            | Inline::Strong(xs)
            | Inline::Strikeout(xs)
            | Inline::Superscript(xs)
            | Inline::Subscript(xs)
            | Inline::SmallCaps(xs)
            | Inline::Cite(_, xs)
            | Inline::Image(_, xs, _)
            | Inline::Span(_, xs) => pending.push((xs.iter(), None, None)),
            Inline::Quoted(QuoteType::DoubleQuote, xs) => {
                out.push('\u{201c}');
                pending.push((xs.iter(), Some('\u{201d}'), None));
            }
            Inline::Quoted(QuoteType::SingleQuote, xs) => {
                out.push('\u{2018}');
                pending.push((xs.iter(), Some('\u{2019}'), None));
            }
            Inline::RawInline(..) | Inline::Note(_) => {}
        }
    }
    classes
}

/// The plain text of `inlines`, or `None` once it grows past `limit` bytes.
fn plain_text_within(inlines: &[Inline], limit: usize) -> Option<String> {
    let mut out = String::new();
    // Each level carries the closing quote its content ends with.
    let mut pending = vec![(inlines.iter(), None)];
    while let Some((inlines, close)) = pending.last_mut() {
        let Some(inline) = inlines.next() else {
            if let Some(close) = *close {
                out.push(close);
            }
            pending.pop();
            continue;
        };
        match inline {
            Inline::Str(text) | Inline::Code(_, text) | Inline::Math(_, text) => out.push_str(text),
            Inline::Space | Inline::SoftBreak | Inline::LineBreak => out.push(' '),
            Inline::Emph(xs)
            | Inline::Underline(xs)
            | Inline::Strong(xs)
            | Inline::Strikeout(xs)
            | Inline::Superscript(xs)
            | Inline::Subscript(xs)
            | Inline::SmallCaps(xs)
            | Inline::Cite(_, xs)
            | Inline::Link(_, xs, _)
            | Inline::Image(_, xs, _)
            | Inline::Span(_, xs) => pending.push((xs.iter(), None)),
            Inline::Quoted(QuoteType::DoubleQuote, xs) => {
                out.push('\u{201c}');
                pending.push((xs.iter(), Some('\u{201d}')));
            }
            Inline::Quoted(QuoteType::SingleQuote, xs) => {
                out.push('\u{2018}');
                pending.push((xs.iter(), Some('\u{2019}')));
            }
            Inline::RawInline(..) | Inline::Note(_) => {}
        }
        if out.len() > limit {
            return None;
        }
    }
    Some(out)
}

/// The attributes of `inline` with `wrappers` merged in, when it renders with an attribute block;
/// an autolink first drops the `implied` class from its own.
fn merged_attributes(
    inline: &Inline,
    wrappers: &Wrappers<'_>,
    implied: Option<&str>,
) -> Option<carta_ast::Attr> {
    let classed = |class: &str| carta_ast::Attr {
        classes: vec![class.into()],
        ..carta_ast::Attr::default()
    };
    let mut pairs = match inline {
        Inline::Link(attr, ..) => {
            let mut own = (**attr).clone();
            own.classes.retain(|class| Some(class.as_str()) != implied);
            Pairs::from_attr(&own)
        }
        Inline::Image(attr, ..) | Inline::Code(attr, _) => Pairs::from_attr(attr),
        Inline::Span(attr, _) if !is_mark(attr) => Pairs::from_attr(attr),
        Inline::SmallCaps(_) => Pairs::from_attr(&classed("smallcaps")),
        Inline::Underline(_) => Pairs::from_attr(&classed("underline")),
        _ => return None,
    };
    wrappers.apply(&mut pairs);
    Some(pairs.to_attr())
}

/// Whether `attr` marks a span written in the `{=...=}` highlight form.
fn is_mark(attr: &carta_ast::Attr) -> bool {
    attr.id.is_empty()
        && attr.attributes.is_empty()
        && matches!(attr.classes.as_slice(), [class] if class == "mark")
}

/// Pushes verbatim `text` followed by its attribute block `attr`.
fn push_code(attr: &carta_ast::Attr, text: &str, items: &mut Vec<Item>) {
    let close = push_verbatim("", text, items);
    push_attr(&close, &attr_parts(attr), items);
}

/// Pushes `before` glued to an attribute block whose parts may wrap at the spaces between them.
fn push_attr(before: &str, parts: &[String], items: &mut Vec<Item>) {
    let count = parts.len();
    if count == 0 {
        items.push(Item::Text(before.to_owned()));
        return;
    }
    for (index, part) in parts.iter().enumerate() {
        let open = if index == 0 {
            format!("{before}{{")
        } else {
            String::new()
        };
        let close = if index.saturating_add(1) == count {
            "}"
        } else {
            ""
        };
        if index > 0 {
            items.push(Item::Space);
        }
        items.push(Item::Text(format!("{open}{part}{close}")));
    }
}

/// Whether `character` at a content edge forces the braced delimiter form.
fn is_blank(character: char) -> bool {
    // A plain delimiter next to a line end reads back as literal text, losing the emphasis.
    matches!(character, ' ' | '\t' | '\n')
}

/// Whether delimited content of `kind` must use the braced form: it is empty or its edge text
/// (the joined run of strings and spaces there) starts or ends with a blank.
fn needs_braces(kind: Delimited, children: &[Inline]) -> bool {
    starts_blank(kind, children) || ends_blank(children)
}

/// Whether the text run opening `children` starts with a blank, or no text opens them at a soft
/// break or their end.
fn starts_blank(kind: Delimited, children: &[Inline]) -> bool {
    // The run's last unit stays held until the inline after it shows whether a break trims it.
    let mut held: Option<&Inline> = None;
    let outcome = each_transparent(children, false, &mut |inline| {
        if is_run_text(inline) {
            if let Some(character) = held.and_then(|unit| first_char(unit, false)) {
                return ControlFlow::Break(is_blank(character));
            }
            held = Some(inline);
            return ControlFlow::Continue(());
        }
        ControlFlow::Break(match held {
            // Blanks swallowed by a leading hard break do not count.
            Some(unit) => {
                let swallowed = matches!(inline, Inline::LineBreak);
                first_char(unit, swallowed).is_some_and(is_blank)
            }
            // A quote mark before a line end still reads back as a quote.
            None => {
                matches!(inline, Inline::SoftBreak)
                    && !matches!(kind, Delimited::DoubleQuote | Delimited::SingleQuote)
            }
        })
    });
    match outcome {
        ControlFlow::Break(blank) => blank,
        ControlFlow::Continue(()) => match held {
            Some(unit) => first_char(unit, false).is_some_and(is_blank),
            None => true,
        },
    }
}

/// Whether the text run ending `children` ends with a blank, or no text ends them after a line
/// end or at their start.
fn ends_blank(children: &[Inline]) -> bool {
    let mut first = true;
    let outcome = each_transparent(children, true, &mut |inline| {
        let last = std::mem::replace(&mut first, false);
        match inline {
            Inline::Space => ControlFlow::Break(true),
            Inline::Str(text) => match text.chars().next_back() {
                Some(character) => ControlFlow::Break(is_blank(character)),
                None => ControlFlow::Continue(()),
            },
            _ => {
                ControlFlow::Break(last && matches!(inline, Inline::SoftBreak | Inline::LineBreak))
            }
        }
    });
    match outcome {
        ControlFlow::Break(blank) => blank,
        ControlFlow::Continue(()) => first,
    }
}

/// Whether `inline` joins a run of strings and spaces.
fn is_run_text(inline: &Inline) -> bool {
    matches!(inline, Inline::Str(_) | Inline::Space)
}

/// The first character the run unit `unit` adds; `swallowed` drops the blanks ending it.
fn first_char(unit: &Inline, swallowed: bool) -> Option<char> {
    match unit {
        Inline::Str(text) if swallowed => trim_blanks(text).chars().next(),
        Inline::Str(text) => text.chars().next(),
        Inline::Space if !swallowed => Some(' '),
        _ => None,
    }
}

/// Visits `inlines`, backwards when `reverse`, with citations and wrapper spans replaced by their
/// content, until `visit` breaks.
fn each_transparent<'inline>(
    inlines: &'inline [Inline],
    reverse: bool,
    visit: &mut impl FnMut(&'inline Inline) -> ControlFlow<bool>,
) -> ControlFlow<bool> {
    let mut step = |inline: &'inline Inline| match inline {
        Inline::Cite(_, children) => each_transparent(children, reverse, visit),
        Inline::Span(attr, children) if is_wrapper(attr) => {
            each_transparent(children, reverse, visit)
        }
        other => visit(other),
    };
    if reverse {
        inlines.iter().rev().try_for_each(&mut step)
    } else {
        inlines.iter().try_for_each(&mut step)
    }
}

/// Drops the blanks ending the text a group appended to `node`, which held `start.0` bytes
/// while `start.1` items were out; a hard break follows the group as a whole.
fn trim_group_end(node: &mut String, start: (usize, usize), item_count: usize) {
    let from = if item_count == start.1 { start.0 } else { 0 };
    let kept = node.get(from..).map_or(0, |group| trim_blanks(group).len());
    node.truncate(from.saturating_add(kept));
}

/// Whether the first inline of `tail`, seen through citations and wrapper spans, is a hard
/// break; `break_after` answers for a `tail` that renders no inline of its own.
fn breaks_next(tail: &[Inline], break_after: bool) -> bool {
    match tail.first() {
        None => return break_after,
        Some(Inline::Cite(..)) => {}
        Some(Inline::Span(attr, _)) if is_wrapper(attr) => {}
        Some(next) => return matches!(next, Inline::LineBreak),
    }
    let mut pending = vec![tail.iter()];
    while let Some(iter) = pending.last_mut() {
        match iter.next() {
            Some(Inline::Cite(_, children)) => pending.push(children.iter()),
            Some(Inline::Span(attr, children)) if is_wrapper(attr) => pending.push(children.iter()),
            Some(next) => return matches!(next, Inline::LineBreak),
            None => {
                pending.pop();
            }
        }
    }
    break_after
}

/// `inlines` with every citation replaced by its content.
fn splice_citations(inlines: &[Inline]) -> Vec<Inline> {
    let mut out = Vec::new();
    let mut pending = vec![inlines.iter()];
    while let Some(iter) = pending.last_mut() {
        match iter.next() {
            Some(Inline::Cite(_, children)) => pending.push(children.iter()),
            Some(other) => out.push(other.clone()),
            None => {
                pending.pop();
            }
        }
    }
    out
}

/// Pushes verbatim `text` behind an opening backtick fence one longer than its longest backtick
/// run, and returns the closing fence for the caller to push.
fn push_verbatim(sigil: &str, text: &str, items: &mut Vec<Item>) -> String {
    let longest = text
        .split(|character| character != '`')
        .map(str::len)
        .max()
        .unwrap_or(0);
    let fence = "`".repeat(longest.saturating_add(1));
    let lead = if text.starts_with('`') { " " } else { "" };
    let trail = if text.ends_with('`') { " " } else { "" };
    items.push(Item::Text(format!("{sigil}{fence}{lead}")));
    // Measured apart from the fence, a leading combining mark takes a column of its own.
    if !text.is_empty() {
        items.push(Item::Text(text.to_owned()));
    }
    format!("{trail}{fence}")
}

/// Whether a later group's word takes all of the text unit `text`: it holds text but no break.
fn joins_word(text: &str) -> bool {
    !text.is_empty() && !text.contains([' ', '\t'])
}

/// Whether a later group's word takes every unit of the text run `inlines`.
fn joins_words(inlines: &[Inline]) -> bool {
    inlines
        .iter()
        .all(|inline| matches!(inline, Inline::Str(text) if joins_word(text)))
}

/// `text` without trailing spaces and tabs.
pub(super) fn trim_blanks(text: &str) -> &str {
    text.trim_end_matches([' ', '\t'])
}

/// Splits an escaped text node into words and spaces.
fn push_text_node(node: &str, items: &mut Vec<Item>) {
    push_escaped(&escape_text(node, true), items);
}

/// Pushes the already escaped text node `escaped` as words and spaces.
fn push_escaped(escaped: &str, items: &mut Vec<Item>) {
    if escaped.is_empty() {
        return;
    }
    let mut word = String::new();
    let mut spaces = 0usize;
    for character in escaped.chars() {
        if character == ' ' {
            spaces = spaces.saturating_add(1);
            continue;
        }
        if spaces > 0 {
            push_word_before_space(std::mem::take(&mut word), items);
            word.push_str(&" ".repeat(spaces.saturating_sub(1)));
            spaces = 0;
        }
        word.push(character);
    }
    if spaces > 0 {
        push_word_before_space(word, items);
        if spaces > 1 {
            items.push(Item::Text(" ".repeat(spaces.saturating_sub(1))));
        }
    } else if !word.is_empty() {
        items.push(Item::Text(word));
    }
}

/// Pushes a word of a text node and the breakable space after it, guarded by a `{}` for when
/// the space opens a line.
fn push_word_before_space(word: String, items: &mut Vec<Item>) {
    if !word.is_empty() {
        items.push(Item::Text(word));
    }
    items.push(Item::AfterBreak);
    items.push(Item::Space);
}
