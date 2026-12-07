//! Render slide decks as nested HTML5 `<section>` elements.

use std::fmt::Write;

use carta_ast::{Block, Document, Inline};
use carta_core::{MetaVarStyle, Result, Writer, WriterOptions};

use crate::common::NoteOrder;
use crate::html::{Placement, SlideRenderer, fill_slides, fill_width, render_slide_metadata};
use crate::slides::{FrameTitle, MAX_LEVEL, Slide, segment, slide_level};

/// Renders a document to a nested-`<section>` slide deck.
#[derive(Debug, Default, Clone, Copy)]
pub struct RevealjsWriter;

impl Writer for RevealjsWriter {
    fn render_document(&self, document: &Document, options: &WriterOptions) -> Result<String> {
        let blocks = carta_core::sections::merge_heading_divs(&document.blocks);
        let level = slide_level(&blocks);
        let slides = segment(&blocks, level);
        let render = |note_order| {
            let mut renderer = SlideRenderer::new(options, note_order);
            let mut deck = Deck::new(level);
            if slides.is_empty() {
                deck.empty_frame();
            } else {
                deck.push_all(&mut renderer, &slides);
                deck.close_outer();
            }
            (renderer, deck.finish())
        };
        let (mut renderer, mut body) = render(NoteOrder::default());
        if let Some(plan) = renderer.note_plan() {
            (renderer, body) = render(plan);
        }
        let footnotes = renderer.footnote_section();
        let assembled = match footnotes {
            Some(section) if !body.is_empty() => format!("{body}\n{section}"),
            Some(section) => section,
            None => body,
        };
        Ok(fill_slides(&assembled, options.wrap, fill_width(options)))
    }

    fn default_template(&self) -> Option<&'static str> {
        Some(include_str!("templates/default.revealjs"))
    }

    fn meta_var_style(&self) -> MetaVarStyle {
        MetaVarStyle::Web
    }

    fn numbers_sections_in_body(&self) -> bool {
        true
    }

    fn render_meta_inlines(&self, inlines: &[Inline], options: &WriterOptions) -> Result<String> {
        let blocks = vec![Block::Plain(inlines.to_vec())];
        render_slide_metadata(blocks, Placement::Inline, options)
    }

    fn render_meta_blocks(&self, blocks: &[Block], options: &WriterOptions) -> Result<String> {
        render_slide_metadata(blocks.to_vec(), Placement::Blocks, options)
    }

    fn render_toc(&self, block: &Block, options: &WriterOptions) -> Result<String> {
        let mut document = Document {
            blocks: vec![block.clone()],
            ..Document::default()
        };
        carta_core::walk::for_each_document_inline(&mut document, &mut |inline| {
            if let Inline::Code(attr, ..)
            | Inline::Span(attr, ..)
            | Inline::Link(attr, ..)
            | Inline::Image(attr, ..) = inline
                && !attr.id.is_empty()
            {
                attr.id = format!("/{}", attr.id).into();
            }
        });
        render_slide_metadata(document.blocks, Placement::Body, options)
    }
}

/// The sectioning-marker level of a slide, or `None` for a frame or division.
fn section_level(slide: &Slide) -> Option<i64> {
    match slide {
        Slide::Section { level, .. } => Some(*level),
        Slide::Frame { .. } | Slide::Division { .. } => None,
    }
}

/// Whether a slide ends the group of a top-level sectioning marker at level `top`: another such
/// marker, or a division opening at or above that level.
fn ends_group(slide: &Slide, top: i64) -> bool {
    match slide {
        Slide::Section { level, .. } | Slide::Division { level, .. } => *level <= top,
        Slide::Frame { .. } => false,
    }
}

/// Whether the top-level sectioning marker at `index` is followed by at least one nested slide
/// before the next top-level marker, the condition that wraps its group in an outer `<section>`.
fn opens_outer(slides: &[Slide], index: usize, top: i64) -> bool {
    matches!(slides.get(index + 1), Some(next) if !ends_group(next, top))
}

/// Assembles the break-laden deck body. Tracks the stack of open sectioning levels so the whitespace
/// between slides reflects how many nested sections a level change conceptually closes.
struct Deck {
    out: String,
    level: i64,
    open_levels: Vec<i64>,
    outer_open: bool,
    first: bool,
}

impl Deck {
    fn new(level: i64) -> Self {
        Self {
            out: String::new(),
            level,
            open_levels: Vec::new(),
            outer_open: false,
            first: true,
        }
    }

    /// Push a run of sibling slides. Without sectioning headers, every slide is a standalone frame.
    fn push_all(&mut self, renderer: &mut SlideRenderer<'_>, slides: &[Slide]) {
        let top = slides
            .iter()
            .filter_map(section_level)
            .min()
            .unwrap_or(MAX_LEVEL);
        for (index, slide) in slides.iter().enumerate() {
            let has_children = matches!(section_level(slide), Some(lvl) if lvl == top)
                && opens_outer(slides, index, top);
            self.push(renderer, slide, top, has_children);
        }
    }

    fn empty_frame(&mut self) {
        let _ = write!(
            self.out,
            "<section class=\"slide level{}\">\n\n</section>",
            self.level
        );
    }

    fn push(
        &mut self,
        renderer: &mut SlideRenderer<'_>,
        slide: &Slide,
        top: i64,
        has_children: bool,
    ) {
        match slide {
            Slide::Section {
                level,
                attr,
                section,
                title,
                body,
            } if *level == top => {
                if self.outer_open {
                    self.append_outer_close(top);
                }
                let popped = self.pop_to(top);
                if !self.first {
                    self.separate(popped + 1);
                }
                self.open_levels.push(top);
                let marker = Self::section_marker(renderer, *level, attr, section, title, body);
                if has_children {
                    self.out.push_str("<section>\n");
                    self.out.push_str(&marker);
                    self.outer_open = true;
                } else {
                    self.out.push_str(&marker);
                }
                self.first = false;
            }
            Slide::Section {
                level,
                attr,
                section,
                title,
                body,
            } => {
                let popped = self.pop_to(*level);
                if !self.first {
                    self.separate(popped + 1);
                }
                let marker = Self::section_marker(renderer, *level, attr, section, title, body);
                self.out.push_str(&marker);
                self.open_levels.push(*level);
                self.first = false;
            }
            Slide::Frame { title, body } => {
                if !self.first {
                    self.out.push('\n');
                }
                self.out
                    .push_str(&self.frame(renderer, title.as_ref(), body));
                self.first = false;
            }
            Slide::Division {
                attr,
                level,
                slides,
            } => {
                if *level <= top && self.outer_open {
                    self.append_outer_close(top);
                }
                let popped = self.pop_to(*level);
                if !self.first {
                    self.separate(popped + 1);
                }
                let mut inner = Deck::new(self.level);
                carta_core::with_stack(|| inner.push_all(renderer, slides));
                inner.close_division();
                let (open, tag) = SlideRenderer::division_open(attr);
                let _ = write!(self.out, "{open}\n{}\n</{tag}>", inner.out);
                self.first = false;
            }
        }
    }

    /// Close what a division's slides left open before the division's own end tag: the outer
    /// `<section>`, or else one line per open sectioning level.
    fn close_division(&mut self) {
        if self.outer_open {
            self.close_outer();
        } else {
            self.separate(self.open_levels.len());
        }
    }

    /// Pop every open level at or below `level`, returning the count removed.
    fn pop_to(&mut self, level: i64) -> usize {
        let mut popped = 0;
        while self.open_levels.last().is_some_and(|open| *open >= level) {
            self.open_levels.pop();
            popped += 1;
        }
        popped
    }

    fn separate(&mut self, newlines: usize) {
        for _ in 0..newlines {
            self.out.push('\n');
        }
    }

    fn close_outer(&mut self) {
        if self.outer_open {
            let top = self.open_levels.first().copied().unwrap_or(self.level);
            self.append_outer_close(top);
        }
    }

    /// Close the open outer `<section>`, prefixing it with one newline per open level deeper than the
    /// horizontal axis, then clear the level stack.
    fn append_outer_close(&mut self, top: i64) {
        let above = self.open_levels.iter().filter(|open| **open > top).count();
        self.separate(above);
        self.out.push_str("</section>");
        self.outer_open = false;
        self.open_levels.clear();
    }

    /// A section's title slide: its heading, then the section's own blocks when it has any.
    fn section_marker(
        renderer: &mut SlideRenderer<'_>,
        level: i64,
        attr: &carta_ast::Attr,
        section: &carta_ast::Attr,
        title: &[Inline],
        body: &[Block],
    ) -> String {
        let open =
            SlideRenderer::section_open(section, &["title-slide", "slide", &level_class(level)]);
        let heading = renderer.title(level, attr, title);
        let rendered_body = renderer.body(body);
        if body.is_empty() {
            format!("{open}\n{heading}\n\n</section>")
        } else {
            format!("{open}\n{heading}\n{rendered_body}\n</section>")
        }
    }

    /// A frame holds an optional title heading and a body slot. An empty body block list collapses
    /// the slot (the heading or opener abuts the close); a non-empty body keeps the slot even when
    /// its blocks render to nothing, leaving a blank line where dropped content stood.
    fn frame(
        &self,
        renderer: &mut SlideRenderer<'_>,
        title: Option<&FrameTitle>,
        body: &[Block],
    ) -> String {
        let rendered_body = renderer.body(body);
        if let Some(title) = title {
            let open =
                SlideRenderer::section_open(title.section, &["slide", &level_class(self.level)]);
            let heading = renderer.title(self.level, title.attr, title.inlines);
            if body.is_empty() {
                format!("{open}\n{heading}\n</section>")
            } else {
                format!("{open}\n{heading}\n{rendered_body}\n</section>")
            }
        } else {
            let open = format!("<section class=\"slide level{}\">", self.level);
            if body.is_empty() {
                format!("{open}\n\n</section>")
            } else {
                format!("{open}\n\n{rendered_body}\n</section>")
            }
        }
    }

    fn finish(self) -> String {
        self.out
    }
}

fn level_class(level: i64) -> String {
    format!("level{level}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use carta_ast::Attr;

    fn render(blocks: Vec<Block>) -> String {
        RevealjsWriter
            .write(
                &Document {
                    blocks,
                    ..Document::default()
                },
                &WriterOptions::default(),
            )
            .unwrap()
    }

    fn header(level: i64, id: &str, title: &str) -> Block {
        Block::Header(
            level,
            Box::new(Attr {
                id: id.to_owned().into(),
                ..Attr::default()
            }),
            vec![Inline::Str(title.to_owned().into())],
        )
    }

    fn para(text: &str) -> Block {
        Block::Para(vec![Inline::Str(text.to_owned().into())])
    }

    #[test]
    fn quoted_list_and_incremental_division_toggle_fragments() {
        let list = |text: &str| {
            Block::BulletList(vec![vec![Block::Plain(vec![Inline::Str(text.into())])]])
        };
        let region = |class: &str, blocks| {
            Block::Div(
                Box::new(Attr {
                    classes: vec![class.into()],
                    ..Attr::default()
                }),
                blocks,
            )
        };
        let out = render(vec![
            Block::BlockQuote(vec![list("a")]),
            region(
                "incremental",
                vec![list("b"), Block::BlockQuote(vec![list("c")])],
            ),
            region("other", vec![list("d")]),
        ]);
        assert!(
            out.contains("<ul>\n<li class=\"fragment\">a</li>\n</ul>"),
            "{out}"
        );
        assert!(
            out.contains("<ul>\n<li class=\"fragment\">b</li>\n</ul>\n<ul>\n<li>c</li>"),
            "{out}"
        );
        assert!(
            out.contains("<div class=\"other\">\n<ul>\n<li>d</li>"),
            "{out}"
        );
        assert!(
            !out.contains("blockquote") && !out.contains("\"incremental\""),
            "{out}"
        );
    }

    #[test]
    fn empty_document_is_one_empty_frame() {
        assert_eq!(
            render(vec![]),
            "<section class=\"slide level6\">\n\n</section>"
        );
    }

    #[test]
    fn bare_content_is_a_titleless_frame() {
        assert_eq!(
            render(vec![para("hello")]),
            "<section class=\"slide level6\">\n\n<p>hello</p>\n</section>"
        );
    }

    #[test]
    fn horizontal_rule_splits_frames() {
        let out = render(vec![para("a"), Block::HorizontalRule, para("b")]);
        assert_eq!(
            out,
            "<section class=\"slide level6\">\n\n<p>a</p>\n</section>\n\
             <section class=\"slide level6\">\n\n<p>b</p>\n</section>"
        );
    }

    #[test]
    fn shallow_headers_nest_a_frame() {
        let out = render(vec![header(1, "one", "One"), header(6, "six", "Six")]);
        assert_eq!(
            out,
            "<section>\n\
             <section id=\"one\" class=\"title-slide slide level1\">\n<h1>One</h1>\n\n</section>\n\
             <section id=\"six\" class=\"slide level6\">\n<h6>Six</h6>\n</section></section>"
        );
    }

    #[test]
    fn two_bare_sections_are_separated_by_a_blank_line() {
        let out = render(vec![header(1, "one", "One"), header(1, "two", "Two")]);
        assert_eq!(
            out,
            "<section id=\"one\" class=\"title-slide slide level1\">\n<h1>One</h1>\n\n</section>\n\n\
             <section id=\"two\" class=\"title-slide slide level1\">\n<h1>Two</h1>\n\n</section>"
        );
    }

    #[test]
    fn vertical_stack_under_a_section() {
        let out = render(vec![
            header(1, "one", "One"),
            header(2, "a", "A"),
            para("bodyA"),
            header(2, "b", "B"),
            para("bodyB"),
        ]);
        assert!(out.starts_with("<section>\n<section id=\"one\""));
        assert!(out.contains(
            "<section id=\"a\" class=\"slide level2\">\n<h2>A</h2>\n<p>bodyA</p>\n</section>"
        ));
        assert!(out.ends_with("<p>bodyB</p>\n</section></section>"));
    }

    #[test]
    fn deeper_headers_inside_a_frame_stay_inline() {
        let out = render(vec![
            header(1, "one", "One"),
            para("intro"),
            header(2, "a", "A"),
            para("bodyA"),
        ]);
        assert!(out.contains("<h2 id=\"a\">A</h2>"));
        assert!(out.starts_with("<section id=\"one\" class=\"slide level1\">"));
    }

    #[test]
    fn footnotes_collect_into_a_trailing_section() {
        let out = render(vec![Block::Para(vec![
            Inline::Str("x".to_owned().into()),
            Inline::Note(vec![para("note")]),
        ])]);
        assert!(out.contains("href=\"#/fn1\""));
        assert!(out.contains("<section id=\"footnotes\""));
        assert!(out.contains("href=\"#/fnref1\""));
    }

    #[test]
    fn internal_links_use_slide_fragments_in_body_titles_and_metadata() {
        use carta_ast::Target;

        let options = WriterOptions::default();
        for (url, expected) in [
            ("#section-one", "#/section-one"),
            ("#", "#/"),
            ("#/section-one", "#//section-one"),
            ("#a&b", "#/a&amp;b"),
            ("page#section-one", "page#section-one"),
            ("https://example.org/#one", "https://example.org/#one"),
        ] {
            let link = Inline::Link(
                Box::default(),
                vec![Inline::Str("go".into())],
                Box::new(Target {
                    url: url.into(),
                    title: "".into(),
                }),
            );
            let anchor = format!("<a href=\"{expected}\">go</a>");
            let out = render(vec![
                Block::Header(1, Box::default(), vec![link.clone()]),
                Block::Para(vec![link.clone()]),
            ]);
            assert_eq!(out.matches(&anchor).count(), 2, "{url}");
            assert_eq!(
                RevealjsWriter
                    .render_meta_inlines(std::slice::from_ref(&link), &options)
                    .unwrap(),
                anchor
            );
            assert_eq!(
                RevealjsWriter
                    .render_meta_blocks(&[Block::Para(vec![link])], &options)
                    .unwrap(),
                format!("<p>{anchor}</p>")
            );
        }
    }
}
