use super::*;

fn render(inlines: Vec<Inline>) -> String {
    let document = Document {
        blocks: vec![Block::Para(inlines)],
        ..Document::default()
    };
    AsciidocWriter
        .write(&document, &WriterOptions::default())
        .unwrap()
}

fn s(text: &str) -> Inline {
    Inline::Str(text.to_owned().into())
}

#[test]
fn list_items_keep_placeholders_before_initial_blocks() {
    let document = Document {
        blocks: vec![Block::BulletList(vec![
            vec![Block::CodeBlock(Box::default(), "x".into())],
            vec![Block::OrderedList(
                ListAttributes {
                    start: 1,
                    style: carta_ast::ListNumberStyle::DefaultStyle,
                    delim: carta_ast::ListNumberDelim::DefaultDelim,
                },
                vec![vec![Block::Plain(vec![s("inner")])]],
            )],
            vec![Block::Plain(vec![s("next")])],
        ])],
        ..Document::default()
    };
    assert_eq!(
        AsciidocWriter
            .write(&document, &WriterOptions::default())
            .unwrap(),
        "* {blank}\n+\n....\nx\n....\n* {blank}\n. inner\n* next"
    );
}

#[test]
fn list_items_separate_rules_and_trim_raw_trailing_breaks() {
    let document = Document {
        blocks: vec![Block::BulletList(vec![
            vec![Block::HorizontalRule],
            vec![Block::RawBlock(
                carta_ast::Format("asciidoc".into()),
                "x\n\n\n".into(),
            )],
            vec![Block::BulletList(vec![])],
            vec![Block::Plain(vec![s("next")])],
        ])],
        ..Document::default()
    };
    assert_eq!(
        AsciidocWriter
            .write(&document, &WriterOptions::default())
            .unwrap(),
        "* {blank}\n+\n\n'''''\n* {blank}\n+\nx\n* {blank}\n* next"
    );
}

#[test]
fn only_a_list_marker_start_is_guarded() {
    let start = |marker: &str| render(vec![s(marker), Inline::Space, s("word")]);
    assert_eq!(start("ix)"), "{empty}ix) word");
    assert_eq!(start("IV."), "{empty}IV. word");
    assert_eq!(start("(b)"), "{empty}(b) word");
    assert_eq!(start("vv."), "vv. word");
    assert_eq!(start("B."), "B. word");
    assert_eq!(render(vec![s("1.")]), "1.");
}

#[test]
fn code_in_a_nested_definition_stays_at_column_zero() {
    let inner = Block::DefinitionList(vec![(
        vec![s("inner")],
        vec![vec![
            Block::Para(vec![s("text")]),
            Block::CodeBlock(Box::default(), "x\n\ny".into()),
        ]],
    )]);
    let document = Document {
        blocks: vec![Block::DefinitionList(vec![(
            vec![s("outer")],
            vec![vec![inner]],
        )])],
        ..Document::default()
    };
    assert_eq!(
        AsciidocWriter
            .write(&document, &WriterOptions::default())
            .unwrap(),
        "outer::\n  inner;;\n    text\n    +\n....\nx\n\ny\n...."
    );
}

#[test]
fn an_absurd_heading_level_exhausts_the_output_budget() {
    let document = Document {
        blocks: vec![Block::Header(i64::MAX, Box::default(), vec![s("deep")])],
        ..Document::default()
    };
    assert!(
        AsciidocWriter
            .write(&document, &WriterOptions::default())
            .is_err()
    );
}

fn link(label: Vec<Inline>, url: &str) -> Inline {
    Inline::Link(
        Box::default(),
        label,
        Box::new(Target {
            url: url.into(),
            title: String::new().into(),
        }),
    )
}

#[test]
fn decoded_label_link_renders_bare() {
    assert_eq!(
        render(vec![link(
            vec![s("http://e.com/a b")],
            "http://e.com/a%20b"
        )]),
        "http://e.com/a%20b"
    );
}

#[test]
fn exact_label_link_renders_bare() {
    assert_eq!(
        render(vec![link(
            vec![s("http://e.com/a%20b")],
            "http://e.com/a%20b"
        )]),
        "http://e.com/a%20b"
    );
}

#[test]
fn distinct_label_link_renders_explicit() {
    assert_eq!(
        render(vec![link(vec![s("click")], "http://e.com/a%20b")]),
        "http://e.com/a%20b[click]"
    );
}

#[test]
fn legacy_syntax_keeps_code_quotes_math_and_checkbox_glyphs() {
    let document = Document {
        blocks: vec![
            Block::Para(vec![
                Inline::Quoted(carta_ast::QuoteType::DoubleQuote, vec![s("hello")]),
                Inline::Space,
                Inline::Code(Box::default(), "a_`b".into()),
                Inline::Space,
                Inline::Math(MathType::InlineMath, "x".into()),
            ]),
            Block::Para(vec![Inline::Math(MathType::DisplayMath, "x+y".into())]),
            Block::BulletList(vec![vec![Block::Plain(vec![
                s("☐"),
                Inline::Space,
                s("item"),
            ])]]),
        ],
        ..Document::default()
    };
    assert_eq!(
        AsciidocLegacyWriter
            .write(&document, &WriterOptions::default())
            .unwrap(),
        "``hello'' `a_\\'b` latexmath:[$x$]\n\n[latexmath]\n++++\n\\[x+y\\]\n++++\n\n* ☐ item"
    );
}

#[test]
fn a_pipe_in_a_table_cell_becomes_an_attribute_reference() {
    assert_eq!(escape_text("*|_", true), "++*++{vbar}++_++");
    assert_eq!(escape_text("*|_", false), "++*|_++");
}

#[test]
fn leading_word_width_skips_opening_space_and_stops_at_a_break() {
    let pieces = [
        Piece::Space,
        Piece::text("ab"),
        Piece::text("cd"),
        Piece::Space,
        Piece::text("efg"),
    ];
    assert_eq!(leading_word_width(&pieces), 4);
    assert_eq!(leading_word_width(&[Piece::text("x"), Piece::Hard]), 1);
    assert_eq!(leading_word_width(&[]), 0);
}

#[test]
fn exceeds_width_counts_the_offset_on_the_first_line_only() {
    assert!(!exceeds_width("abc\nde", 2, 5));
    assert!(exceeds_width("abcd\nde", 2, 5));
    assert!(exceeds_width("abc\nabcdef", 2, 5));
}

fn mark(inlines: Vec<Inline>) -> Inline {
    let attr = Attr {
        classes: vec!["mark".into()],
        ..Attr::default()
    };
    Inline::Span(Box::new(attr), inlines)
}

#[test]
fn emphasis_holding_only_strong_text_goes_inside_it_at_every_level() {
    let inner = Inline::Emph(vec![Inline::Strong(vec![s("a")])]);
    assert_eq!(render(vec![Inline::Emph(vec![inner])]), "_*_a_*_");
}

#[test]
fn only_the_newline_of_a_closing_line_break_leaves_the_markup() {
    let closing = Inline::Strong(vec![Inline::Emph(vec![s("a"), Inline::LineBreak])]);
    assert_eq!(render(vec![closing, Inline::Space, s("b")]), "*_a +_*\nb");
    let doubled = Inline::Emph(vec![s("a"), Inline::LineBreak, Inline::LineBreak]);
    assert_eq!(render(vec![doubled]), "_a +\n +_");
    let opening = Inline::Emph(vec![Inline::LineBreak, s("a")]);
    assert_eq!(render(vec![opening]), "_ +\na_");
}

#[test]
fn symbols_continue_a_word_and_punctuation_ends_it() {
    assert_eq!(
        render(vec![s("\u{1F600}"), mark(vec![s("a")])]),
        "\u{1F600}##a##"
    );
    assert_eq!(
        render(vec![s("\u{2014}"), mark(vec![s("a")])]),
        "\u{2014}#a#"
    );
}

#[test]
fn markup_after_a_pair_stays_unconstrained_where_a_single_marker_would_fail() {
    let emph = || Inline::Emph(vec![s("x")]);
    assert_eq!(render(vec![s("a"), s("<"), emph()]), "a++<++_x_");
    assert_eq!(
        render(vec![mark(vec![s("b")]), s("c"), emph()]),
        "##b##c__x__"
    );
    assert_eq!(render(vec![s("a"), s("+"), emph()]), "a{plus}__x__");
    let strong = Inline::Strong(vec![s("z")]);
    assert_eq!(render(vec![s("a"), emph(), strong]), "a__x__**z**");
}

#[test]
fn a_section_title_stays_on_one_line_in_every_wrap_mode() {
    let heading = |inlines| Document {
        blocks: vec![Block::Header(1, Box::default(), inlines)],
        ..Document::default()
    };
    let interior = heading(vec![s("a"), Inline::SoftBreak, s("b")]);
    let closing = heading(vec![
        s("a"),
        Inline::SoftBreak,
        s("b"),
        Inline::SoftBreak,
        s(""),
    ]);
    for wrap in [WrapMode::Auto, WrapMode::None, WrapMode::Preserve] {
        let mut options = WriterOptions::default();
        options.wrap = wrap;
        assert_eq!(AsciidocWriter.write(&interior, &options).unwrap(), "== a b");
    }
    let mut options = WriterOptions::default();
    options.wrap = WrapMode::Preserve;
    assert_eq!(AsciidocWriter.write(&closing, &options).unwrap(), "== a b");
}

#[test]
fn a_preserved_soft_break_in_a_term_stays_on_the_term_line() {
    let document = Document {
        blocks: vec![Block::DefinitionList(vec![(
            vec![
                s("s"),
                Inline::SoftBreak,
                Inline::Emph(vec![s("e"), Inline::SoftBreak, s("f")]),
            ],
            vec![vec![Block::Plain(vec![s("d"), Inline::SoftBreak, s("g")])]],
        )])],
        ..Document::default()
    };
    let mut options = WriterOptions::default();
    options.wrap = WrapMode::Preserve;
    assert_eq!(
        AsciidocWriter.write(&document, &options).unwrap(),
        "s _e f_::\n  d\n  g"
    );
    assert_eq!(
        AsciidocLegacyWriter.write(&document, &options).unwrap(),
        "s _e f_::\n  d\n  g"
    );
}

#[test]
fn only_an_absent_alt_falls_back_to_the_image_name() {
    let image = |alt: Vec<Inline>| {
        render(vec![Inline::Image(
            Box::default(),
            alt,
            Box::new(Target {
                url: "dir/i.png".into(),
                title: "".into(),
            }),
        )])
    };
    assert_eq!(image(vec![]), "image:dir/i.png[dir/i]");
    assert_eq!(image(vec![s("")]), "image:dir/i.png[dir/i]");
    assert_eq!(
        image(vec![Inline::Span(Box::default(), vec![])]),
        "image:dir/i.png[]"
    );
    assert_eq!(image(vec![Inline::Space]), "image:dir/i.png[ ]");
}

#[test]
fn a_block_image_alt_fills_with_its_edge_spaces() {
    let words: Vec<Inline> = "a long alternative text that passes the line width of the output"
        .split(' ')
        .flat_map(|word| [s(word), Inline::Space])
        .collect();
    let document = Document {
        blocks: vec![Block::Figure(
            Box::default(),
            Box::default(),
            vec![Block::Plain(vec![Inline::Image(
                Box::default(),
                words,
                Box::new(Target {
                    url: "f.png".into(),
                    title: "".into(),
                }),
            )])],
        )],
        ..Document::default()
    };
    assert_eq!(
        AsciidocWriter
            .write(&document, &WriterOptions::default())
            .unwrap(),
        "image::f.png[a long alternative text that passes the line width of the\noutput ]"
    );
}

#[test]
fn heading_ids_step_past_the_ones_taken() {
    let mut ids = HeadingIds::default();
    assert_eq!(ids.claim("A"), "a");
    assert_eq!(ids.claim("a-1"), "a-1");
    assert_eq!(ids.claim("a"), "a-2");
    assert_eq!(ids.claim("a"), "a-3");
    assert_eq!(ids.claim("1"), "section");
    assert_eq!(ids.claim(""), "section-1");
}

#[test]
fn an_empty_code_block_holds_no_line() {
    let classed = Attr {
        classes: vec!["x".into()],
        ..Attr::default()
    };
    assert_eq!(code_block(&Attr::default(), ""), "....\n....");
    assert_eq!(code_block(&classed, ""), "[source,x]\n----\n----");
    assert_eq!(code_block(&Attr::default(), "\n"), "....\n\n....");
    assert_eq!(code_block(&Attr::default(), "a"), "....\na\n....");
}

#[test]
fn a_rule_keeps_a_blank_line_above_it_in_every_container() {
    let write = |blocks: Vec<Block>| {
        let document = Document {
            blocks,
            ..Document::default()
        };
        AsciidocWriter
            .write(&document, &WriterOptions::default())
            .unwrap()
    };
    assert_eq!(
        write(vec![Block::BlockQuote(vec![
            Block::Para(vec![]),
            Block::HorizontalRule
        ])]),
        "____\n\n'''''\n____"
    );
    assert_eq!(
        write(vec![Block::DefinitionList(vec![(
            vec![s("t")],
            vec![vec![Block::HorizontalRule]]
        )])]),
        "t::\n\n  '''''"
    );
}

#[test]
fn a_term_holds_one_line_while_its_definition_wraps() {
    let words = |text: &str| {
        let mut inlines = Vec::new();
        for word in text.split(' ') {
            if !inlines.is_empty() {
                inlines.push(Inline::Space);
            }
            inlines.push(s(word));
        }
        inlines
    };
    let document = Document {
        blocks: vec![Block::DefinitionList(vec![(
            words("alpha beta gamma"),
            vec![vec![Block::Plain(words("one two three four"))]],
        )])],
        ..Document::default()
    };
    let mut options = WriterOptions::default();
    options.columns = Some(12);
    assert_eq!(
        AsciidocWriter.write(&document, &options).unwrap(),
        "alpha beta gamma::\n  one two\n  three four"
    );
}
