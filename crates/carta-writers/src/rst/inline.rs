//! Inline rendering for the reStructuredText writer: tokens, phrase markup, links, images, and escaping.

use carta_ast::{Attr, Block, Inline, QuoteType, Target, Text, to_plain_text};

use crate::common::{
    Piece, ascii_punctuation, clean_prefix_len, indent_block, is_known_scheme, is_valid_uri,
    label_escapes_to, quote_marks, term_lines,
};

use super::block::dimension_options;
use super::{State, is_tex};

/// An inline-rendering unit: an unbreakable text run carrying whether each of its edges is RST markup
/// (so that edge may need a `\ ` separator from an abutting run), a breakable space, a soft line break
/// from the source, or a forced line break. A word that only opens markup (e.g. `*one`) has a markup
/// leading edge but a plain trailing edge, so the two edges are tracked separately.
#[derive(Debug, Clone)]
pub(super) enum Token {
    Word {
        text: Text,
        lead_complex: bool,
        trail_complex: bool,
        lead: char,
    },
    /// A zero-width boundary that prints nothing but, like markup, needs a `\ ` separator when it
    /// meets adjacent markup (a raw inline whose target format is not being emitted).
    Marker,
    /// The start of a group (a span, citation, note, or raw RST passage) that neighbouring markup
    /// meets as one opaque unit, so it is parted from such markup whatever its edge character is.
    /// `complex` tells whether the group itself counts as markup toward its neighbours.
    Open {
        complex: bool,
    },
    /// The end of a group started by [`Token::Open`].
    Close {
        complex: bool,
    },
    Space,
    /// A breakable space originating from a soft line break in the source, distinct from a plain
    /// space so the fill engine can preserve the break when asked to.
    Soft,
    Hard,
}

/// Build a markup or plain word whose separator-boundary character is the first character of its
/// rendered text. Escaped plain text uses [`plain_word`] instead, since escaping can prepend a
/// backslash that is not the character RST would actually see.
fn word(text: String, complex: bool) -> Token {
    edge_word(text, complex, complex)
}

/// Build a word whose leading and trailing edges may carry markup independently. A boundary word that
/// only opens markup marks its leading edge complex and its trailing edge plain, and vice versa, so an
/// interior word abutting it on the plain side is not parted by a spurious `\ ` separator.
fn edge_word(text: impl Into<Text>, lead_complex: bool, trail_complex: bool) -> Token {
    let text = text.into();
    let lead = text.chars().next().unwrap_or('\0');
    Token::Word {
        text,
        lead_complex,
        trail_complex,
        lead,
    }
}

fn is_word_token(token: &Token) -> bool {
    matches!(token, Token::Word { .. })
}

fn is_visible_word(token: &Token) -> bool {
    matches!(token, Token::Word { text, .. } if !text.is_empty())
}

fn is_empty_word(token: &Token) -> bool {
    matches!(token, Token::Word { text, .. } if text.is_empty())
}

/// Remove the spaces and line breaks at each edge of `body`, past words that print nothing and the
/// edges of groups, and return the leading and the trailing ones in their order.
fn strip_edges(body: &mut Vec<Token>) -> (Vec<Token>, Vec<Token>) {
    let is_break = |token: &Token| matches!(token, Token::Space | Token::Soft | Token::Hard);
    let start = body
        .iter()
        .position(|token| !is_blank(token))
        .unwrap_or(body.len());
    let end = body
        .iter()
        .rposition(|token| !is_blank(token))
        .map_or(start, |last| last + 1);
    let trail = body.drain(end..).filter(is_break).collect();
    let lead = body.drain(..start).filter(is_break).collect();
    (lead, trail)
}

/// Whether a token prints no text: a word that prints nothing, a space or line break, or the edge
/// of a group.
fn is_blank(token: &Token) -> bool {
    is_empty_word(token)
        || matches!(
            token,
            Token::Space | Token::Soft | Token::Hard | Token::Open { .. } | Token::Close { .. }
        )
}

fn is_empty_str(inline: &Inline) -> bool {
    matches!(inline, Inline::Str(text) if text.is_empty())
}

/// Wrap `tokens` in a group's edges.
fn group(tokens: Vec<Token>, complex: bool, out: &mut Vec<Token>) {
    out.push(Token::Open { complex });
    out.extend(tokens);
    out.push(Token::Close { complex });
}

/// Whether an inline other than a span counts as markup toward its neighbours: phrase markup, code,
/// math, a link, or an image does.
fn is_markup(inline: &Inline) -> bool {
    matches!(
        inline,
        Inline::Emph(_)
            | Inline::Underline(_)
            | Inline::Strong(_)
            | Inline::Strikeout(_)
            | Inline::Superscript(_)
            | Inline::Subscript(_)
            | Inline::SmallCaps(_)
            | Inline::Code(..)
            | Inline::Math(..)
            | Inline::Link(..)
            | Inline::Image(..)
    )
}

/// Whether an inline sequence yields any visible output. An empty string and a breaking space
/// render to nothing, as does a formatting wrapper around blank content; anything else (a
/// non-empty string, a hard break, code, math, media, or a nested link) is content. A link or
/// image whose target and title are empty is dropped entirely when its label is blank, since there
/// is then nothing to anchor a reference to.
fn renders_visible(inlines: &[Inline]) -> bool {
    inlines.iter().any(|inline| match inline {
        Inline::Str(text) => !text.is_empty(),
        Inline::Space | Inline::SoftBreak => false,
        Inline::Emph(children)
        | Inline::Underline(children)
        | Inline::Strong(children)
        | Inline::SmallCaps(children)
        | Inline::Span(_, children)
        | Inline::Cite(_, children) => renders_visible(children),
        _ => true,
    })
}

impl State {
    /// Render a definition-list term on one line.
    /// Adjacent markup boundaries take `\ ` separators. A forced line break stays a real newline,
    /// so a term that spans lines stays split across them, while a soft break is a space under
    /// every wrap mode.
    pub(super) fn term_line(&mut self, inlines: &[Inline]) -> String {
        let pieces = to_pieces(self.tokens_nested(inlines, false));
        term_lines(&pieces, false)
    }

    /// Render caption text: a run of spaces is one space, and no line ends in one. A forced break
    /// starts a new line when `keep_breaks` is set and counts as a space otherwise; a break that
    /// would leave an empty line, or end the text, is dropped, and no line after it opens with a
    /// space.
    pub(super) fn caption_text(&mut self, inlines: &[Inline], keep_breaks: bool) -> String {
        let mut out = String::new();
        // Whether a space just went out or a forced break opened the line.
        let mut spaced = false;
        for piece in to_pieces(self.tokens_nested(inlines, false)) {
            match piece {
                Piece::Text(text) => {
                    spaced &= text.is_empty();
                    out.push_str(&text);
                }
                Piece::LineStart(_) => {}
                Piece::Hard if keep_breaks => {
                    out.truncate(out.trim_end_matches(' ').len());
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                    spaced = true;
                }
                Piece::Space | Piece::Soft | Piece::Hard => {
                    if !spaced {
                        out.push(' ');
                    }
                    spaced = true;
                }
            }
        }
        out.truncate(out.trim_end_matches([' ', '\n']).len());
        out
    }

    fn flat_nested(&mut self, inlines: &[Inline], in_emphasis: bool) -> String {
        flatten(self.tokens_nested(inlines, in_emphasis))
    }

    pub(super) fn tokens(&mut self, inlines: &[Inline]) -> Vec<Token> {
        self.tokens_nested(inlines, false)
    }

    fn tokens_nested(&mut self, inlines: &[Inline], in_emphasis: bool) -> Vec<Token> {
        let mut out = Vec::new();
        for inline in inlines {
            self.token(inline, in_emphasis, &mut out);
        }
        out
    }

    /// Render one inline. `in_emphasis` is set when the surrounding context is already an emphasis,
    /// strong, or similar phrase markup: RST cannot nest such markup, so a nested member of that
    /// family contributes its content as plain text rather than reopening markers.
    fn token(&mut self, inline: &Inline, in_emphasis: bool, out: &mut Vec<Token>) {
        match inline {
            Inline::Str(text) => out.push(Token::Word {
                text: escape(text, self.smart),
                lead_complex: false,
                trail_complex: false,
                lead: text.chars().next().unwrap_or('\0'),
            }),
            Inline::Space => out.push(Token::Space),
            Inline::SoftBreak => out.push(Token::Soft),
            Inline::LineBreak => out.push(Token::Hard),
            Inline::Emph(inlines) | Inline::Underline(inlines) => {
                self.phrase(inlines, in_emphasis, "*", "*", PhraseKind::Emph, out);
            }
            Inline::Strong(inlines) => {
                self.phrase(inlines, in_emphasis, "**", "**", PhraseKind::Strong, out);
            }
            Inline::Strikeout(inlines) => {
                self.leaf(inlines, (!in_emphasis).then_some(("[STRIKEOUT:", "]")), out);
            }
            Inline::Superscript(inlines) => {
                self.leaf(inlines, (!in_emphasis).then_some((":sup:`", "`")), out);
            }
            Inline::Subscript(inlines) => {
                self.leaf(inlines, (!in_emphasis).then_some((":sub:`", "`")), out);
            }
            Inline::SmallCaps(inlines) => self.leaf(inlines, None, out),
            Inline::Quoted(kind, inlines) => {
                let (open, close) = if self.smart {
                    match kind {
                        QuoteType::SingleQuote => ('\'', '\''),
                        QuoteType::DoubleQuote => ('"', '"'),
                    }
                } else {
                    quote_marks(kind)
                };
                // Quote marks part their content from the enclosing phrase, so it takes markup again.
                let body = self.tokens_nested(inlines, false);
                enclose(body, &open.to_string(), &close.to_string(), false, out);
            }
            Inline::Cite(_, inlines) => group(self.tokens_nested(inlines, in_emphasis), false, out),
            Inline::Span(attr, inlines) => self.span(attr, inlines, in_emphasis, out),
            Inline::Code(_, text) => {
                // Inline literals may not open or close with whitespace.
                let trimmed = text.trim_matches([' ', '\t', '\n', '\r']);
                let rendered = if trimmed.is_empty() {
                    "````".to_owned()
                } else if trimmed.contains('`') {
                    literal_role(trimmed)
                } else {
                    format!("``{trimmed}``")
                };
                out.push(word(rendered, true));
            }
            Inline::Math(_, tex) => out.push(word(format!(":math:`{tex}`"), true)),
            Inline::RawInline(format, text) => {
                if format.0.eq_ignore_ascii_case("rst") {
                    group(vec![word(text.to_string(), false)], false, out);
                } else if is_tex(format) {
                    out.push(word(format!(":raw-latex:`{text}`"), true));
                } else {
                    out.push(Token::Marker);
                }
            }
            Inline::Link(_, label, target) => self.link(label, target, out),
            Inline::Image(attr, alt, target) => {
                if in_emphasis {
                    self.leaf(alt, None, out);
                } else {
                    self.image(attr, alt, target, None, out);
                }
            }
            Inline::Note(blocks) => self.note(blocks, out),
        }
    }

    /// Render a span as a group that counts as markup when its first inline does. One carrying a
    /// `role` attribute becomes interpreted text in that role, its content stripped of phrase
    /// markup, unless it already sits inside phrase markup; a span whose only class is `mark`
    /// becomes a `:mark:` role. Any other span, whatever its classes and key-value attributes,
    /// contributes its content as is, as does a role or mark span whose content prints no text. A
    /// span holding nothing renders nothing.
    fn span(&mut self, attr: &Attr, inlines: &[Inline], in_emphasis: bool, out: &mut Vec<Token>) {
        if !attr.id.is_empty() {
            self.targets.push(attr.id.to_string());
        }
        let role = attr.attributes.iter().find(|(key, _)| key == "role");
        let as_role = role.filter(|_| !in_emphasis);
        let body = self.tokens_nested(inlines, as_role.is_some() || in_emphasis);
        let first_rendered = body
            .iter()
            .find(|token| is_visible_word(token) || !is_word_token(token));
        let holds_nothing = first_rendered.is_none()
            && inlines
                .iter()
                .all(|inline| matches!(inline, Inline::Str(_) | Inline::Span(..)));
        if holds_nothing {
            return;
        }
        // A nested span has already told its own standing through the edge it opened with.
        let complex = role.is_none()
            && match inlines.iter().find(|inline| !is_empty_str(inline)) {
                Some(Inline::Span(..)) => {
                    matches!(first_rendered, Some(Token::Open { complex: true }))
                }
                Some(first) => is_markup(first),
                None => false,
            };
        let mut wrapped = Vec::new();
        if body.iter().all(is_blank) {
            wrapped = body;
        } else if let Some((_, role)) = as_role {
            wrap_run(body, &format!(":{role}:`"), "`", &mut wrapped);
        } else if attr.id.is_empty()
            && matches!(attr.classes.as_slice(), [class] if class == "mark")
        {
            wrap_run(body, ":mark:`", "`", &mut wrapped);
        } else {
            wrapped = body;
        }
        group(wrapped, complex, out);
    }

    /// Render emphasis or strong. Inside an existing phrase the markers are dropped and the content
    /// rendered inline. Otherwise the content is wrapped in the open/close markers; a child that
    /// cannot sit inside those markers (a link, or a strong span inside an emphasis) interrupts the
    /// run, closing the markers, rendering on its own, then reopening for the remainder.
    fn phrase(
        &mut self,
        inlines: &[Inline],
        in_emphasis: bool,
        open: &str,
        close: &str,
        kind: PhraseKind,
        out: &mut Vec<Token>,
    ) {
        // Inside an existing phrase the markers fall away, but breakout splitting stays in force.
        let (open, close) = if in_emphasis { ("", "") } else { (open, close) };
        let breakouts: Vec<usize> = inlines
            .iter()
            .enumerate()
            .filter(|(_, child)| breaks_out(child, kind))
            .map(|(index, _)| index)
            .collect();
        if breakouts.is_empty() {
            self.flush_phrase(inlines, open, close, out, false, false);
            return;
        }
        let mut run_start = 0;
        for (position, &index) in breakouts.iter().enumerate() {
            let segment = inlines.get(run_start..index).unwrap_or(&[]);
            self.flush_phrase(segment, open, close, out, position > 0, true);
            if let Some(child) = inlines.get(index) {
                self.token(child, in_emphasis, out);
            }
            run_start = index + 1;
        }
        let segment = inlines.get(run_start..).unwrap_or(&[]);
        self.flush_phrase(segment, open, close, out, true, false);
    }

    /// Render super/subscript, strikeout, small caps, or an image inside phrase markup, whose content
    /// takes no nested markup. Spaces and line breaks at each edge move outside, since markup may not
    /// open or close with whitespace. The rest is wrapped in `markers`; without them it stays a unit
    /// that abutting text is parted from as from markup. Content left empty renders nothing; the rest
    /// stays breakable.
    fn leaf(&mut self, inlines: &[Inline], markers: Option<(&str, &str)>, out: &mut Vec<Token>) {
        // Spaces that nested markup moved out of itself count as this content's edges.
        let mut body = self.tokens_nested(inlines, true);
        let (lead, trail) = strip_edges(&mut body);
        out.extend(lead);
        if !body.iter().all(is_empty_word) {
            match markers {
                Some((open, close)) => enclose(body, open, close, true, out),
                None => group(body, true, out),
            }
        }
        out.extend(trail);
    }

    /// Wrap one uninterrupted run of phrase content in its markers, keeping any leading or trailing
    /// whitespace outside the markers (RST markup may not be padded by spaces on the inside). When the
    /// run abuts a broken-out child, a `\ ` null separator is placed just inside the marker on that
    /// side; an otherwise empty run between two such children collapses to a single `*\ *` placeholder.
    fn flush_phrase(
        &mut self,
        segment: &[Inline],
        open: &str,
        close: &str,
        out: &mut Vec<Token>,
        lead_break: bool,
        trail_break: bool,
    ) {
        let Some(split) = split_run(segment, lead_break, trail_break) else {
            if segment.is_empty() && lead_break && trail_break {
                out.push(word(format!("{open}\\ {close}"), true));
            } else {
                for inline in segment {
                    self.token(inline, true, out);
                }
            }
            return;
        };
        for inline in split.lead {
            if lead_break && matches!(inline, Inline::SoftBreak | Inline::LineBreak) {
                continue;
            }
            self.token(inline, true, out);
        }
        // Attach markers to edge words but retain internal wrap points.
        let opening = format!("{open}{}", split.lead_sep);
        let closing = format!("{}{close}", split.trail_sep);
        let body = self.tokens_nested(split.middle, true);
        // Blank content takes no markers, and content without markers stays as it is.
        let bare = open.is_empty() && !body.iter().any(is_visible_word);
        if bare || body.iter().all(is_blank) {
            out.extend(body);
        } else {
            wrap_run(body, &opening, &closing, out);
        }
        for inline in split.trail {
            if trail_break && matches!(inline, Inline::SoftBreak | Inline::LineBreak) {
                continue;
            }
            self.token(inline, true, out);
        }
    }

    fn link(&mut self, label: &[Inline], target: &Target, out: &mut Vec<Token>) {
        let plain = to_plain_text(label);
        if target.url.is_empty() && target.title.is_empty() && !renders_visible(label) {
            return;
        }
        if let [Inline::Image(attr, alt, image_target)] = label {
            self.image(attr, alt, image_target, Some(&target.url), out);
            return;
        }
        if let Some(address) = target.url.strip_prefix("mailto:")
            && label_escapes_to(&plain, address)
            && is_valid_uri(&target.url, true)
        {
            out.push(word(address.to_owned(), true));
            return;
        }
        if label_escapes_to(&plain, &target.url) && is_standalone_uri(&target.url) {
            out.push(word(target.url.to_string(), true));
            return;
        }
        // Render labels once to prevent exponential work in nested links.
        let breakouts: Vec<usize> = label
            .iter()
            .enumerate()
            .filter(|(_, child)| matches!(child, Inline::Link(..)))
            .map(|(index, _)| index)
            .collect();
        let mut rendered = Vec::new();
        if breakouts.is_empty() {
            self.link_run(label, target, [false, false], &mut rendered);
        } else {
            let mut run_start = 0;
            for &index in &breakouts {
                let segment = label.get(run_start..index).unwrap_or(&[]);
                self.link_run(segment, target, [run_start > 0, true], &mut rendered);
                if let Some(child) = label.get(index) {
                    self.token(child, true, &mut rendered);
                }
                run_start = index + 1;
            }
            let segment = label.get(run_start..).unwrap_or(&[]);
            self.link_run(segment, target, [true, false], &mut rendered);
        }
        if rendered.iter().any(is_word_token) {
            out.extend(rendered);
        } else {
            out.push(word(format!("` <{}>`__", target.url), true));
        }
    }

    /// Render one run of link label that holds no nested link, wrapping it as `` `text <url>`__ `` with
    /// the label words left breakable so the fill engine may wrap between them. `after_link` and
    /// `before_link` tell whether a nested link precedes and follows the run: on such an edge a soft
    /// break is dropped and text that could not border the link's markup gets a `\ ` separator inside
    /// the label, which alone fills a run between two nested links. Any other empty run renders
    /// nothing.
    fn link_run(
        &mut self,
        label: &[Inline],
        target: &Target,
        [after_link, before_link]: [bool; 2],
        out: &mut Vec<Token>,
    ) {
        let suffix = format!(" <{}>`__", target.url);
        let lead_sep = after_link
            && label
                .iter()
                .find(|inline| !is_empty_str(inline))
                .is_some_and(|first| !admits_markup_end(first));
        let trail_sep = before_link
            && label
                .iter()
                .rfind(|inline| !is_empty_str(inline))
                .is_some_and(|last| !admits_markup_start(last));
        // A soft break beside a nested link takes the spaces next to it along.
        let blank = |inline: &Inline| matches!(inline, Inline::Space | Inline::SoftBreak);
        let mut label = label;
        if after_link && matches!(label.first(), Some(Inline::SoftBreak)) {
            let start = label.iter().position(|inline| !blank(inline));
            label = label.get(start.unwrap_or(label.len())..).unwrap_or(&[]);
        }
        if before_link && matches!(label.last(), Some(Inline::SoftBreak)) {
            let end = label.iter().rposition(|inline| !blank(inline));
            label = label.get(..end.map_or(0, |last| last + 1)).unwrap_or(&[]);
        }
        let mut label_tokens = self.tokens_nested(label, true);
        trim_group_edges(&mut label_tokens, true);
        let Some(first) = label_tokens.iter().position(is_visible_word) else {
            if after_link && before_link {
                out.push(word(format!("`\\ {suffix}"), true));
            }
            return;
        };
        let opening = if lead_sep { "`\\ " } else { "`" };
        let suffix = if trail_sep {
            format!("\\ {suffix}")
        } else {
            suffix
        };
        let last = label_tokens
            .iter()
            .rposition(is_visible_word)
            .unwrap_or(first);
        for (index, token) in label_tokens.into_iter().enumerate() {
            match token {
                Token::Word { text, .. } if index == first && index == last => {
                    out.push(edge_word(format!("{opening}{text}{suffix}"), true, true));
                }
                Token::Word {
                    text,
                    trail_complex,
                    ..
                } if index == first => {
                    out.push(edge_word(format!("{opening}{text}"), true, trail_complex));
                }
                Token::Word {
                    text,
                    lead_complex,
                    lead,
                    ..
                } if index == last => out.push(Token::Word {
                    text: format!("{text}{suffix}").into(),
                    lead_complex,
                    trail_complex: true,
                    lead,
                }),
                other => out.push(other),
            }
        }
    }

    /// Render an image. A link nested in the alt text cannot live inside a substitution, so it
    /// interrupts the run: the alt splits around each link, each surrounding run becomes its own image
    /// substitution, and the link renders inline between the references.
    fn image(
        &mut self,
        attr: &Attr,
        alt: &[Inline],
        target: &Target,
        link: Option<&str>,
        out: &mut Vec<Token>,
    ) {
        if link.is_none()
            && target.url.is_empty()
            && target.title.is_empty()
            && !renders_visible(alt)
        {
            return;
        }
        let breakouts: Vec<usize> = alt
            .iter()
            .enumerate()
            .filter(|(_, child)| matches!(child, Inline::Link(..)))
            .map(|(index, _)| index)
            .collect();
        if breakouts.is_empty() {
            // A substitution name cannot nest phrase markup or open or close with a space.
            let candidate = self.flat_nested(alt, true).trim_matches(' ').to_owned();
            let name = self.substitution_name(candidate);
            self.register_image(attr, &name, target, link, out);
            return;
        }
        let mut run_start = 0;
        for (position, &index) in breakouts.iter().enumerate() {
            let segment = alt.get(run_start..index).unwrap_or(&[]);
            self.image_run(attr, segment, target, out, position > 0, true);
            if let Some(child) = alt.get(index) {
                self.token(child, false, out);
            }
            run_start = index + 1;
        }
        let segment = alt.get(run_start..).unwrap_or(&[]);
        self.image_run(attr, segment, target, out, true, false);
    }

    /// Emit one run of alt text sitting beside a broken-out link as its own image substitution. Spaces
    /// at the run's edge stay outside the reference; where the run abuts the link without a space, a
    /// `\ ` null separator is folded into the substitution name so the reference reads cleanly.
    fn image_run(
        &mut self,
        attr: &Attr,
        segment: &[Inline],
        target: &Target,
        out: &mut Vec<Token>,
        lead_break: bool,
        trail_break: bool,
    ) {
        let Some(split) = split_run(segment, lead_break, trail_break) else {
            for inline in segment {
                self.token(inline, false, out);
            }
            return;
        };
        for inline in split.lead {
            self.token(inline, false, out);
        }
        let candidate = format!("{}{}{}", split.lead_sep, split.plain, split.trail_sep);
        let name = self.substitution_name(candidate);
        self.register_image(attr, &name, target, None, out);
        for inline in split.trail {
            self.token(inline, false, out);
        }
    }

    /// The substitution name for an image labelled `plain`: its own label when that is non-empty and
    /// not already taken, otherwise a generated `image`-plus-counter name. The counter advances on
    /// every fallback, so an empty or repeated label always yields a fresh name.
    pub(super) fn substitution_name(&mut self, plain: String) -> String {
        let name = if plain.is_empty() || self.used_names.contains(&plain) {
            self.fallback_count += 1;
            format!("image{}", self.fallback_count)
        } else {
            plain
        };
        self.used_names.push(name.clone());
        name
    }

    fn register_image(
        &mut self,
        attr: &Attr,
        name: &str,
        target: &Target,
        link: Option<&str>,
        out: &mut Vec<Token>,
    ) {
        let mut definition = format!(".. |{name}| image:: {}", target.url);
        for option in dimension_options(attr) {
            definition.push_str("\n   ");
            definition.push_str(&option);
        }
        if !attr.classes.is_empty() {
            definition.push_str("\n   :class: ");
            definition.push_str(&attr.classes.join(" "));
        }
        if let Some(url) = link {
            definition.push_str("\n   :target: ");
            definition.push_str(url);
        }
        self.substitutions.push(definition);
        out.push(word(format!("|{name}|"), true));
    }

    fn note(&mut self, blocks: &[Block], out: &mut Vec<Token>) {
        let index = self.footnotes.len();
        self.footnotes.push(String::new());
        let number = self.note_order.reserve(index);
        let caption_depth = std::mem::take(&mut self.caption_depth);
        let blank_tail = self.blank_tail;
        let outer = self.note_order.enter(index);
        let laid = self.blocks_led(blocks, self.width.saturating_sub(3), false, false);
        self.note_order.leave(outer);
        self.caption_depth = caption_depth;
        self.blank_tail = blank_tail;
        let entry = if laid.text.is_empty() {
            format!(".. [{number}]")
        } else {
            let gap = if laid.apart { "\n" } else { "" };
            format!(
                ".. [{number}]\n{gap}{}",
                indent_block(&laid.text, "   ", "   ")
            )
        };
        if let Some(slot) = self.footnotes.get_mut(index) {
            *slot = entry;
        }
        group(vec![word(format!(" [{number}]_"), false)], false, out);
    }
}

/// Build the piece stream for the fill engine from inline tokens, inserting a `\ ` separator between
/// adjacent markup boundaries that RST would not otherwise recognize. Two edges are tracked: the
/// neighbour each run meets as a sibling, where a group is opaque, and the text actually written
/// before it, so a markup delimiter inside a group is still parted from the text beyond it.
pub(super) fn to_pieces(tokens: Vec<Token>) -> Vec<Piece> {
    let mut out = Vec::new();
    let mut sibling: Option<(bool, char)> = None;
    let mut written: Option<(bool, char)> = None;
    let separate = |out: &mut Vec<Piece>, written: &mut Option<(bool, char)>| {
        out.push(Piece::text("\\ "));
        *written = None;
    };
    for token in tokens {
        match token {
            Token::Word {
                text,
                lead_complex,
                trail_complex,
                lead,
            } => {
                let (Some(first), Some(last)) = (text.chars().next(), text.chars().last()) else {
                    continue;
                };
                if sibling.is_some_and(|(complex, previous)| {
                    separator_needed(complex, previous, lead_complex, lead)
                }) || written.is_some_and(|(markup, previous)| {
                    markup_separator_needed(markup, previous, lead_complex, first)
                }) {
                    separate(&mut out, &mut written);
                }
                out.push(Piece::text(text));
                sibling = Some((trail_complex, last));
                written = Some((trail_complex, last));
            }
            Token::Open { complex } => {
                if sibling.is_some_and(|(previous_complex, previous)| {
                    previous_complex || (complex && !is_safe_preceder(previous))
                }) {
                    separate(&mut out, &mut written);
                }
                sibling = None;
            }
            Token::Close { complex } => sibling = Some((complex, OPAQUE_BOUNDARY)),
            Token::Marker => {
                if sibling.is_some_and(|(previous_complex, _)| previous_complex) {
                    separate(&mut out, &mut written);
                }
                sibling = Some((false, OPAQUE_BOUNDARY));
            }
            Token::Space => {
                out.push(Piece::Space);
                sibling = None;
                written = None;
            }
            Token::Soft => {
                out.push(Piece::Soft);
                sibling = None;
                written = None;
            }
            Token::Hard => {
                out.push(Piece::Hard);
                sibling = None;
                written = None;
            }
        }
    }
    out
}

/// Emit `body` wrapped in `opening`/`closing` markup while keeping its internal spaces breakable: the
/// opening fuses to the first word token and the closing to the last, so a long run reflows with the
/// markup anchored to its boundary words, and edge spaces stay outside. A body with no word token
/// collapses to a single flattened word carrying both delimiters.
fn wrap_run(mut body: Vec<Token>, opening: &str, closing: &str, out: &mut Vec<Token>) {
    trim_group_edges(&mut body, true);
    let first = body.iter().position(is_visible_word);
    let last = body.iter().rposition(is_visible_word);
    match (first, last) {
        (Some(first), Some(last)) => {
            for (index, token) in body.into_iter().enumerate() {
                match token {
                    Token::Word { text, .. } if index == first && index == last => {
                        out.push(word(format!("{opening}{text}{closing}"), true));
                    }
                    Token::Word {
                        text,
                        trail_complex,
                        ..
                    } if index == first => {
                        out.push(edge_word(format!("{opening}{text}"), true, trail_complex));
                    }
                    Token::Word {
                        text,
                        lead_complex,
                        lead,
                        ..
                    } if index == last => out.push(Token::Word {
                        text: format!("{text}{closing}").into(),
                        lead_complex,
                        trail_complex: true,
                        lead,
                    }),
                    other => out.push(other),
                }
            }
        }
        _ => out.push(word(format!("{opening}{}{closing}", flatten(body)), true)),
    }
}

/// Drop the group edges, and with `markers` also the markers, before a body's first visible word and
/// after its last: these border the delimiters wrapped around the body, not a neighbouring run.
/// Delimiters fused to the edge words take their place; a standalone delimiter keeps the markers.
fn trim_group_edges(body: &mut Vec<Token>, markers: bool) {
    let edge = |token: &Token| {
        matches!(token, Token::Open { .. } | Token::Close { .. })
            || (markers && matches!(token, Token::Marker))
    };
    let first = body.iter().position(is_visible_word).unwrap_or(body.len());
    let last = body.iter().rposition(is_visible_word).unwrap_or(0);
    let mut index = 0;
    body.retain(|token| {
        let outside = index < first || index > last;
        index += 1;
        !(outside && edge(token))
    });
}

/// Emit `body` between `opening` and `closing` delimiters, keeping every token of it, edge spaces
/// and breaks included, inside them: a delimiter fuses to an edge word and otherwise stands as its
/// own word. `complex` marks the delimiters as markup (so neighbouring text is parted by a `\ `
/// separator); smart-quote glyphs are plain text and pass `false`.
fn enclose(
    mut body: Vec<Token>,
    opening: &str,
    closing: &str,
    complex: bool,
    out: &mut Vec<Token>,
) {
    trim_group_edges(&mut body, false);
    let last = body.len().saturating_sub(1);
    let fuse_open = matches!(body.first(), Some(Token::Word { .. }));
    let fuse_close = matches!(body.last(), Some(Token::Word { .. }));
    if !fuse_open {
        out.push(edge_word(opening, complex, false));
    }
    for (index, token) in body.into_iter().enumerate() {
        let opens = index == 0 && fuse_open;
        let closes = index == last && fuse_close;
        match token {
            Token::Word {
                text,
                lead_complex,
                trail_complex,
                lead,
            } if opens || closes => {
                let (prefix, lead) = if opens {
                    (opening, opening.chars().next().unwrap_or(lead))
                } else {
                    ("", lead)
                };
                let suffix = if closes { closing } else { "" };
                out.push(Token::Word {
                    text: format!("{prefix}{text}{suffix}").into(),
                    lead_complex: if opens { complex } else { lead_complex },
                    trail_complex: if closes { complex } else { trail_complex },
                    lead,
                });
            }
            other => out.push(other),
        }
    }
    if !fuse_close {
        out.push(edge_word(closing, false, complex));
    }
}

/// Flatten inline tokens to a single line: spaces and forced breaks become one space, with the same
/// `\ ` separators [`to_pieces`] inserts between adjacent markup boundaries.
pub(super) fn flatten(tokens: Vec<Token>) -> String {
    let mut out = String::new();
    for piece in to_pieces(tokens) {
        match piece {
            Piece::Text(text) => out.push_str(&text),
            Piece::LineStart(_) => {}
            Piece::Space | Piece::Soft | Piece::Hard => out.push(' '),
        }
    }
    out
}

/// The boundary character a [`Token::Marker`] or a closed group presents to a following run: a value
/// that is neither a safe follower nor a safe preceder, so adjacent markup is always separated from
/// it.
const OPAQUE_BOUNDARY: char = '\0';

/// Whether a `\ ` separator is needed between two adjacent inline runs: a markup run meeting a
/// character that cannot legally follow it, or one preceded by a character that cannot legally
/// precede it.
fn separator_needed(
    previous_trail_complex: bool,
    previous_last: char,
    current_lead_complex: bool,
    current_first: char,
) -> bool {
    (previous_trail_complex && !is_safe_follower(current_first))
        || (current_lead_complex && !is_safe_preceder(previous_last))
}

/// Whether text written side by side needs a `\ ` separator for RST to recognize its markup: an
/// end-string must be followed by a bordering character, and a start-string after plain text must
/// be preceded by one. Right after an end-string, a start-string needs nothing more.
fn markup_separator_needed(
    previous_markup: bool,
    previous_last: char,
    current_markup: bool,
    current_first: char,
) -> bool {
    if previous_markup {
        !is_safe_follower(current_first) && !borders_as_punctuation(current_first, true)
    } else {
        current_markup
            && !is_safe_preceder(previous_last)
            && !borders_as_punctuation(previous_last, false)
    }
}

/// Whether `ch` is non-ASCII punctuation that RST lets border inline markup: a dash, a quote, or
/// another mark, or a bracket that faces away from the markup (closing after an end-string, opening
/// before a start-string). Punctuation outside the long-established blocks does not count.
fn borders_as_punctuation(ch: char, after_end: bool) -> bool {
    use unicode_general_category::{GeneralCategory, get_general_category};
    let established = matches!(
        ch,
        '\u{A1}'..='\u{2E31}'
            | '\u{3001}'..='\u{303F}'
            | '\u{FE10}'..='\u{FE6F}'
            | '\u{FF01}'..='\u{FF65}'
    ) && !matches!(
        ch,
        '\u{A7}'
            | '\u{B6}'
            | '\u{61D}'
            | '\u{85E}'
            | '\u{9FD}'
            | '\u{A76}'
            | '\u{AF0}'
            | '\u{C77}'
            | '\u{C84}'
            | '\u{F14}'
            | '\u{FD9}'
            | '\u{FDA}'
            | '\u{1360}'
            | '\u{1B4E}'..='\u{1B4F}'
            | '\u{1B7D}'..='\u{1B7F}'
            | '\u{1BFC}'..='\u{1BFF}'
            | '\u{1CC0}'..='\u{1CC7}'
            | '\u{2308}'..='\u{230B}'
            | '\u{2D70}'
    );
    // The low quotation marks open a quote yet may close one too.
    let low_quote = matches!(ch, '\u{201A}' | '\u{201E}');
    low_quote
        || established
            && match get_general_category(ch) {
                GeneralCategory::DashPunctuation
                | GeneralCategory::OtherPunctuation
                | GeneralCategory::InitialPunctuation
                | GeneralCategory::FinalPunctuation => true,
                GeneralCategory::ClosePunctuation => after_end,
                GeneralCategory::OpenPunctuation => !after_end,
                _ => false,
            }
}

/// A phrase run partitioned around its non-space core, with the null-separator decision for each
/// edge that abuts a broken-out child.
struct RunSplit<'a> {
    lead: &'a [Inline],
    middle: &'a [Inline],
    trail: &'a [Inline],
    plain: String,
    lead_sep: &'static str,
    trail_sep: &'static str,
}

/// Partition a run into leading whitespace, its non-space core, and trailing whitespace, returning
/// `None` when the run holds no non-space content. `lead_sep`/`trail_sep` carry the `\ ` null
/// separator for an edge that abuts a broken-out child where the core character would otherwise read
/// as continuing markup.
fn split_run(segment: &[Inline], lead_break: bool, trail_break: bool) -> Option<RunSplit<'_>> {
    let is_space = |inline: &Inline| {
        matches!(
            inline,
            Inline::Space | Inline::SoftBreak | Inline::LineBreak
        )
    };
    let first = segment.iter().position(|inline| !is_space(inline))?;
    let last = segment
        .iter()
        .rposition(|inline| !is_space(inline))
        .unwrap_or(first);
    let middle = segment.get(first..=last).unwrap_or(&[]);
    let plain = to_plain_text(middle);
    let lead_sep =
        if lead_break && first == 0 && plain.chars().next().is_some_and(|c| !is_safe_follower(c)) {
            "\\ "
        } else {
            ""
        };
    let trail_sep = if trail_break
        && last + 1 == segment.len()
        && plain.chars().last().is_some_and(|c| !is_safe_preceder(c))
    {
        "\\ "
    } else {
        ""
    };
    Some(RunSplit {
        lead: segment.get(..first).unwrap_or(&[]),
        middle,
        trail: segment.get(last + 1..).unwrap_or(&[]),
        plain,
        lead_sep,
        trail_sep,
    })
}

/// Whether markup may end right before `inline` without a separator: a breaking space, or text that
/// opens with a character that may follow an end-string.
fn admits_markup_end(inline: &Inline) -> bool {
    match inline {
        Inline::Space | Inline::SoftBreak | Inline::LineBreak => true,
        Inline::Str(text) => text.chars().next().is_some_and(is_safe_follower),
        _ => false,
    }
}

/// Whether markup may start right after `inline` without a separator: a breaking space, or text
/// that closes with a character that may precede a start-string.
fn admits_markup_start(inline: &Inline) -> bool {
    match inline {
        Inline::Space | Inline::SoftBreak | Inline::LineBreak => true,
        Inline::Str(text) => text.chars().next_back().is_some_and(is_safe_preceder),
        _ => false,
    }
}

/// Characters that may directly precede an inline-markup start-string.
const OPENERS: &[char] = &['-', ':', '/', '\'', '"', '<', '(', '[', '{'];

/// Characters that may directly follow an inline-markup end-string.
const CLOSERS: &[char] = &[
    '-', '.', ',', ':', ';', '!', '?', '\'', '"', ')', ']', '}', '>',
];

/// The en and em dash, which border markup like the hyphen they typeset.
const DASHES: &[char] = &['\u{2013}', '\u{2014}'];

/// Characters that may directly follow an inline-markup end without a separator: whitespace (any
/// space, including a non-breaking space), a backslash or slash, an end-string closer, or a dash.
fn is_safe_follower(ch: char) -> bool {
    ch.is_whitespace() || ch == '\\' || ch == '/' || CLOSERS.contains(&ch) || DASHES.contains(&ch)
}

/// Characters that may directly precede an inline-markup start without a separator: whitespace (any
/// space, including a non-breaking space), a start-string opener, or a dash.
fn is_safe_preceder(ch: char) -> bool {
    ch.is_whitespace() || OPENERS.contains(&ch) || DASHES.contains(&ch)
}

/// Escape the characters of a text run that RST would otherwise read as markup. A backslash is always
/// doubled. A `*`, backtick, or `|` is escaped where it could open or close inline markup given its
/// neighbors. A `_` is a reference marker: it is escaped everywhere except where it is buried directly
/// before an alphanumeric and is not itself opening at a word boundary.
/// Smart punctuation uses ASCII notation and protects literal dash and dot runs.
pub(super) fn escape(text: &str, smart: bool) -> Text {
    let is_trigger = |byte: u8| {
        matches!(byte, b'\\' | b'*' | b'`' | b'|' | b'_')
            || (smart && (byte >= 0x80 || matches!(byte, b'-' | b'.')))
    };
    let mut out = Text::with_capacity(text.len());
    let mut prev: Option<char> = None;
    let mut rest = text;
    loop {
        let clean = clean_prefix_len(rest, is_trigger);
        let Some((head, tail)) = rest.split_at_checked(clean) else {
            out.push_str(rest);
            break;
        };
        out.push_str(head);
        prev = head.chars().next_back().or(prev);
        let mut chars = tail.chars();
        let Some(ch) = chars.next() else { break };
        let next = chars.clone().next();
        match ch {
            '\\' => out.push_str("\\\\"),
            '-' if smart && next == Some('-') => out.push_str("\\-"),
            '.' if smart && chars.as_str().starts_with("..") => out.push_str("\\."),
            '*' | '`' | '|' => {
                if flanking_escape(prev, next) {
                    out.push('\\');
                }
                out.push(ch);
            }
            '_' => {
                if underscore_escape(prev, next) {
                    out.push('\\');
                }
                out.push(ch);
            }
            _ => match smart.then(|| ascii_punctuation(ch)).flatten() {
                Some(ascii) => out.push_str(ascii),
                None => out.push(ch),
            },
        }
        prev = Some(ch);
        rest = chars.as_str();
    }
    out
}

/// Whether a `*`, backtick, or `|` could be read as an inline-markup delimiter: a start-string sits at
/// a boundary or opener and is not followed by whitespace; an end-string follows non-whitespace and is
/// not followed by other text. A run boundary counts as both an opener and a closer.
fn flanking_escape(prev: Option<char>, next: Option<char>) -> bool {
    let could_start = prev
        .is_none_or(|c| c.is_whitespace() || OPENERS.contains(&c) || is_unicode_punctuation(c))
        && next.is_none_or(|c| !c.is_whitespace());
    let could_end = prev.is_some_and(|c| !c.is_whitespace())
        && next
            .is_none_or(|c| c.is_whitespace() || CLOSERS.contains(&c) || is_unicode_punctuation(c));
    could_start || could_end
}

/// Whether a `_` needs escaping: only a `_` buried directly before an alphanumeric, with a preceding
/// character that is not whitespace, an ASCII opener, or non-ASCII punctuation other than an opening
/// bracket, is left bare.
fn underscore_escape(prev: Option<char>, next: Option<char>) -> bool {
    let buried = next.is_some_and(char::is_alphanumeric)
        && prev.is_some_and(|c| {
            !c.is_whitespace()
                && !OPENERS.contains(&c)
                && (!is_unicode_punctuation(c) || is_open_punctuation(c))
        });
    !buried
}

fn is_open_punctuation(ch: char) -> bool {
    use unicode_general_category::{GeneralCategory, get_general_category};
    get_general_category(ch) == GeneralCategory::OpenPunctuation
}

/// Whether a character is non-ASCII punctuation, which may border inline markup on either side: a
/// bracket of either direction, a quote, a dash, or another mark (connectors excepted).
fn is_unicode_punctuation(ch: char) -> bool {
    use unicode_general_category::{GeneralCategory, get_general_category};
    !ch.is_ascii()
        && matches!(
            get_general_category(ch),
            GeneralCategory::OpenPunctuation
                | GeneralCategory::ClosePunctuation
                | GeneralCategory::InitialPunctuation
                | GeneralCategory::FinalPunctuation
                | GeneralCategory::DashPunctuation
                | GeneralCategory::OtherPunctuation
        )
}

/// Render inline code that contains a backtick as a `:literal:` role. A backtick is backslash-escaped
/// when exactly one of its neighbors is whitespace or a content edge, the positions where it would
/// otherwise merge with the role's own delimiters.
fn literal_role(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut body = String::new();
    for (index, &ch) in chars.iter().enumerate() {
        if ch == '\\' {
            body.push_str("\\\\");
            continue;
        }
        if ch == '`' {
            let before_space = index == 0
                || chars
                    .get(index.wrapping_sub(1))
                    .is_some_and(|c| c.is_whitespace());
            let after_space = chars.get(index + 1).is_none_or(|c| c.is_whitespace());
            if before_space != after_space {
                body.push('\\');
            }
        }
        body.push(ch);
    }
    format!(":literal:`{body}`")
}

/// Whether a link whose visible text equals its address may be written as a bare standalone URI,
/// which RST recognizes only for a valid URI carrying a registered scheme other than `mailto`.
fn is_standalone_uri(url: &str) -> bool {
    url.split_once(':')
        .is_some_and(|(scheme, _)| scheme != "mailto" && is_known_scheme(scheme))
        && is_valid_uri(url, true)
}

/// The phrase-markup family being rendered: emphasis or strong.
#[derive(Debug, Clone, Copy)]
enum PhraseKind {
    Emph,
    Strong,
}

/// Whether an inline must be lifted out of surrounding emphasis or strong markup: a link always, and
/// a strong span when it sits inside emphasis.
fn breaks_out(inline: &Inline, kind: PhraseKind) -> bool {
    matches!(inline, Inline::Link(..))
        || (matches!(kind, PhraseKind::Emph) && matches!(inline, Inline::Strong(_)))
}
