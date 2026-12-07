//! Inline rendering and running-text escaping for the markdown engine.

use carta_ast::{Attr, Block, Citation, CitationMode, Format, Inline, MathType, Target};
use carta_core::{Extension, WrapMode};

use crate::common::{
    NotesHost, Piece, clean_prefix_len, hold_block_markers, is_space, push_enclosed, quote_marks,
    render_html_attr,
};
use crate::markdown_common::{
    EmojiText, attr_is_empty, autolink, begins_character_reference, begins_named_entity, code_span,
    destination, emoji_text, escaped_leading_marker, heading_lines, is_autolink_class,
    is_html_format, is_markdown_format, is_word_boundary, longest_backtick_run,
    math_digit_separator, push_open_tag, wiki_link,
};

use super::{State, push_attr_braces};

impl State {
    pub(super) fn inlines_oneline(&mut self, inlines: &[Inline]) -> String {
        oneline(&self.pieces(inlines))
    }

    /// A heading's text, unwrapped: each break piece is a newline, and trailing newlines drop.
    pub(super) fn heading_text(&mut self, inlines: &[Inline]) -> String {
        heading_lines(&self.pieces(inlines))
    }

    /// The pieces of a paragraph's inlines. A first word that would read as a list marker is
    /// written with its delimiter escaped, in place of the escaping of running text.
    pub(super) fn paragraph_pieces(&mut self, inlines: &[Inline]) -> Vec<Piece> {
        if let [Inline::Str(text), rest @ ..] = inlines {
            let break_follows =
                matches!(rest.first(), None | Some(Inline::Space | Inline::SoftBreak));
            if let Some(escaped) = escaped_leading_marker(text, break_follows) {
                let mut pieces = vec![Piece::text(escaped)];
                self.extend_pieces(rest, &mut pieces);
                self.hold_markers(&mut pieces);
                return pieces;
            }
        }
        self.pieces(inlines)
    }

    /// The pieces of an inline sequence, with the spaces before list markers held.
    pub(super) fn pieces(&mut self, inlines: &[Inline]) -> Vec<Piece> {
        let mut out = Vec::new();
        self.extend_pieces(inlines, &mut out);
        self.hold_markers(&mut out);
        out
    }

    /// Apply [`hold_block_markers`] to a finished piece sequence.
    pub(super) fn hold_markers(&self, pieces: &mut [Piece]) {
        hold_block_markers(
            pieces,
            false,
            self.in_list_content,
            self.wrap == WrapMode::Preserve,
        );
    }

    /// Append the inline sequence's pieces to `out`. A `Str` ending in `!` immediately before a link
    /// or span is escaped so the pair is not re-read as an image marker.
    pub(super) fn extend_pieces(&mut self, inlines: &[Inline], out: &mut Vec<Piece>) {
        for (position, inline) in inlines.iter().enumerate() {
            if let Inline::Str(text) = inline
                && let Some(prefix) = text.strip_suffix('!')
                && matches!(
                    inlines.get(position + 1),
                    Some(Inline::Link(..) | Inline::Span(..))
                )
            {
                out.push(Piece::text(format!("{}\\!", self.escape_str(prefix))));
                continue;
            }
            self.inline(inline, out);
            if let Some(separator) = math_digit_separator(inline, inlines.get(position + 1)) {
                self.inline(&separator, out);
            }
        }
    }

    fn inline(&mut self, inline: &Inline, out: &mut Vec<Piece>) {
        match inline {
            Inline::Str(text) => {
                let text = if self.small_caps {
                    self.escape_str(&text.to_uppercase())
                } else {
                    self.escape_str(text)
                };
                out.push(Piece::text(text));
            }
            Inline::Emph(inlines) => match inlines.as_slice() {
                [Inline::Emph(inner)] => self.extend_pieces(inner, out),
                _ => self.wrap_markup("*", "*", inlines, out),
            },
            Inline::Strong(inlines) => self.wrap_markup("**", "**", inlines, out),
            Inline::Strikeout(inlines) => {
                if self.config.has(Extension::Strikeout) {
                    self.wrap_markup("~~", "~~", inlines, out);
                } else if self.config.has(Extension::RawHtml) {
                    self.wrap_tag("s", inlines, out);
                } else {
                    self.extend_pieces(inlines, out);
                }
            }
            Inline::Underline(inlines) => {
                if self.config.span_syntax() {
                    self.wrap_markup("[", "]{.underline}", inlines, out);
                } else if self.config.has(Extension::RawHtml) {
                    self.wrap_tag("u", inlines, out);
                } else {
                    self.wrap_markup("*", "*", inlines, out);
                }
            }
            Inline::Superscript(inlines) => {
                if self.config.has(Extension::Superscript) {
                    self.wrap_native_script("^", inlines, out);
                } else {
                    self.wrap_script("sup", "^", inlines, out);
                }
            }
            Inline::Subscript(inlines) => {
                if self.config.has(Extension::Subscript) {
                    self.wrap_native_script("~", inlines, out);
                } else {
                    self.wrap_script("sub", "_", inlines, out);
                }
            }
            Inline::SmallCaps(inlines) => {
                if self.config.span_syntax() {
                    self.wrap_span(&smallcaps_attr(), inlines, out);
                } else if self.config.has(Extension::RawHtml) {
                    out.push(Piece::text("<span class=\"smallcaps\">"));
                    self.extend_pieces(inlines, out);
                    out.push(Piece::text("</span>"));
                } else {
                    let previous = std::mem::replace(&mut self.small_caps, true);
                    self.extend_pieces(inlines, out);
                    self.small_caps = previous;
                }
            }
            Inline::Quoted(kind, inlines) => {
                let (open, close) = if self.config.has(Extension::Smart) {
                    ascii_quote_marks(kind)
                } else {
                    quote_marks(kind)
                };
                out.push(Piece::text(open.to_string()));
                self.extend_pieces(inlines, out);
                out.push(Piece::text(close.to_string()));
            }
            Inline::Cite(citations, inlines) => self.cite(citations, inlines, out),
            Inline::Code(attr, text) => {
                out.push(Piece::text(code_span(text)));
                if !attr_is_empty(attr) && self.config.has(Extension::InlineCodeAttributes) {
                    push_attr_braces(out, attr);
                }
            }
            Inline::Space | Inline::SoftBreak if self.script => out.push(Piece::text("\\ ")),
            Inline::LineBreak if self.breaks_as_spaces && self.script => {
                out.push(Piece::text("\\ "));
            }
            Inline::Space => out.push(Piece::Space),
            Inline::SoftBreak => out.push(Piece::Soft),
            Inline::LineBreak if self.breaks_as_spaces => out.push(Piece::Space),
            Inline::LineBreak => {
                out.push(Piece::text(self.config.hard_break()));
                out.push(Piece::Hard);
            }
            Inline::Math(kind, text) => self.math(kind, text, out),
            Inline::RawInline(format, text) => self.raw_inline(format, text, out),
            Inline::Link(..) | Inline::Image(..) if self.renders_as_html(inline) => {
                out.push(Piece::text(self.html_inline(inline)));
            }
            Inline::Link(attr, inlines, target) => self.link(attr, inlines, target, out),
            Inline::Image(attr, inlines, target) => self.image(attr, inlines, target, out),
            Inline::Span(attr, inlines) => self.span(attr, inlines, out),
            Inline::Note(blocks) => self.note(blocks, out),
        }
    }

    /// Record a footnote and write its marker. The note body is laid out apart from the running
    /// text, so it starts outside any script or table cell the marker sits in.
    fn note(&mut self, blocks: &[Block], out: &mut Vec<Piece>) {
        let script = std::mem::take(&mut self.script);
        let pipe_cell = std::mem::take(&mut self.pipe_cell);
        let marker = self.record_note(blocks);
        self.script = script;
        self.pipe_cell = pipe_cell;
        out.push(Piece::text(marker));
    }

    fn span(&mut self, attr: &Attr, inlines: &[Inline], out: &mut Vec<Piece>) {
        if attr_is_empty(attr) {
            self.extend_pieces(inlines, out);
        } else if let Some(emoji) = emoji_text(attr, inlines, self.config.extensions) {
            match emoji {
                EmojiText::Shortcode(code) => out.push(Piece::text(code)),
                EmojiText::Glyph(glyph) => self.extend_pieces(std::slice::from_ref(glyph), out),
            }
        } else if self.config.span_syntax() {
            self.wrap_span(attr, inlines, out);
        } else if self.config.has(Extension::RawHtml) {
            push_open_tag(out, &format!("<span{}>", render_html_attr(attr)));
            self.extend_pieces(inlines, out);
            out.push(Piece::text("</span>"));
        } else {
            self.extend_pieces(inlines, out);
        }
    }

    /// Whether display math sits on a line of its own: as a fenced block on the GitHub math
    /// surface, or as linearized markup where the dialect has no math syntax.
    pub(super) fn display_math_breaks(&self) -> bool {
        self.config.has(Extension::TexMathGfm)
            || !(self.config.has(Extension::TexMathDollars)
                || self.config.has(Extension::TexMathSingleBackslash)
                || self.config.has(Extension::TexMathDoubleBackslash))
    }

    /// Render a math node. The GitHub math surface writes an inline `` $`…`$ `` span and a fenced
    /// ```` ```math ```` display block; the dollar surface writes `$…$`/`$$…$$`; the single- and
    /// double-backslash surfaces write `\(…\)`/`\[…\]` and `\\(…\\)`/`\\[…\\]`. With no math syntax
    /// at all the expression linearizes to inline markup, and a display expression then occupies its
    /// own source line, set off from the surrounding text by line breaks.
    fn math(&mut self, kind: &MathType, text: &str, out: &mut Vec<Piece>) {
        // Edge whitespace in inline math would keep it from reading back as math.
        let source = match kind {
            MathType::InlineMath => text.trim_matches(is_space),
            MathType::DisplayMath => text,
        };
        if self.config.has(Extension::TexMathGfm) {
            match kind {
                MathType::InlineMath => out.push(Piece::text(format!("$`{source}`$"))),
                MathType::DisplayMath => {
                    let body = source.trim_matches('\n');
                    let fence = if body.is_empty() {
                        "``` math\n```".to_owned()
                    } else {
                        format!("``` math\n{body}\n```")
                    };
                    // A code fence only opens and closes on a line of its own.
                    out.push(Piece::Hard);
                    out.push(Piece::text(fence));
                    out.push(Piece::Hard);
                }
            }
            return;
        }
        if self.config.has(Extension::TexMathDollars) {
            let rendered = match kind {
                MathType::InlineMath => format!("${source}$"),
                MathType::DisplayMath => format!("$${source}$$"),
            };
            out.push(Piece::text(rendered));
            return;
        }
        if self.config.has(Extension::TexMathSingleBackslash) {
            let rendered = match kind {
                MathType::InlineMath => format!("\\({source}\\)"),
                MathType::DisplayMath => format!("\\[{source}\\]"),
            };
            out.push(Piece::text(rendered));
            return;
        }
        if self.config.has(Extension::TexMathDoubleBackslash) {
            let rendered = match kind {
                MathType::InlineMath => format!("\\\\({source}\\\\)"),
                MathType::DisplayMath => format!("\\\\[{source}\\\\]"),
            };
            out.push(Piece::text(rendered));
            return;
        }
        if matches!(kind, MathType::DisplayMath) {
            out.push(Piece::Hard);
            self.math_fallback(kind, text, out);
            out.push(Piece::Hard);
            return;
        }
        self.math_fallback(kind, text, out);
    }

    /// Render a math node when the dialect has no math syntax: the expression linearized to inline
    /// markup when it converts, nothing when it is empty, otherwise the verbatim source wrapped in
    /// the kind's `$`/`$$` delimiters and routed through the running-text path so its literal text is
    /// escaped. Inline source has its edge whitespace trimmed before wrapping; display source is
    /// wrapped as written.
    fn math_fallback(&mut self, kind: &MathType, tex: &str, out: &mut Vec<Piece>) {
        match crate::math::to_inlines(tex) {
            Some(inlines) => {
                for converted in &inlines {
                    self.inline(converted, out);
                }
            }
            None if tex.trim().is_empty() => {}
            None => {
                let (delim, body) = match kind {
                    MathType::DisplayMath => ("$$", tex),
                    MathType::InlineMath => ("$", tex.trim()),
                };
                let fallback = Inline::Str(format!("{delim}{body}{delim}").into());
                self.inline(&fallback, out);
            }
        }
    }

    fn raw_inline(&mut self, format: &Format, text: &str, out: &mut Vec<Piece>) {
        if is_markdown_format(format, self.config.cmark) {
            out.push(Piece::text(text.to_owned()));
            return;
        }
        if !self.config.has(Extension::RawAttribute) {
            if is_html_format(format) && self.config.has(Extension::RawHtml) {
                out.push(Piece::text(text.to_owned()));
            }
            return;
        }
        let fence = "`".repeat((longest_backtick_run(text) + 1).max(1));
        out.push(Piece::text(format!(
            "{fence}{text}{fence}{{={}}}",
            format.0
        )));
    }

    /// Render a citation. With the citation extension this reconstructs citation syntax; without it
    /// there is no such syntax, so the citation's display inlines render instead.
    fn cite(&mut self, citations: &[Citation], inlines: &[Inline], out: &mut Vec<Piece>) {
        if !self.config.has(Extension::Citations) {
            self.extend_pieces(inlines, out);
            return;
        }
        let text = self.render_citations(citations);
        out.push(Piece::text(text));
    }

    fn render_citations(&mut self, citations: &[Citation]) -> String {
        if let [single] = citations
            && single.mode == CitationMode::AuthorInText
        {
            let prefix = self.affix(&single.prefix);
            let suffix = self.affix(&single.suffix);
            let mut out = String::new();
            if !prefix.is_empty() {
                out.push_str(&prefix);
                out.push(' ');
            }
            out.push('@');
            out.push_str(&single.id);
            if !suffix.is_empty() {
                out.push(' ');
                out.push_str(&suffix);
            }
            return out;
        }
        let parts: Vec<String> = citations
            .iter()
            .map(|citation| self.citation_in_brackets(citation))
            .collect();
        format!("[{}]", parts.join("; "))
    }

    fn citation_in_brackets(&mut self, citation: &Citation) -> String {
        let prefix = self.affix(&citation.prefix);
        let suffix = self.affix(&citation.suffix);
        let mut out = String::new();
        if !prefix.is_empty() {
            out.push_str(&prefix);
            out.push(' ');
        }
        if citation.mode == CitationMode::SuppressAuthor {
            out.push('-');
        }
        out.push('@');
        out.push_str(&citation.id);
        if !suffix.is_empty() {
            out.push(' ');
            out.push_str(&suffix);
        }
        out
    }

    fn affix(&mut self, inlines: &[Inline]) -> String {
        self.inlines_oneline(inlines)
    }

    /// Wrap `inlines` in `open` and `close`. Spaces and breaks at either edge move outside the
    /// markers, which would not delimit anything beside them; content that is all space keeps
    /// empty markers after its spaces.
    fn wrap_markup(&mut self, open: &str, close: &str, inlines: &[Inline], out: &mut Vec<Piece>) {
        if inlines.is_empty() {
            return;
        }
        let body = self.pieces(inlines);
        push_enclosed(out, body, open, close);
    }

    /// Wrap a super- or subscript in `marker`s. Outside the `CommonMark` family a break that ends
    /// the content moves after the closing marker.
    fn wrap_native_script(&mut self, marker: &str, inlines: &[Inline], out: &mut Vec<Piece>) {
        if self.config.cmark {
            self.wrap_markup(marker, marker, inlines, out);
        } else if !inlines.is_empty() {
            let mut body = self.script_pieces(inlines);
            let breaks = body
                .iter()
                .rev()
                .take_while(|piece| matches!(piece, Piece::Hard))
                .count();
            let trailing = body.split_off(body.len().saturating_sub(breaks));
            out.push(Piece::text(marker.to_owned()));
            out.extend(body);
            out.push(Piece::text(marker.to_owned()));
            out.extend(trailing);
        }
    }

    /// The pieces of super- or subscript content, where a bare space would end the script.
    fn script_pieces(&mut self, inlines: &[Inline]) -> Vec<Piece> {
        let outer = std::mem::replace(&mut self.script, true);
        let pieces = self.pieces(inlines);
        self.script = outer;
        pieces
    }

    fn wrap_tag(&mut self, tag: &str, inlines: &[Inline], out: &mut Vec<Piece>) {
        if inlines.is_empty() {
            return;
        }
        out.push(Piece::text(format!("<{tag}>")));
        self.extend_pieces(inlines, out);
        out.push(Piece::text(format!("</{tag}>")));
    }

    /// Wrap a super- or subscript in an HTML `tag`, or in `marker(…)` where the dialect has no
    /// raw HTML. Outside the `CommonMark` family its spaces are written escaped, as in a script.
    fn wrap_script(&mut self, tag: &str, marker: &str, inlines: &[Inline], out: &mut Vec<Piece>) {
        if inlines.is_empty() {
            return;
        }
        let body = if self.config.cmark {
            self.pieces(inlines)
        } else {
            self.script_pieces(inlines)
        };
        if self.config.has(Extension::RawHtml) {
            out.push(Piece::text(format!("<{tag}>")));
            out.extend(body);
            out.push(Piece::text(format!("</{tag}>")));
        } else {
            out.push(Piece::text(format!("{marker}(")));
            out.extend(body);
            out.push(Piece::text(")"));
        }
    }

    fn wrap_span(&mut self, attr: &Attr, inlines: &[Inline], out: &mut Vec<Piece>) {
        out.push(Piece::text("["));
        self.extend_pieces(inlines, out);
        out.push(Piece::text("]"));
        push_attr_braces(out, attr);
    }

    /// An inline rendered as an HTML fragment kept as one literal run: it wraps at the fill column
    /// on its own, wherever it lands in the surrounding line.
    fn html_inline(&self, inline: &Inline) -> String {
        crate::html::render_fragment(&[Block::Plain(vec![inline.clone()])], self.wrap, self.width)
    }

    /// Whether a link or image must fall back to HTML: it carries attributes the dialect cannot
    /// express as a native `{…}` suffix, and no wiki-link or autolink form applies.
    fn renders_as_html(&self, inline: &Inline) -> bool {
        match inline {
            Inline::Link(attr, inlines, target) => {
                self.config.has(Extension::RawHtml)
                    && !self.config.has(Extension::LinkAttributes)
                    && !attr_is_empty(attr)
                    && wiki_link(attr, inlines, target, self.config.extensions).is_none()
                    && !(is_autolink_class(attr) && autolink(inlines, target).is_some())
            }
            Inline::Image(attr, ..) => {
                self.image_renders_as_html(attr) || self.is_wikilink_image(attr)
            }
            _ => false,
        }
    }

    fn link(&mut self, attr: &Attr, inlines: &[Inline], target: &Target, out: &mut Vec<Piece>) {
        if let Some(link) = wiki_link(attr, inlines, target, self.config.extensions) {
            out.push(Piece::text(link));
            return;
        }
        if (attr_is_empty(attr) || is_autolink_class(attr))
            && let Some(autolink) = autolink(inlines, target)
        {
            out.push(Piece::text(autolink));
            return;
        }
        out.push(Piece::text("["));
        self.extend_pieces(inlines, out);
        out.push(Piece::text(format!("]({})", self.destination(target))));
        if !attr_is_empty(attr) && self.config.has(Extension::LinkAttributes) {
            push_attr_braces(out, attr);
        }
    }

    /// Whether an image carrying `attr` must fall back to an HTML `<img>`: it has attributes the
    /// dialect cannot express as a native `{…}` suffix because it lacks `link_attributes`.
    pub(super) fn image_renders_as_html(&self, attr: &Attr) -> bool {
        self.config.has(Extension::RawHtml)
            && !self.config.has(Extension::LinkAttributes)
            && !attr_is_empty(attr)
    }

    /// Whether an image is a wiki-link image in a dialect that writes those as an HTML `<img>`.
    fn is_wikilink_image(&self, attr: &Attr) -> bool {
        self.config.cmark
            && (self.config.has(Extension::WikilinksTitleAfterPipe)
                || self.config.has(Extension::WikilinksTitleBeforePipe))
            && attr.classes.iter().any(|class| class == "wikilink")
    }

    pub(super) fn image(
        &mut self,
        attr: &Attr,
        inlines: &[Inline],
        target: &Target,
        out: &mut Vec<Piece>,
    ) {
        if !self.config.cmark
            && let Some(link) = wiki_link(attr, inlines, target, self.config.extensions)
        {
            out.push(Piece::text(format!("!{link}")));
            return;
        }
        out.push(Piece::text("!["));
        // A description that only repeats the address says nothing a reader lacks.
        if !matches!(inlines, [Inline::Str(text)] if text == target.url) {
            self.extend_pieces(inlines, out);
        }
        out.push(Piece::text(format!("]({})", self.destination(target))));
        if !attr_is_empty(attr) && self.config.has(Extension::LinkAttributes) {
            push_attr_braces(out, attr);
        }
    }

    /// Escape the markdown-significant characters of running text. Inline-markup openers (`` ` ``,
    /// `*`, `[`, `]`, `<`, `>`), the math delimiter `$`, and entity-introducing `&` are always
    /// escaped (`<` and `>` as entities where a backslash cannot escape them); `|` only when pipe tables make it a cell separator; `~` and `^` only when subscript
    /// and superscript have native syntax; and a word-initial `@` only when citations do. A `#`
    /// that opens the text is escaped, since it could open a heading; where a heading needs a space
    /// after its marker (`space_in_atx_header`), only text made of `#` alone is at risk. An `_` is
    /// escaped at a word boundary, and everywhere in a `markdown` dialect without
    /// `intraword_underscores` (the `CommonMark` family never treats an intra-word `_` as emphasis,
    /// so it is left literal there). A backslash is escaped as [`Self::escape_backslash`] describes.
    /// A run of three or more colons, which could fence a div, is escaped when fenced divs exist.
    /// When the `smart` extension is active, smart-punctuation glyphs are rewritten to ASCII, and
    /// the ASCII spellings already in the text (quotes, `--`, `...`) are escaped so they are not
    /// read as those glyphs.
    pub(super) fn escape_str(&self, text: &str) -> String {
        let smart = self.config.has(Extension::Smart);
        let literate = self.config.has(Extension::LiterateHaskell);
        let fenced_divs = self.config.has(Extension::FencedDivs);
        let is_trigger = |byte: u8| {
            matches!(
                byte,
                b'#' | b'!'
                    | b'`'
                    | b'*'
                    | b'['
                    | b']'
                    | b'<'
                    | b'>'
                    | b'|'
                    | b'$'
                    | b'~'
                    | b'^'
                    | b'@'
                    | b'&'
                    | b'_'
                    | b'\\'
            ) || (literate && byte == b'=')
                || (fenced_divs && byte == b':')
                // 0xE2 leads the encoding of every smart-punctuation glyph.
                || (smart && matches!(byte, b'"' | b'\'' | b'-' | b'.' | 0xE2))
        };
        let mut out = String::with_capacity(text.len());
        let mut prev: Option<char> = None;
        let mut offset = 0usize;
        loop {
            let remaining = text.get(offset..).unwrap_or_default();
            let clean = clean_prefix_len(remaining, is_trigger);
            if clean > 0 {
                let head = text.get(offset..offset + clean).unwrap_or_default();
                out.push_str(head);
                prev = head.chars().next_back();
                offset += clean;
                continue;
            }
            let Some(ch) = remaining.chars().next() else {
                break;
            };
            let next = remaining
                .get(ch.len_utf8()..)
                .and_then(|s| s.chars().next());
            let at_start = offset == 0;
            let word_start = at_start || prev.is_some_and(char::is_whitespace);
            let tail = || text.get(offset..).unwrap_or_default();
            match ch {
                '=' if literate && word_start => out.push_str("&#61;"),
                '#' if at_start && self.could_open_heading(text) => out.push_str("\\#"),
                '!' if next == Some('[') => out.push_str("\\!"),
                // The escaped `!` already keeps the pair from opening an image.
                '[' if prev == Some('!') => out.push('['),
                ':' if fenced_divs && tail().starts_with(":::") => {
                    let run = tail().bytes().take_while(|&byte| byte == b':').count();
                    out.push('\\');
                    out.push_str(tail().get(..run).unwrap_or_default());
                    prev = Some(ch);
                    offset += run;
                    continue;
                }
                '.' if smart && tail().starts_with("...") => {
                    out.push_str("\\...");
                    prev = Some(ch);
                    offset += 3;
                    continue;
                }
                '…' | '—' | '–' | '“' | '”' | '‘' | '’' if smart => {
                    out.push_str(smart_ascii(ch, next, self.config.has(Extension::OldDashes)));
                }
                '<' if self.angle_entities() => out.push_str("&lt;"),
                '>' if self.angle_entities() => out.push_str("&gt;"),
                _ if self.takes_backslash(ch, next) => {
                    out.push('\\');
                    out.push(ch);
                }
                '@' if self.config.has(Extension::Citations) && word_start => out.push_str("\\@"),
                '&' if begins_character_reference(tail()) => out.push_str("\\&"),
                '&' if begins_named_entity(tail()) => out.push_str("\\&"),
                '_' if is_word_boundary(prev, next)
                    || !(self.config.cmark || self.config.has(Extension::IntrawordUnderscores)) =>
                {
                    out.push_str("\\_");
                }
                '\\' => self.escape_backslash(next, &mut out),
                other => out.push(other),
            }
            prev = Some(ch);
            offset += ch.len_utf8();
        }
        out
    }

    /// Whether a character that would otherwise open or close markup is neutralized by a backslash:
    /// the inline-markup openers always, the others only where the dialect gives them meaning.
    fn takes_backslash(&self, ch: char, next: Option<char>) -> bool {
        match ch {
            '`' | '*' | '[' | ']' | '<' | '>' => true,
            '|' => {
                self.config.has(Extension::PipeTables)
                    && !(self.pipe_cell && self.config.cells_split_first())
            }
            '$' => self.config.has(Extension::TexMathDollars),
            '~' => {
                self.config.has(Extension::Subscript)
                    || (self.config.has(Extension::Strikeout) && next == Some('~'))
            }
            '^' => self.config.has(Extension::Superscript),
            '"' | '\'' => self.config.has(Extension::Smart),
            '-' => self.config.has(Extension::Smart) && next == Some('-'),
            _ => false,
        }
    }

    /// A link or image target. In a pipe-table cell whose reader leaves cell splitting to inline
    /// markup, a `|` in it would still end the cell, so it is escaped here.
    fn destination(&self, target: &Target) -> String {
        let text = destination(target);
        if self.pipe_cell && !self.config.cells_split_first() {
            text.replace('|', "\\|")
        } else {
            text
        }
    }

    /// Whether `<` and `>` are written as entities: a `markdown` dialect in which a backslash
    /// escapes only a fixed set of characters (no `all_symbols_escapable`) cannot escape them.
    fn angle_entities(&self) -> bool {
        !self.config.cmark && !self.config.has(Extension::AllSymbolsEscapable)
    }

    /// Whether text that opens with `#` could be read as a heading marker.
    fn could_open_heading(&self, text: &str) -> bool {
        !self.config.has(Extension::SpaceInAtxHeader) || text.bytes().all(|byte| byte == b'#')
    }

    /// Escape a backslash. When raw TeX passes through verbatim every backslash is doubled so it is
    /// not mistaken for an escape. Otherwise a backslash before an alphanumeric character stays
    /// single, since it escapes nothing there, and any other is doubled so it cannot escape the
    /// character after it (which keeps its own escaping) or whatever follows the text.
    fn escape_backslash(&self, next: Option<char>, out: &mut String) {
        if self.config.has(Extension::RawTex) || !next.is_some_and(char::is_alphanumeric) {
            out.push_str("\\\\");
        } else {
            out.push('\\');
        }
    }
}

/// The ASCII spelling of a smart-punctuation glyph (ellipsis, en/em dash, curly quote) for a
/// dialect that reads the spelling back as the glyph. `next` is the character after the glyph.
fn smart_ascii(glyph: char, next: Option<char>, old_dashes: bool) -> &'static str {
    match glyph {
        '…' => "...",
        '—' if old_dashes => "--",
        '—' => "---",
        '–' if !old_dashes => "--",
        // A single hyphen forms an en dash only before an ASCII digit.
        '–' if next.is_some_and(|ch| ch.is_ascii_digit()) => "-",
        '–' => "–",
        '“' | '”' => "\"",
        _ => "'",
    }
}

/// Pieces on one line, each space or break a single space.
pub(super) fn oneline(pieces: &[Piece]) -> String {
    let mut out = String::new();
    for piece in pieces {
        match piece {
            Piece::Text(text) => out.push_str(text),
            Piece::LineStart(_) => {}
            Piece::Space | Piece::Soft | Piece::Hard => out.push(' '),
        }
    }
    out
}

/// [`oneline`] laid out as a block: each run of inter-word spaces is one space, none opens a line
/// after a line break in the text, and line breaks closing the text drop. An empty text piece
/// between two spaces does not keep them apart.
pub(super) fn oneline_collapsed(pieces: &[Piece]) -> String {
    let mut out = String::new();
    let mut after_space = false;
    for piece in pieces {
        match piece {
            Piece::Text(text) if text.is_empty() => {}
            Piece::LineStart(_) => {}
            Piece::Text(text) => {
                out.push_str(text);
                after_space = false;
            }
            Piece::Space | Piece::Soft => {
                if !after_space && !out.ends_with('\n') {
                    out.push(' ');
                }
                after_space = true;
            }
            Piece::Hard => {
                out.push(' ');
                after_space = false;
            }
        }
    }
    out.truncate(out.trim_end_matches('\n').len());
    out
}

fn smallcaps_attr() -> Attr {
    Attr {
        classes: vec!["smallcaps".into()],
        ..Attr::default()
    }
}

/// The straight ASCII quote glyphs for a quote kind, used when the dialect downgrades smart
/// punctuation.
fn ascii_quote_marks(kind: &carta_ast::QuoteType) -> (char, char) {
    match kind {
        carta_ast::QuoteType::SingleQuote => ('\'', '\''),
        carta_ast::QuoteType::DoubleQuote => ('"', '"'),
    }
}
