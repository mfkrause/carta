//! Unit tests for the html writer helpers.

#[cfg(test)]
mod escaping_tests {
    use super::super::{escape_attr, escape_text_into};

    #[test]
    fn attribute_values_and_code_block_bodies_entity_encode_both_quotes() {
        assert_eq!(escape_attr("a\"b'c<&>"), "a&quot;b&#39;c&lt;&amp;&gt;");
    }

    #[test]
    fn running_text_and_inline_code_keep_both_quotes_literal() {
        let mut out = String::new();
        escape_text_into(&mut out, "a\"b'c<&>");
        assert_eq!(out, "a\"b'c&lt;&amp;&gt;");
    }

    #[test]
    fn clean_text_is_copied_verbatim() {
        let mut out = String::new();
        escape_text_into(&mut out, "plain caf\u{e9} text");
        assert_eq!(out, "plain caf\u{e9} text");
    }

    #[test]
    fn triggers_at_the_edges_and_back_to_back_are_escaped() {
        assert_eq!(escape_attr("&x"), "&amp;x");
        assert_eq!(escape_attr("x<"), "x&lt;");
        assert_eq!(escape_attr("<<>>"), "&lt;&lt;&gt;&gt;");
        assert_eq!(escape_attr("caf\u{e9}<\u{e9}>"), "caf\u{e9}&lt;\u{e9}&gt;");
    }

    #[test]
    fn assembly_sentinels_in_content_are_protected() {
        let mut out = String::new();
        escape_text_into(&mut out, "a\u{1}b");
        assert_eq!(out, "a\u{1}\u{1}b");
    }
}

#[cfg(test)]
mod restore_tests {
    use super::super::{BREAK, ESCAPE, OPAQUE, OPAQUE_END, SOFT, restore};

    #[test]
    fn text_without_a_sentinel_passes_through() {
        assert_eq!(restore("plain text".to_owned()), "plain text");
    }

    #[test]
    fn escape_sequences_decode_to_their_sentinels() {
        let mut input = String::from("a");
        input.push(ESCAPE);
        input.push('0'); // BREAK_TAG
        input.push(ESCAPE);
        input.push('2'); // SOFT_TAG
        input.push(ESCAPE);
        input.push('3'); // OPAQUE_TAG
        input.push(ESCAPE);
        input.push('4'); // OPAQUE_END_TAG
        input.push(ESCAPE);
        input.push(ESCAPE);
        input.push('b');

        let mut expected = String::from("a");
        expected.push(BREAK);
        expected.push(SOFT);
        expected.push(OPAQUE);
        expected.push(OPAQUE_END);
        expected.push(ESCAPE);
        expected.push('b');

        assert_eq!(restore(input), expected);
    }
}

#[cfg(test)]
mod width_tests {
    use super::super::{BREAK, Layout, Placement, SOFT, escape_words_into, reflow};
    use carta_core::WrapMode;

    fn layout(input: &str, wrap: WrapMode, width: usize, placement: Placement) -> String {
        reflow(
            input,
            Layout {
                wrap,
                width,
                placement,
            },
        )
    }

    fn auto(input: &str, width: usize) -> String {
        layout(input, WrapMode::Auto, width, Placement::Body)
    }

    #[test]
    fn breakable_spaces_collapse_and_vanish_at_line_edges() {
        let input = format!("{BREAK}a{BREAK}{SOFT}b{BREAK}\n{BREAK}c{BREAK}");
        assert_eq!(auto(&input, 72), "a b\nc");
        let inline = layout(&input, WrapMode::None, 72, Placement::Inline);
        assert_eq!(inline, " a b\nc ");
    }

    #[test]
    fn body_break_points_outside_auto_wrapping_are_all_kept() {
        let input = format!("{BREAK}a{BREAK}{SOFT}b{BREAK}");
        assert_eq!(layout(&input, WrapMode::None, 1, Placement::Body), " a  b ");
        assert_eq!(
            layout(&input, WrapMode::Preserve, 1, Placement::Body),
            " a \nb "
        );
        let blocks = layout(&input, WrapMode::Preserve, 1, Placement::Blocks);
        assert_eq!(blocks, "a\nb");
    }

    #[test]
    fn only_a_lone_space_of_a_word_run_is_breakable() {
        let mut out = String::new();
        escape_words_into(&mut out, " a  b c ");
        assert_eq!(out, format!("{BREAK}a  b{BREAK}c{BREAK}"));
    }

    #[test]
    fn a_joined_cluster_fills_the_two_columns_of_one_glyph() {
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        let input = format!("{family}{BREAK}{family}{BREAK}{family}");
        assert_eq!(auto(&input, 8), format!("{family} {family} {family}"));
        assert_eq!(auto(&input, 7), format!("{family} {family}\n{family}"));
    }

    #[test]
    fn a_wide_character_fills_two_columns() {
        let input = format!("\u{4E00}\u{4E00}{BREAK}ab");
        assert_eq!(auto(&input, 7), "\u{4E00}\u{4E00} ab");
        assert_eq!(auto(&input, 6), "\u{4E00}\u{4E00}\nab");
    }

    #[test]
    fn an_opaque_region_weighs_nothing_but_the_text_after_it_counts() {
        use super::super::{OPAQUE, OPAQUE_END};
        let input = format!("<pre{BREAK}a>{OPAQUE}<code>long\nbody</code>{OPAQUE_END}</pre>");
        // the break weighs `a></pre>` (8 columns) after `<pre` and the space
        assert_eq!(auto(&input, 13), "<pre a><code>long\nbody</code></pre>");
        assert_eq!(auto(&input, 12), "<pre\na><code>long\nbody</code></pre>");
    }
}

#[cfg(test)]
mod url_tests {
    use super::super::{Flavor, escape_url_into};

    fn escaped(url: &str, flavor: Flavor) -> String {
        let mut out = String::new();
        escape_url_into(&mut out, url, flavor);
        out
    }

    #[test]
    fn html4_percent_encodes_whitespace_non_ascii_and_unsafe_punctuation() {
        assert_eq!(
            escaped("a b\t\"<>[]^`{|}\u{e9}", Flavor::Html4),
            "a%20b%09%22%3C%3E%5B%5D%5E%60%7B%7C%7D%C3%A9"
        );
        assert_eq!(
            escaped("a%20b\\c#d?e=1&f", Flavor::Epub2),
            "a%20b\\c#d?e=1&amp;f"
        );
    }

    #[test]
    fn html5_only_escapes_the_attribute() {
        assert_eq!(escaped("u|v \u{e9}\"", Flavor::Html5), "u|v \u{e9}&quot;");
    }
}

#[cfg(test)]
mod image_tests {
    use super::super::HtmlWriter;
    use carta_ast::{Block, Document, Inline, Target, Text};
    use carta_core::{WrapMode, Writer, WriterOptions};

    fn image_block(url: &str, alt: &str) -> Block {
        let alt_inlines = if alt.is_empty() {
            Vec::new()
        } else {
            vec![Inline::Str(alt.into())]
        };
        Block::Para(vec![Inline::Image(
            Box::default(),
            alt_inlines,
            Box::new(Target {
                url: url.into(),
                title: Text::default(),
            }),
        )])
    }

    fn render(url: &str, alt: &str) -> String {
        let document = Document {
            blocks: vec![image_block(url, alt)],
            ..Document::default()
        };
        let mut options = WriterOptions::default();
        options.wrap = WrapMode::None;
        HtmlWriter.write(&document, &options).expect("render html")
    }

    #[test]
    fn image_carries_its_alt_text() {
        assert_eq!(
            render("pic.png", "alt text"),
            "<p><img src=\"pic.png\" alt=\"alt text\" /></p>"
        );
    }

    #[test]
    fn image_without_alt_omits_the_attribute() {
        assert_eq!(render("pic.png", ""), "<p><img src=\"pic.png\" /></p>");
    }
}

#[cfg(test)]
mod hollow_block_tests {
    use super::super::HtmlWriter;
    use carta_ast::{
        Attr, Block, Document, Inline, ListAttributes, ListNumberDelim, ListNumberStyle,
    };
    use carta_core::{Writer, WriterOptions};

    fn render(blocks: Vec<Block>) -> String {
        let document = Document {
            blocks,
            ..Document::default()
        };
        HtmlWriter
            .write(&document, &WriterOptions::default())
            .expect("render html")
    }

    fn wrapper(id: &str, block: Block) -> Block {
        let attr = Attr {
            id: id.into(),
            attributes: vec![("wrapper".into(), "1".into())],
            ..Attr::default()
        };
        Block::Div(Box::new(attr), vec![block])
    }

    fn para(text: &str) -> Block {
        Block::Para(vec![Inline::Str(text.into())])
    }

    #[test]
    fn a_wrapper_keeps_the_line_of_its_empty_block_only_when_it_has_attributes() {
        let item = vec![wrapper("", Block::Para(Vec::new())), para("x")];
        assert_eq!(
            render(vec![Block::BulletList(vec![item])]),
            "<ul>\n<li><p>x</p></li>\n</ul>"
        );
        let blocks = vec![para("a"), wrapper("w", Block::Para(Vec::new())), para("x")];
        assert_eq!(render(blocks), "<p>a</p>\n\n<p>x</p>");
    }

    #[test]
    fn a_plain_block_whose_inlines_print_nothing_keeps_its_line() {
        let blocks = vec![
            para("a"),
            Block::Plain(vec![Inline::Str("".into())]),
            para("x"),
        ];
        assert_eq!(render(blocks), "<p>a</p>\n\n<p>x</p>");
        let blocks = vec![para("a"), Block::Plain(Vec::new()), para("x")];
        assert_eq!(render(blocks), "<p>a</p>\n<p>x</p>");
    }

    #[test]
    fn a_list_without_items_closes_on_the_next_line() {
        assert_eq!(
            render(vec![Block::BulletList(Vec::new())]),
            "<ul class=\"task-list\">\n</ul>"
        );
        let numbering = ListAttributes {
            start: 1,
            style: ListNumberStyle::Decimal,
            delim: ListNumberDelim::Period,
        };
        assert_eq!(
            render(vec![Block::OrderedList(numbering, Vec::new())]),
            "<ol type=\"1\">\n</ol>"
        );
    }
}

#[cfg(test)]
mod raw_markup_tests {
    use super::super::Flavor;
    use super::super::helpers::raw_passthrough;

    #[test]
    fn an_epub_page_reserializes_raw_markup() {
        let raw = "a < b && <b class=\"x > y\">c</b> &amp; &#38; &x <!-- < --> <>";
        assert_eq!(
            raw_passthrough("html", raw, Flavor::Epub3),
            "a &lt; b &amp;&amp; <b class=\"x &gt; y\">c</b> &amp; &amp; &amp;x <!-- < --> &lt;&gt;"
        );
        assert_eq!(raw_passthrough("html", raw, Flavor::Html5), raw);
    }

    #[test]
    fn raw_format_names_match_in_any_case_by_dialect() {
        let passes =
            |format: &str, flavor: Flavor| !raw_passthrough(format, "x", flavor).is_empty();
        assert!(passes("HTML", Flavor::Html4));
        assert!(passes("Slidy", Flavor::Html5));
        assert!(passes("Html5", Flavor::Epub3));
        assert!(!passes("html5", Flavor::Html4));
        assert!(!passes("html5", Flavor::Epub2));
        assert!(passes("EPUB", Flavor::Epub2));
        assert!(passes("epub2", Flavor::Epub2));
        assert!(!passes("epub2", Flavor::Epub3));
        assert!(!passes("epub", Flavor::Html5));
    }
}

#[cfg(test)]
mod metadata_tests {
    use carta_ast::{Block, Inline};
    use carta_core::{WrapMode, Writer, WriterOptions};

    use crate::html::HtmlWriter;

    #[test]
    fn metadata_spaces_collapse_but_inline_edges_stay() {
        let word = |text: &str| Inline::Str(text.into());
        let inlines = [
            word("t "),
            Inline::Space,
            word("u"),
            Inline::Space,
            Inline::Space,
        ];
        let mut options = WriterOptions::default();
        options.wrap = WrapMode::None;
        let title = HtmlWriter.render_meta_inlines(&inlines, &options);
        assert_eq!(title.ok().as_deref(), Some("t u "));
        let blocks = [Block::Plain(inlines.to_vec())];
        let abstract_ = HtmlWriter.render_meta_blocks(&blocks, &options);
        assert_eq!(abstract_.ok().as_deref(), Some("t u"));
    }
}

#[cfg(all(test, feature = "epub"))]
mod xml_sanitize_tests {
    use super::super::{is_xml_char, strip_xml_invalid};

    #[test]
    fn strips_forbidden_c0_controls_and_keeps_whitespace() {
        let input = String::from("a\u{0}b\u{1}\u{7}c\u{1f}\td\r\ne");
        assert_eq!(strip_xml_invalid(input), "abc\td\r\ne");
    }

    #[test]
    fn returns_clean_text_unchanged() {
        let input = String::from("plain text with unicode \u{2603} and a sum \u{2211}");
        assert_eq!(strip_xml_invalid(input.clone()), input);
    }

    #[test]
    fn classifies_boundary_code_points() {
        for forbidden in [
            '\u{0}', '\u{8}', '\u{b}', '\u{c}', '\u{1f}', '\u{fffe}', '\u{ffff}',
        ] {
            assert!(!is_xml_char(forbidden), "{forbidden:?} must be rejected");
        }
        for allowed in ['\t', '\n', '\r', ' ', 'a', '\u{fffd}', '\u{10000}'] {
            assert!(is_xml_char(allowed), "{allowed:?} must be accepted");
        }
    }

    #[test]
    fn deeply_nested_blocks_serialize_without_stack_overflow() {
        use super::super::{Flavor, State};
        use carta_ast::{Block, Inline};
        use std::thread;

        // modest stack: without the serializer's on-demand stack growth this depth faults
        let rendered = thread::Builder::new()
            .stack_size(1024 * 1024)
            .spawn(|| {
                let mut block = Block::Para(vec![Inline::Str("deep".into())]);
                for _ in 0..20_000 {
                    block = Block::BlockQuote(vec![block]);
                }
                let mut state = State {
                    flavor: Flavor::Epub3,
                    ..State::default()
                };
                let mut out = String::new();
                state.blocks(&mut out, std::slice::from_ref(&block));
                let opened = out.starts_with("<blockquote>");
                drop(block);
                opened
            })
            .expect("spawn render thread")
            .join()
            .expect("serializing deeply nested blocks must not overflow the stack");
        assert!(rendered, "the nested blockquotes must render");
    }
}

#[cfg(test)]
mod math_tests {
    use crate::HtmlWriter;
    use carta_ast::{Block, Document, Inline, MathType};
    use carta_core::{MathMethod, WrapMode, Writer, WriterOptions};

    #[test]
    fn default_math_converts_scripts_and_operators_and_keeps_unsupported_source() {
        let document = Document {
            blocks: vec![
                Block::Para(vec![Inline::Math(MathType::InlineMath, "x^2".into())]),
                Block::Para(vec![Inline::Math(MathType::InlineMath, "+".into())]),
                Block::Para(vec![Inline::Math(
                    MathType::DisplayMath,
                    "\\unknown{x<&}".into(),
                )]),
            ],
            ..Document::default()
        };
        let mut options = WriterOptions::default();
        options.wrap = WrapMode::None;
        assert_eq!(
            HtmlWriter.write(&document, &options).unwrap(),
            concat!(
                "<p><span class=\"math inline\"><em>x</em><sup>2</sup></span></p>\n",
                "<p><span class=\"math inline\">+</span></p>\n",
                "<p><span class=\"math display\">$$\\unknown{x&lt;&amp;}$$</span></p>"
            )
        );
        options.math_method = MathMethod::MathJax(String::new());
        assert!(
            HtmlWriter
                .write(&document, &options)
                .unwrap()
                .contains("\\(x^2\\)")
        );
    }
}

#[test]
fn legacy_table_footers_preserve_body_first_note_numbers() {
    use super::Html4Writer;
    use carta_ast::{Attr, Block, Cell, Document, Inline, Row, Table, TableBody};
    use carta_core::{Writer, WriterOptions};

    let row = |label: &str| Row {
        cells: vec![Cell {
            row_span: 1,
            col_span: 1,
            content: vec![Block::Plain(vec![Inline::Note(vec![Block::Para(vec![
                Inline::Str(label.into()),
            ])])])],
            attr: Attr::default(),
            align: carta_ast::Alignment::AlignDefault,
        }],
        ..Row::default()
    };
    let mut table = Table::default();
    table.col_specs.push(carta_ast::ColSpec {
        align: carta_ast::Alignment::AlignDefault,
        width: carta_ast::ColWidth::ColWidthDefault,
    });
    table.bodies.push(TableBody {
        body: vec![row("body")],
        ..TableBody::default()
    });
    table.foot.rows.push(row("footer"));
    let document = Document {
        blocks: vec![Block::Table(Box::new(table))],
        ..Document::default()
    };
    let output = Html4Writer
        .write(&document, &WriterOptions::default())
        .unwrap();
    let (prefix, body) = output.split_once("<tbody").unwrap();
    assert!(prefix.contains("<tfoot"));
    assert!(prefix.contains("href=\"#fn2\""));
    assert!(body.contains("href=\"#fn1\""));
}

#[cfg(all(test, feature = "highlight"))]
mod source_code_tests {
    use std::sync::Arc;

    use carta_ast::{Attr, Block, Document, Inline};
    use carta_core::{WrapMode, Writer, WriterOptions};

    use crate::html::HtmlWriter;

    #[allow(clippy::arc_with_non_send_sync)]
    fn render(blocks: Vec<Block>) -> String {
        let mut options = WriterOptions::default();
        options.wrap = WrapMode::None;
        options.highlight.highlighter = Some(Arc::new(carta_highlight::Highlighter::new()));
        let document = Document {
            blocks,
            ..Document::default()
        };
        HtmlWriter.write(&document, &options).unwrap()
    }

    fn attr(classes: &[&str], attributes: &[(&str, &str)]) -> Attr {
        Attr {
            id: "c".into(),
            classes: classes.iter().map(|class| (*class).into()).collect(),
            attributes: attributes
                .iter()
                .map(|(key, value)| ((*key).into(), (*value).into()))
                .collect(),
        }
    }

    #[test]
    fn empty_classes_keep_their_separators() {
        let output = render(vec![
            Block::CodeBlock(Box::new(attr(&["rust", "", "x"], &[])), "a".into()),
            Block::Para(vec![Inline::Code(
                Box::new(attr(&["", "rust", "", "x"], &[])),
                "a".into(),
            )]),
        ]);
        assert!(output.contains("<pre class=\"sourceCode rust  x\">"));
        assert!(output.contains("<code class=\"sourceCode rust  x\" id=\"c\">"));
    }

    #[test]
    fn numbered_inline_code_without_a_language_is_highlighted_from_its_start() {
        let output = render(vec![Block::Para(vec![Inline::Code(
            Box::new(attr(&["numberLines", "sourceCode"], &[("startFrom", "3")])),
            "a".into(),
        )])]);
        assert_eq!(
            output,
            "<p><code class=\"sourceCode numberLines\" style=\"counter-reset: source-line 2;\" \
             id=\"c\" data-startFrom=\"3\">a</code></p>"
        );
    }

    #[test]
    fn unnumbered_block_still_starts_from_its_first_line() {
        let output = render(vec![Block::CodeBlock(
            Box::new(attr(&["rust"], &[("startFrom", "3")])),
            "a".into(),
        )]);
        assert!(output.contains("style=\"counter-reset: source-line 2;\"><span id=\"c-3\">"));
    }
}

#[cfg(test)]
mod section_divs_tests {
    use super::super::{Html4Writer, HtmlWriter};
    use carta_ast::{Attr, Block, Document, Inline};
    use carta_core::{Writer, WriterOptions};

    fn heading(level: i64, id: &str) -> Block {
        Block::Header(
            level,
            Box::new(Attr {
                id: id.into(),
                ..Attr::default()
            }),
            vec![Inline::Str(id.into())],
        )
    }

    fn section_division(id: &str, blocks: Vec<Block>) -> Block {
        Block::Div(
            Box::new(Attr {
                id: id.into(),
                classes: vec!["section".into()],
                attributes: Vec::new(),
            }),
            blocks,
        )
    }

    fn render(writer: &dyn Writer, blocks: Vec<Block>) -> String {
        let mut options = WriterOptions::default();
        options.section_divs = true;
        let document = Document {
            blocks,
            ..Document::default()
        };
        writer.write(&document, &options).unwrap()
    }

    #[test]
    fn sections_nest_and_carry_their_level() {
        let blocks = vec![heading(1, "a"), heading(3, "c"), heading(2, "b")];
        assert_eq!(
            render(&HtmlWriter, blocks.clone()),
            "<section id=\"a\" class=\"level1\">\n<h1>a</h1>\n\
             <section id=\"c\" class=\"level3\">\n<h3>c</h3>\n</section>\n\
             <section id=\"b\" class=\"level2\">\n<h2>b</h2>\n</section>\n</section>"
        );
        assert!(
            render(&Html4Writer, blocks)
                .starts_with("<div id=\"a\" class=\"section level1\">\n<h1>a</h1>")
        );
    }

    #[test]
    fn a_section_division_inside_a_quote_keeps_its_heading() {
        let quote = Block::BlockQuote(vec![section_division("s", vec![heading(2, "h")])]);
        assert_eq!(
            render(&HtmlWriter, vec![quote]),
            "<blockquote>\n<section id=\"s\" class=\"level2\">\n<h2 id=\"h\">h</h2>\n\
             </section>\n</blockquote>"
        );
    }
}
