//! Render presentation MathML for HTML and embedded formula objects.

use super::parse::{self, Atom, Body, FracStyle, ScriptKind, Sibling, TextPiece};
use super::symbols::{self, Class};
use carta_core::container::xml::{escape_attribute, is_xml_char};
use std::fmt::Write as _;
use unicode_general_category::{GeneralCategory, get_general_category};

mod builders;

use builders::{
    big_delimiter, binomial, brace_atom, delimited, delimiter_glyph, ext_arrow, fence_operator,
    grid, matrix, modulo, negated, negated_group, stack_over_under,
};

/// Maximum structural nesting depth before the walk stops descending, rendering the offending
/// sub-expression as an empty group. The parser already bounds brace nesting well below this.
const MAX_DEPTH: usize = 256;

/// Convert TeX math source to a Presentation MathML `<math>` element: `display="inline"` for inline
/// math, `display="block"` for display math. Returns `None` only when the source cannot be parsed.
pub(crate) fn to_mathml(tex: &str, display: bool, annotate: bool) -> Option<String> {
    let atoms = parse::parse(tex)?;
    let body = lower_seq(&atoms, display, 0);
    let display = if display { "block" } else { "inline" };
    let mut root = if annotate {
        Element::new("math")
            .attr("display", display)
            .attr("xmlns", "http://www.w3.org/1998/Math/MathML")
    } else {
        Element::new("math")
            .attr("xmlns", "http://www.w3.org/1998/Math/MathML")
            .attr("display", display)
    };
    root.children = if annotate {
        vec![Node::Element(
            Element::new("semantics")
                .node(group(body))
                .node(Node::Element(
                    Element::new("annotation")
                        .attr("encoding", "application/x-tex")
                        .text(tex),
                )),
        )]
    } else if body.is_empty() {
        Vec::new()
    } else {
        vec![group(body)]
    };
    let mut out = String::new();
    root.render(&mut out);
    Some(out)
}

/// An XML element node: a tag, its ordered attributes, and its ordered children.
pub(super) struct Element {
    pub(super) name: &'static str,
    pub(super) attributes: Vec<(&'static str, String)>,
    pub(super) children: Vec<Node>,
}

pub(super) enum Node {
    Element(Element),
    Text(String),
}

impl Element {
    pub(super) fn new(name: &'static str) -> Self {
        Element {
            name,
            attributes: Vec::new(),
            children: Vec::new(),
        }
    }

    pub(super) fn attr(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.attributes.push((name, value.into()));
        self
    }

    pub(super) fn text(mut self, text: impl Into<String>) -> Self {
        self.children.push(Node::Text(text.into()));
        self
    }

    pub(super) fn node(mut self, child: Node) -> Self {
        self.children.push(child);
        self
    }

    fn render(&self, out: &mut String) {
        out.push('<');
        out.push_str(self.name);
        for (key, value) in &self.attributes {
            out.push(' ');
            out.push_str(key);
            out.push_str("=\"");
            escape_attribute(value, out);
            out.push('"');
        }
        // Apply the default after explicit font styles have changed the glyph.
        if self.name == "mi"
            && !self.attributes.iter().any(|(key, _)| *key == "mathvariant")
            && let [Node::Text(text)] = self.children.as_slice()
            && !text.is_empty()
            && text.chars().all(|character| {
                matches!(character, '\u{0391}'..='\u{03A9}') && character.is_uppercase()
            })
        {
            out.push_str(" mathvariant=\"normal\"");
        }
        out.push('>');
        for child in &self.children {
            match child {
                Node::Element(element) => element.render(out),
                Node::Text(text) => escape_text(text, out),
            }
        }
        out.push_str("</");
        out.push_str(self.name);
        out.push('>');
    }
}

/// Escape MathML character data. Markup characters and both quote marks become references, and so
/// does every character without a glyph of its own except the line feed: controls, format characters
/// (such as the invisible operators U+2061 to U+2064), private-use and unassigned code points, and
/// line and paragraph separators. Characters XML forbids are dropped.
fn escape_text(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            ' '..='~' | '\n' => out.push(ch),
            _ if !is_xml_char(ch) => {}
            _ if is_glyphless(ch) => {
                let _ = write!(out, "&#{};", u32::from(ch));
            }
            _ => out.push(ch),
        }
    }
}

/// Whether a character has no glyph of its own (see [`escape_text`]).
fn is_glyphless(ch: char) -> bool {
    use GeneralCategory::{
        Control, Format, LineSeparator, ParagraphSeparator, PrivateUse, Surrogate, Unassigned,
    };
    matches!(
        get_general_category(ch),
        Control | Format | Surrogate | PrivateUse | Unassigned | LineSeparator | ParagraphSeparator
    )
}

/// A leaf element (`<mi>`, `<mo>`, …) carrying one text glyph.
pub(super) fn leaf(tag: &'static str, text: impl Into<String>) -> Node {
    Node::Element(Element::new(tag).text(text))
}

/// Lower a run of atoms to a run of nodes, flattening each atom's own nodes into one sequence.
pub(super) fn lower_seq(atoms: &[Atom], display: bool, depth: usize) -> Vec<Node> {
    if depth > MAX_DEPTH {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut atoms = atoms
        .iter()
        .filter(|atom| !matches!(atom.body, Body::Label(_)))
        .peekable();
    let mut previous = None;
    while let Some(atom) = atoms.next() {
        let mut class = atom_class(&atom.body);
        if class == Class::Bin && previous.is_none_or(super::inlines::retypes_following_operator) {
            class = Class::Ord;
        }
        previous = Some(class);
        if class == Class::Bin
            && atoms.peek().is_some_and(|next| {
                matches!(
                    atom_class(&next.body),
                    Class::Rel | Class::Close | Class::Punct
                )
            })
        {
            class = Class::Ord;
        }
        out.append(&mut lower_atom(
            atom,
            atoms.peek().is_some(),
            class,
            display,
            depth,
        ));
    }
    out
}

/// Collapse a run of nodes to a single node: one node bare, several wrapped in an `<mrow>`, none an
/// empty `<mrow>` so a required slot still has content.
fn group(mut nodes: Vec<Node>) -> Node {
    if nodes.len() == 1
        && let Some(node) = nodes.pop()
    {
        return node;
    }
    let mut row = Element::new("mrow");
    row.children = nodes;
    Node::Element(row)
}

/// Lower a slot (a script argument, a fraction part, a cell) to a single grouped node.
pub(super) fn slot(atoms: &[Atom], display: bool, depth: usize) -> Node {
    group(lower_seq(atoms, display, depth + 1))
}

/// Lower one atom: its nucleus wrapped by whatever script chain it carries.
fn lower_atom(
    atom: &Atom,
    following: bool,
    class: Class,
    display: bool,
    depth: usize,
) -> Vec<Node> {
    // A horizontal brace stacks its matching-side label, so it resolves before the script pass.
    if let Body::Brace(kind, inner) = &atom.body {
        return brace_atom(*kind, inner, atom, display, depth);
    }

    let scripted = atom.sub.is_some() || atom.sup.is_some() || !atom.siblings.is_empty();
    let stack = stacks(atom, display);
    let mut base = nucleus(&atom.body, display, depth);
    if class == Class::Ord
        && atom_class(&atom.body) == Class::Bin
        && let Some(Node::Element(element)) = base.first_mut()
        && element.name == "mo"
    {
        element.name = "mi";
    }
    let function = match &atom.body {
        Body::Command(name) => symbols::named_function(name).is_some(),
        Body::Text(name, _) => matches!(name.as_str(), "operatorname" | "operatorname*"),
        _ => false,
    };
    if function && (following || scripted) && !(scripted && stack) {
        base.push(leaf("mo", "\u{2061}"));
    }
    let base = group(base);
    if !scripted {
        return vec![base];
    }

    let mut node = apply_scripts(
        base,
        atom.sub.as_deref(),
        atom.sup.as_deref(),
        stack,
        display,
        depth,
    );
    for sibling in &atom.siblings {
        node = apply_sibling(node, sibling, stack, display, depth);
    }
    vec![node]
}

/// Whether an atom sets its scripts as stacked limits (under/over) rather than beside it: an explicit
/// `\limits`/`\nolimits`, otherwise a display-mode limit operator (`\sum`, `\lim`, a large
/// set/logic operator). Integral-style operators keep their scripts beside them.
fn stacks(atom: &Atom, display: bool) -> bool {
    atom.limits.unwrap_or(display && is_under_over(&atom.body))
}

fn is_under_over(body: &Body) -> bool {
    match body {
        Body::Text(name, _) => name == "operatorname*",
        Body::Command(name) => {
            matches!(
                name.as_str(),
                "sum"
                    | "prod"
                    | "coprod"
                    | "bigcup"
                    | "bigcap"
                    | "bigvee"
                    | "bigwedge"
                    | "bigsqcup"
            ) || symbols::named_function(name).is_some_and(|(_, limits)| limits)
        }
        Body::Char(c) => matches!(
            c,
            '\u{2211}'
                | '\u{220F}'
                | '\u{2210}'
                | '\u{22C3}'
                | '\u{22C2}'
                | '\u{22C1}'
                | '\u{22C0}'
                | '\u{2A06}'
        ),
        _ => false,
    }
}

/// Wrap a base node in a subscript, superscript, or both: beside the base (`msub`/`msup`/`msubsup`)
/// or stacked under and over it (`munder`/`mover`/`munderover`).
pub(super) fn apply_scripts(
    base: Node,
    sub: Option<&[Atom]>,
    sup: Option<&[Atom]>,
    stack: bool,
    display: bool,
    depth: usize,
) -> Node {
    match (sub, sup) {
        (None, None) => base,
        (Some(sub), None) => Node::Element(
            Element::new(if stack { "munder" } else { "msub" })
                .node(base)
                .node(slot(sub, display, depth)),
        ),
        (None, Some(sup)) => Node::Element(
            Element::new(if stack { "mover" } else { "msup" })
                .node(base)
                .node(slot(sup, display, depth)),
        ),
        (Some(sub), Some(sup)) => Node::Element(
            Element::new(if stack { "munderover" } else { "msubsup" })
                .node(base)
                .node(slot(sub, display, depth))
                .node(slot(sup, display, depth)),
        ),
    }
}

pub(super) fn apply_sibling(
    base: Node,
    sibling: &Sibling,
    stack: bool,
    display: bool,
    depth: usize,
) -> Node {
    match sibling.kind {
        ScriptKind::Sub => apply_scripts(base, Some(&sibling.atoms), None, stack, display, depth),
        ScriptKind::Sup => apply_scripts(base, None, Some(&sibling.atoms), stack, display, depth),
    }
}

/// Lower an atom's nucleus (its body without scripts) to zero or more nodes.
pub(super) fn nucleus(body: &Body, display: bool, depth: usize) -> Vec<Node> {
    match body {
        Body::Char(c) => vec![char_leaf(*c)],
        Body::Number(digits) => vec![leaf("mn", digits.clone())],
        Body::ColonEq => vec![leaf("mo", ":=")],
        Body::Empty | Body::EmptyGroup | Body::Label(_) => Vec::new(),
        Body::Prime(count) => vec![leaf("mo", prime_marks(*count))],
        Body::Command(name) => command_nucleus(name),
        Body::Group(atoms) => vec![group(lower_seq(atoms, display, depth + 1))],
        Body::Styled(name, argument) => vec![styled(name, argument, display, depth)],
        Body::Frac(style, numerator, denominator) => {
            vec![fraction(*style, numerator, denominator, display, depth)]
        }
        Body::Sqrt(index, radicand) => vec![radical(index.as_deref(), radicand, display, depth)],
        Body::Accent(name, base) => vec![accent(name, base, display, depth)],
        Body::Text(name, pieces) => vec![text(name, pieces, depth)],
        Body::Binom(_, top, bottom) => vec![binomial(top, bottom, display, depth)],
        Body::Matrix(delimiter, rows) => vec![matrix(*delimiter, rows, display, depth)],
        Body::Grid(kind, aligns, rows) => vec![grid(*kind, aligns, rows, display, depth)],
        Body::Delimited(open, close, content) => {
            vec![delimited(*open, *close, content, display, depth)]
        }
        Body::Middle(divider, open_side) => {
            let glyph = divider.map_or(String::new(), |delimiter| {
                delimiter_glyph(delimiter, *open_side)
            });
            vec![fence_operator(&glyph, "infix")]
        }
        Body::Big(scale, inner) => big_delimiter(*scale, inner, display, depth),
        Body::Mod(kind, argument) => modulo(*kind, argument.as_deref(), display, depth),
        Body::Negated(base) => vec![negated(base)],
        Body::NegatedGroup(atoms) => vec![negated_group(atoms, display, depth)],
        Body::Stack(side, mark, base) => vec![stack_over_under(*side, mark, base, display, depth)],
        Body::ExtArrow(arrow, below, above) => {
            vec![ext_arrow(arrow, below.as_deref(), above, display, depth)]
        }
        Body::Brace(_, group) => vec![self::group(lower_seq(group, display, depth + 1))],
    }
}

/// The leaf element for a single source character: a digit as `<mn>`, a letter as `<mi>`, and every
/// operator, relation, delimiter, or punctuation glyph as `<mo>`.
fn char_leaf(c: char) -> Node {
    if matches!(c, '‖' | '℘') {
        return leaf("mo", c.to_string());
    }
    if c.is_ascii_digit() {
        return leaf("mn", c.to_string());
    }
    if c.is_alphabetic() {
        return leaf("mi", c.to_string());
    }
    let (glyph, class) = char_glyph(c);
    match class {
        Class::Ord => leaf("mi", glyph),
        _ => operator(&glyph, class),
    }
}

fn operator(glyph: &str, class: Class) -> Node {
    if matches!(class, Class::Open | Class::Close) {
        return Node::Element(
            Element::new("mo")
                .attr("stretchy", "false")
                .attr(
                    "form",
                    if class == Class::Open {
                        "prefix"
                    } else {
                        "postfix"
                    },
                )
                .text(glyph),
        );
    }
    leaf("mo", glyph)
}

/// A single source character's glyph text and math class. A hyphen-minus prints as the minus sign.
pub(super) fn char_glyph(c: char) -> (String, Class) {
    match c {
        '-' => ("\u{2212}".to_string(), Class::Bin),
        '+' | '*' | '≀' | '⋄' => (c.to_string(), Class::Bin),
        '=' | '<' | '>' | ':' | '∣' | '∥' | '↯' | '⊲' | '⊳' | '⋮' => {
            (c.to_string(), Class::Rel)
        }
        ',' | ';' => (c.to_string(), Class::Punct),
        '(' | '[' | '|' | '⟨' | '⌊' | '⌈' | '⌜' | '⌞' | '⟦' => {
            (c.to_string(), Class::Open)
        }
        ')' | ']' | '⟩' | '⌋' | '⌉' | '⌝' | '⌟' | '⟧' => (c.to_string(), Class::Close),
        '⎰' | '⎱' | '∴' | '‖' | '℘' => (c.to_string(), Class::Ord),
        '∐' => (c.to_string(), Class::Op),
        _ => (
            c.to_string(),
            super::inlines::glyph_class(c).unwrap_or(Class::Ord),
        ),
    }
}

fn atom_class(body: &Body) -> Class {
    match body {
        Body::Char(character) => char_glyph(*character).1,
        Body::ColonEq => Class::Rel,
        Body::Command(name) => {
            symbols::symbol(name).map_or(Class::Ord, |symbol| symbol_class(name, symbol.class))
        }
        _ => Class::Ord,
    }
}

fn symbol_class(name: &str, class: Class) -> Class {
    match name {
        "vert" | "Vert" | "|" => Class::Close,
        "lmoustache" | "rmoustache" => Class::Ord,
        "lightning" => Class::Rel,
        "Box" | "Diamond" | "diamond" | "exists" | "forall" | "lozenge" | "neg" => Class::Op,
        _ => class,
    }
}

/// Lower a control-sequence nucleus: an inter-atom spacing, a Greek letter, a symbol, or a named
/// operator. An unknown command renders as its literal name in an `<mi>`.
fn command_nucleus(name: &str) -> Vec<Node> {
    if let Some(width) = spacing_width(name) {
        return vec![Node::Element(Element::new("mspace").attr("width", width))];
    }
    if let Some((glyph, _)) = symbols::greek(name) {
        return vec![leaf("mi", glyph.to_string())];
    }
    if let Some(symbol) = symbols::symbol(name) {
        let class = symbol_class(name, symbol.class);
        if matches!(class, Class::Open | Class::Close) {
            return vec![operator(symbol.text, class)];
        }
        let tag = if symbol.italic || class == Class::Ord {
            "mi"
        } else {
            "mo"
        };
        return vec![leaf(tag, symbol.text.to_string())];
    }
    if let Some((word, _)) = symbols::named_function(name) {
        return vec![Node::Element(
            Element::new("mi").attr("mathvariant", "normal").text(word),
        )];
    }
    vec![leaf("mi", name.to_string())]
}

/// The em-width a math spacing command sets, as MathML records widths. Unknown spacings contribute no
/// width and fold away.
fn spacing_width(name: &str) -> Option<&'static str> {
    Some(match name {
        "," | "thinspace" => "0.167em",
        ":" | ">" | "medspace" => "0.222em",
        ";" | "thickspace" => "0.278em",
        "!" | "negthinspace" => "-0.167em",
        "enspace" => "0.5em",
        "quad" => "1em",
        "qquad" => "2em",
        _ => return None,
    })
}

/// The precomposed prime run for `count` marks, repeating the single prime past the precomposed set.
fn prime_marks(count: u8) -> String {
    match count {
        1 => "\u{2032}".to_string(),
        2 => "\u{2033}".to_string(),
        3 => "\u{2034}".to_string(),
        4 => "\u{2057}".to_string(),
        other => "\u{2032}".repeat(usize::from(other)),
    }
}

fn fraction(
    style: FracStyle,
    numerator: &[Atom],
    denominator: &[Atom],
    display: bool,
    depth: usize,
) -> Node {
    let fraction = Node::Element(
        Element::new("mfrac")
            .node(slot(numerator, display, depth))
            .node(slot(denominator, display, depth)),
    );
    match style {
        FracStyle::Default => fraction,
        FracStyle::Display | FracStyle::Text => Node::Element(
            Element::new("mstyle")
                .attr(
                    "displaystyle",
                    if style == FracStyle::Display {
                        "true"
                    } else {
                        "false"
                    },
                )
                .node(fraction),
        ),
    }
}

fn radical(index: Option<&[Atom]>, radicand: &[Atom], display: bool, depth: usize) -> Node {
    match index {
        None => Node::Element(Element::new("msqrt").node(slot(radicand, display, depth))),
        Some(index) => Node::Element(
            Element::new("mroot")
                .node(slot(radicand, display, depth))
                .node(slot(index, display, depth)),
        ),
    }
}

fn accent(name: &str, base: &[Atom], display: bool, depth: usize) -> Node {
    let inner = slot(base, display, depth);
    if name == "underline" {
        return Node::Element(Element::new("munder").node(inner).node(Node::Element(
            Element::new("mo").attr("accent", "true").text("_"),
        )));
    }
    let mark = accent_mark(name);
    Node::Element(Element::new("mover").node(inner).node(Node::Element(
        Element::new("mo").attr("accent", "true").text(mark),
    )))
}

/// The mark an accent command places over its base, defaulting to a macron for an unmapped
/// accent so the construct still renders.
fn accent_mark(name: &str) -> String {
    let mark = match name {
        "hat" | "widehat" => '\u{0302}',
        "tilde" | "widetilde" => '\u{0303}',
        "vec" | "overrightarrow" => '\u{2192}',
        "overleftarrow" => '\u{20D6}',
        "dot" => '\u{0307}',
        "ddot" => '\u{0308}',
        "dddot" => '\u{20DB}',
        "check" => '\u{030C}',
        "breve" => '\u{0306}',
        "acute" => '\u{0301}',
        "grave" => '\u{0300}',
        "mathring" => '\u{030A}',
        "overline" => '\u{00AF}',
        _ => '\u{203E}',
    };
    mark.to_string()
}

fn styled(name: &str, argument: &[Atom], display: bool, depth: usize) -> Node {
    if let Some(notation) = cancel_notation(name) {
        return Node::Element(
            Element::new("menclose")
                .attr("notation", notation)
                .node(slot(argument, display, depth)),
        );
    }
    if name == "boxed" {
        return Node::Element(
            Element::new("menclose")
                .attr("notation", "box")
                .node(slot(argument, display, depth)),
        );
    }
    let mut node = slot(argument, display, depth);
    if let Some(style) = math_style(name) {
        apply_math_style(&mut node, style);
    }
    node
}

/// The `menclose` notation a cancel-family command draws, or `None` for an ordinary styled wrapper.
fn cancel_notation(name: &str) -> Option<&'static str> {
    Some(match name {
        "cancel" => "updiagonalstrike",
        "bcancel" => "downdiagonalstrike",
        "xcancel" => "updiagonalstrike downdiagonalstrike",
        _ => return None,
    })
}

/// A font-variant alphabet a `\math…` command applies to its argument's identifier and number leaves.
#[derive(Clone, Copy)]
enum MathStyle {
    DoubleStruck,
    Script,
    Fraktur,
    Bold,
    SansSerif,
    Monospace,
    Italic,
    Roman,
}

/// The font-variant alphabet a styled-command name selects, or `None` for a wrapper that carries no
/// glyph change of its own (a math-class or presentation wrapper renders its argument transparently).
fn math_style(name: &str) -> Option<MathStyle> {
    Some(match name {
        "mathbb" | "mathds" => MathStyle::DoubleStruck,
        "mathcal" | "mathscr" => MathStyle::Script,
        "mathfrak" => MathStyle::Fraktur,
        "mathbf" => MathStyle::Bold,
        "mathsf" => MathStyle::SansSerif,
        "mathtt" => MathStyle::Monospace,
        "mathit" => MathStyle::Italic,
        "mathrm" | "mathup" => MathStyle::Roman,
        _ => return None,
    })
}

/// Restyle every identifier and number leaf beneath a node into a font-variant alphabet: each glyph
/// is mapped to its styled code point and tagged with the matching `mathvariant`. An operator leaf,
/// and a leaf that already carries a variant, is left as it is, so an inner style wins over an outer.
fn apply_math_style(node: &mut Node, style: MathStyle) {
    let Node::Element(element) = node else {
        return;
    };
    if matches!(element.name, "mi" | "mn") {
        restyle_token(element, style);
        return;
    }
    for child in &mut element.children {
        apply_math_style(child, style);
    }
}

/// Map a token's glyphs into a font-variant alphabet, preserving any explicit inner variant.
fn restyle_token(element: &mut Element, style: MathStyle) {
    if element
        .attributes
        .iter()
        .any(|(key, _)| *key == "mathvariant")
    {
        return;
    }
    let Some(text) = token_text(element) else {
        return;
    };
    let mut glyph = String::new();
    let mut variant: Option<&'static str> = None;
    for ch in text.chars() {
        let (styled, next) = style_char(style, ch);
        if variant.is_some_and(|current| current != next) {
            return;
        }
        variant = Some(next);
        glyph.push_str(&styled);
    }
    if let Some(variant) = variant {
        element.children = vec![Node::Text(glyph)];
        element
            .attributes
            .push(("mathvariant", variant.to_string()));
    }
}

/// The single text run a leaf carries, or `None` if it is empty or holds anything but one text node.
fn token_text(element: &Element) -> Option<String> {
    if element.children.len() != 1 {
        return None;
    }
    match element.children.first() {
        Some(Node::Text(text)) if !text.is_empty() => Some(text.clone()),
        _ => None,
    }
}

/// A character's styled glyph and font variant, keeping the glyph when the alphabet has no replacement.
fn style_char(style: MathStyle, ch: char) -> (String, &'static str) {
    let (glyph, variant) = match style {
        MathStyle::Roman => (None, "normal"),
        MathStyle::DoubleStruck => (
            symbols::styled_letter(symbols::Alphabet::DoubleStruck, ch)
                .or_else(|| symbols::double_struck_special(ch).map(|glyph| glyph.to_string())),
            "double-struck",
        ),
        MathStyle::Script => (
            symbols::styled_letter(symbols::Alphabet::Script, ch),
            "script",
        ),
        MathStyle::Fraktur => (
            symbols::styled_letter(symbols::Alphabet::Fraktur, ch),
            "fraktur",
        ),
        MathStyle::SansSerif => (
            block_glyph(ch, 0x1D5A0, 0x1D5BA, Some(0x1D7E2)),
            "sans-serif",
        ),
        MathStyle::Monospace => (
            block_glyph(ch, 0x1D670, 0x1D68A, Some(0x1D7F6)),
            "monospace",
        ),
        MathStyle::Italic => (italic_glyph(ch), "italic"),
        MathStyle::Bold => {
            return bold_glyph(ch).unwrap_or_else(|| (ch.to_string(), "bold-italic"));
        }
    };
    (glyph.unwrap_or_else(|| ch.to_string()), variant)
}

/// A letter or digit glyph from a contiguous Mathematical Alphanumeric block, given the block's base
/// code points for `A`, `a`, and (where the block styles digits) `0`.
fn block_glyph(ch: char, upper: u32, lower: u32, digit: Option<u32>) -> Option<String> {
    let code = if ch.is_ascii_uppercase() {
        upper + (ch as u32 - 'A' as u32)
    } else if ch.is_ascii_lowercase() {
        lower + (ch as u32 - 'a' as u32)
    } else if ch.is_ascii_digit() {
        digit? + (ch as u32 - '0' as u32)
    } else {
        return None;
    };
    char::from_u32(code).map(|c| c.to_string())
}

/// The italic form of a Latin or Greek letter, including the separate Planck-constant glyph for `h`.
fn italic_glyph(ch: char) -> Option<String> {
    if ch == 'h' {
        return Some('\u{210E}'.to_string());
    }
    block_glyph(ch, 0x1D434, 0x1D44E, None).or_else(|| greek_glyph(ch, 0x1D6E2, 0x1D6FC))
}

/// The bold form of a character: capitals in Greek and digits stay upright; other letters use bold italic.
fn bold_glyph(ch: char) -> Option<(String, &'static str)> {
    if ch.is_ascii_alphabetic() {
        return block_glyph(ch, 0x1D468, 0x1D482, None).map(|g| (g, "bold-italic"));
    }
    if ch.is_ascii_digit() {
        return block_glyph(ch, 0, 0, Some(0x1D7CE)).map(|g| (g, "bold"));
    }
    greek_glyph(ch, 0x1D6A8, 0x1D736).map(|glyph| {
        let variant = if matches!(ch, '\u{0391}'..='\u{03A9}') {
            "bold"
        } else {
            "bold-italic"
        };
        (glyph, variant)
    })
}

/// Map a Greek letter to the given uppercase and lowercase mathematical alphabet blocks.
fn greek_glyph(ch: char, uppercase: u32, lowercase: u32) -> Option<String> {
    let code = ch as u32;
    let mapped = if (0x391..=0x3A9).contains(&code) {
        uppercase + (code - 0x391)
    } else if (0x3B1..=0x3C9).contains(&code) {
        lowercase + (code - 0x3B1)
    } else if ch == '∂' {
        lowercase + 25
    } else {
        return None;
    };
    char::from_u32(mapped).map(|c| c.to_string())
}

fn text(name: &str, pieces: &[TextPiece], depth: usize) -> Node {
    let tag = if matches!(name, "operatorname" | "operatorname*") {
        "mi"
    } else {
        "mtext"
    };
    let variant = match name {
        "textbf" => "bold",
        "textit" => "italic",
        "texttt" => "monospace",
        "textsf" => "sans-serif",
        _ => "normal",
    };
    let mut nodes = Vec::new();
    let mut run = String::new();
    for piece in pieces {
        match piece {
            TextPiece::Run(literal) => {
                run.extend(literal.chars().map(|ch| text_glyph(variant, ch)));
            }
            TextPiece::Space(space) => run.push(space.codepoint()),
            // An embedded `$…$` renders as math, splicing between the literal runs on either side.
            TextPiece::Math(atoms) => {
                if !run.is_empty() {
                    nodes.push(text_run(tag, std::mem::take(&mut run), variant));
                }
                nodes.append(&mut lower_seq(atoms, false, depth + 1));
            }
        }
    }
    if nodes.is_empty() || !run.is_empty() {
        nodes.push(text_run(tag, run, variant));
    }
    group(nodes)
}

/// A text character in a text wrapper's font variant, kept as is where the alphabet has no styled
/// form.
fn text_glyph(variant: &str, ch: char) -> char {
    let styled = match variant {
        "bold" => block_glyph(ch, 0x1D400, 0x1D41A, Some(0x1D7CE))
            .or_else(|| greek_glyph(ch, 0x1D6A8, 0x1D6C2)),
        "italic" => italic_glyph(ch),
        "monospace" => block_glyph(ch, 0x1D670, 0x1D68A, Some(0x1D7F6)),
        "sans-serif" => block_glyph(ch, 0x1D5A0, 0x1D5BA, Some(0x1D7E2)),
        _ => None,
    };
    styled.and_then(|glyph| glyph.chars().next()).unwrap_or(ch)
}

/// A literal text run in the given font variant. An `mtext` run that starts or ends with a space is
/// grouped with a fixed-width space on that side.
fn text_run(tag: &'static str, content: String, variant: &'static str) -> Node {
    // MathML trims edge whitespace from token content, so only an mspace keeps the gap.
    let lead = tag == "mtext" && content.starts_with(' ');
    let trail = tag == "mtext" && content.ends_with(' ');
    let element = Element::new(tag).text(content).attr("mathvariant", variant);
    if !lead && !trail {
        return Node::Element(element);
    }
    let space = || Node::Element(Element::new("mspace").attr("width", "0.333em"));
    let mut row = Element::new("mrow");
    if lead {
        row = row.node(space());
    }
    row = row.node(Node::Element(element));
    if trail {
        row = row.node(space());
    }
    Node::Element(row)
}

#[cfg(all(test, feature = "odt"))]
mod tests;
