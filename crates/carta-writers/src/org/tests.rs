use super::*;

fn render(inlines: Vec<Inline>) -> String {
    let document = Document {
        blocks: vec![Block::Para(inlines)],
        ..Document::default()
    };
    OrgWriter
        .write(&document, &WriterOptions::default())
        .unwrap()
}

fn s(text: &str) -> Inline {
    Inline::Str(text.to_owned().into())
}

#[test]
fn list_markers_stand_above_initial_blocks() {
    for (block, expected) in [
        (
            Block::CodeBlock(Box::default(), "x".into()),
            "- \n  #+begin_example\n  x\n  #+end_example",
        ),
        (
            Block::BlockQuote(vec![Block::Para(vec![s("quoted")])]),
            "- \n\n  #+begin_quote\n  quoted\n  #+end_quote",
        ),
    ] {
        let document = Document {
            blocks: vec![Block::BulletList(vec![vec![block]])],
            ..Document::default()
        };
        assert_eq!(
            OrgWriter
                .write(&document, &WriterOptions::default())
                .unwrap(),
            expected
        );
    }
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
fn decoded_label_link_renders_single_segment() {
    assert_eq!(
        render(vec![link(
            vec![s("http://e.com/a b")],
            "http://e.com/a%20b"
        )]),
        "[[http://e.com/a b]]"
    );
}

#[test]
fn exact_label_link_renders_single_segment() {
    assert_eq!(
        render(vec![link(
            vec![s("http://e.com/a%20b")],
            "http://e.com/a%20b"
        )]),
        "[[http://e.com/a%20b]]"
    );
}

#[test]
fn distinct_label_link_renders_two_segments() {
    assert_eq!(
        render(vec![link(vec![s("click")], "http://e.com/a%20b")]),
        "[[http://e.com/a%20b][click]]"
    );
}

#[test]
fn oversized_cell_spans_stay_bounded() {
    use carta_ast::{
        Alignment, Attr, Caption, Cell, ColSpec, ColWidth, Table, TableFoot, TableHead,
    };
    let cell = Cell {
        attr: Attr::default(),
        align: Alignment::AlignLeft,
        row_span: i64::MAX,
        col_span: i64::MAX,
        content: Vec::new(),
    };
    let table = Table {
        attr: Attr::default(),
        caption: Caption::default(),
        col_specs: vec![ColSpec {
            align: Alignment::AlignLeft,
            width: ColWidth::ColWidthDefault,
        }],
        head: TableHead {
            attr: Attr::default(),
            rows: vec![Row {
                attr: Attr::default(),
                cells: vec![cell],
            }],
        },
        bodies: Vec::new(),
        foot: TableFoot::default(),
    };
    // Spans dwarfing the grid must clamp to real slots, not iterate the full span product.
    let document = Document {
        blocks: vec![Block::Table(Box::new(table))],
        ..Document::default()
    };
    let output = OrgWriter
        .write(&document, &WriterOptions::default())
        .unwrap();
    assert!(
        output.len() < 1_000,
        "unbounded table output: {} bytes",
        output.len()
    );
}

fn words(text: &str) -> Vec<Inline> {
    let mut inlines = Vec::new();
    for word in text.split_whitespace() {
        if !inlines.is_empty() {
            inlines.push(Inline::Space);
        }
        inlines.push(s(word));
    }
    inlines
}

#[test]
fn styled_inlines_wrap_between_words() {
    let text = "alpha beta gamma delta";
    for (inline, expected) in [
        (Inline::Emph(words(text)), "/alpha beta\ngamma delta/"),
        (Inline::Strong(words(text)), "*alpha beta\ngamma delta*"),
        (Inline::Underline(words(text)), "_alpha beta\ngamma delta_"),
        (Inline::Strikeout(words(text)), "+alpha beta\ngamma delta+"),
        (
            Inline::Superscript(words(text)),
            "^{alpha beta\ngamma delta}",
        ),
        (Inline::Subscript(words(text)), "_{alpha beta\ngamma delta}"),
    ] {
        let document = Document {
            blocks: vec![Block::Para(vec![inline])],
            ..Document::default()
        };
        let mut options = WriterOptions::default();
        options.columns = Some(12);
        assert_eq!(OrgWriter.write(&document, &options).unwrap(), expected);
    }
}

#[test]
fn definition_nested_bullets_open_their_own_line() {
    let body = "\n  - alpha beta gamma\n    delta epsilon\n    zeta eta theta\n    iota";
    for (term, lead) in [
        ("term", "- term ::"),
        ("alpha beta gamma", "- alpha beta gamma ::"),
    ] {
        let expected = format!("{lead}{body}");
        let document = Document {
            blocks: vec![Block::DefinitionList(vec![(
                words(term),
                vec![vec![Block::BulletList(vec![vec![Block::Plain(words(
                    "alpha beta gamma delta epsilon zeta eta theta iota",
                ))]])]],
            )])],
            ..Document::default()
        };
        let mut options = WriterOptions::default();
        options.columns = Some(20);
        assert_eq!(OrgWriter.write(&document, &options).unwrap(), expected);
    }
}

#[test]
fn definition_separator_keeps_edge_spaces_and_never_breaks() {
    let definition = |term: Vec<Inline>, body: Vec<Inline>| {
        Block::DefinitionList(vec![(term, vec![vec![Block::Plain(body)]])])
    };
    let spaced = definition(vec![s("a"), Inline::Space], vec![Inline::Space, s("b")]);
    assert_eq!(render_at(vec![spaced], 72), "- a  ::  b");
    let narrow = definition(words("alpha beta"), words("gamma"));
    assert_eq!(render_at(vec![narrow], 16), "- alpha beta :: gamma");
}

#[test]
fn a_term_holds_one_line_while_its_definition_wraps() {
    let mut term = words("alpha beta");
    term.extend([Inline::Space, Inline::Space, s("gamma"), Inline::Space]);
    term.extend([Inline::LineBreak, Inline::Space, s("delta")]);
    let item = Block::DefinitionList(vec![(
        term,
        vec![vec![Block::Plain(words("one two three four"))]],
    )]);
    assert_eq!(
        render_at(vec![item], 14),
        "- alpha beta gamma \\\\\n  delta :: one\n  two three\n  four"
    );
}

#[test]
fn a_space_before_a_footnote_reference_stays() {
    let note = Inline::Note(vec![Block::Para(vec![s("n")])]);
    assert_eq!(
        render(vec![Inline::Space, note.clone()]),
        " [fn:1]\n\n[fn:1] n"
    );
    let long = vec![
        s(&"a".repeat(8)),
        Inline::Space,
        note,
        Inline::Space,
        s("b"),
    ];
    assert_eq!(
        render_at(vec![Block::Para(long)], 12),
        "aaaaaaaa [fn:1]\nb\n\n[fn:1] n"
    );
}

#[test]
fn spaces_opening_an_item_end_its_marker_line() {
    let item =
        |first: Vec<Inline>, next: Block| Block::BulletList(vec![vec![Block::Plain(first), next]]);
    let quote = Block::BlockQuote(vec![Block::Para(vec![s("q")])]);
    for (block, expected) in [
        (
            item(vec![Inline::Space], Block::Plain(vec![s("k")])),
            "- \n  k",
        ),
        (item(vec![], Block::Plain(vec![s("k")])), "- k"),
        (
            item(vec![Inline::Space], quote.clone()),
            "- \n\n  #+begin_quote\n  q\n  #+end_quote",
        ),
        (
            item(vec![s("")], quote),
            "- \n\n  #+begin_quote\n  q\n  #+end_quote",
        ),
    ] {
        assert_eq!(render_at(vec![block], 72), expected);
    }
}

#[test]
fn a_definition_skips_an_opening_block_that_shows_nothing() {
    let item = |first: Vec<Inline>| {
        Block::DefinitionList(vec![(
            vec![s("t")],
            vec![vec![Block::Plain(first), Block::Plain(vec![s("k")])]],
        )])
    };
    assert_eq!(render_at(vec![item(vec![s("")])], 72), "- t :: k");
    assert_eq!(
        render_at(vec![item(vec![Inline::Space])], 72),
        "- t :: \n  k"
    );
}

#[test]
fn citation_suffix_opens_with_a_locator_or_a_comma() {
    for (suffix, expected) in [
        ("p. 5", "[cite:@key p. 5]"),
        (", pp. 5-7, 9", "[cite:@key pp. 5-7, 9]"),
        ("p. 5, see there", "[cite:@key p. 5 , see there]"),
        ("12 and later", "[cite:@key 12 and later]"),
        ("emphasis added", "[cite:@key , emphasis added]"),
        (", emphasis added", "[cite:@key , emphasis added]"),
        ("p.", "[cite:@key , p.]"),
    ] {
        let citation = Citation {
            id: "key".into(),
            prefix: Vec::new(),
            suffix: words(suffix),
            mode: CitationMode::NormalCitation,
            note_num: 0,
            hash: 0,
        };
        let document = Document {
            blocks: vec![Block::Para(vec![Inline::Cite(vec![citation], Vec::new())])],
            ..Document::default()
        };
        let mut options = WriterOptions::default();
        options.extensions.insert(Extension::Citations);
        assert_eq!(OrgWriter.write(&document, &options).unwrap(), expected);
    }
}

#[test]
fn source_block_attributes_become_header_arguments() {
    let attr = Attr {
        id: Text::default(),
        classes: vec!["python".into(), "numberLines".into()],
        attributes: vec![
            ("startFrom".into(), "5".into()),
            ("session".into(), "main".into()),
        ],
    };
    let document = Document {
        blocks: vec![Block::CodeBlock(Box::new(attr), "x".into())],
        ..Document::default()
    };
    assert_eq!(
        OrgWriter
            .write(&document, &WriterOptions::default())
            .unwrap(),
        "#+begin_src python -n 5 :session main\nx\n#+end_src"
    );
}

#[test]
fn tight_list_items_keep_their_own_trailing_space() {
    let document = Document {
        blocks: vec![Block::BulletList(vec![
            vec![Block::Plain(vec![s("a")])],
            vec![
                Block::Plain(vec![s("b")]),
                Block::CodeBlock(Box::default(), "x".into()),
            ],
            vec![Block::Plain(vec![s("c")])],
        ])],
        ..Document::default()
    };
    assert_eq!(
        OrgWriter
            .write(&document, &WriterOptions::default())
            .unwrap(),
        "- a\n- b\n  #+begin_example\n  x\n  #+end_example\n\n- c"
    );
}

#[test]
fn template_text_before_the_slot_shortens_the_first_line() {
    let mut inlines = Vec::new();
    for (index, word) in "a long title with many words".split(' ').enumerate() {
        if index > 0 {
            inlines.push(Inline::Space);
        }
        inlines.push(s(word));
    }
    let document = Document {
        blocks: vec![Block::Plain(inlines)],
        ..Document::default()
    };
    let mut options = WriterOptions::default();
    options.columns = Some(20);
    options.slot = carta_core::Slot {
        column: 9,
        indent: 0,
    };
    assert_eq!(
        OrgWriter.write(&document, &options).ok().as_deref(),
        Some("a long\ntitle with many\nwords")
    );
}

fn render_at(blocks: Vec<Block>, columns: usize) -> String {
    let document = Document {
        blocks,
        ..Document::default()
    };
    let mut options = WriterOptions::default();
    options.columns = Some(columns);
    OrgWriter.write(&document, &options).unwrap()
}

#[test]
fn only_literal_words_that_open_a_line_are_guarded() {
    let para = Block::Para(vec![
        s("a"),
        Inline::Space,
        s("|b"),
        Inline::Space,
        s("\u{200b}"),
        s("#c"),
        Inline::LineBreak,
        Inline::Strong(vec![s("d")]),
    ]);
    assert_eq!(
        render_at(vec![para.clone()], 72),
        "a |b \u{200b}#c\\\\\n*d*"
    );
    assert_eq!(
        render_at(vec![para], 1),
        "a\n\u{200b}|b\n\u{200b}#c\\\\\n*d*"
    );
}

#[test]
fn ordered_start_cookie_breaks_from_its_marker_when_narrow() {
    let list = |item: Vec<Block>| {
        Block::OrderedList(
            ListAttributes {
                start: 22,
                style: carta_ast::ListNumberStyle::Decimal,
                delim: ListNumberDelim::Period,
            },
            vec![item],
        )
    };
    for (columns, expected) in [
        (1, "22.\n[@22]\n    a"),
        (8, "22.\n[@22] a"),
        (9, "22. [@22]\n    a"),
        (10, "22. [@22] a"),
    ] {
        assert_eq!(
            render_at(vec![list(vec![Block::Plain(vec![s("a")])])], columns),
            expected
        );
    }
    assert_eq!(
        render_at(vec![list(vec![Block::Plain(vec![])])], 72),
        "22. [@22]"
    );
    assert_eq!(render_at(vec![list(vec![])], 72), "22. [@22] ");
}

#[test]
fn a_headline_stays_on_one_line_in_every_wrap_mode() {
    let heading = |inlines| Document {
        blocks: vec![Block::Header(2, Box::default(), inlines)],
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
        assert_eq!(OrgWriter.write(&interior, &options).unwrap(), "** a b");
    }
    let mut options = WriterOptions::default();
    options.wrap = WrapMode::Preserve;
    assert_eq!(OrgWriter.write(&closing, &options).unwrap(), "** a b");
}

fn one_cell_table(content: Vec<Block>) -> Block {
    use carta_ast::{Alignment, Attr, Caption, Cell, ColSpec, ColWidth, TableBody, TableFoot};
    let cell = Cell {
        attr: Attr::default(),
        align: Alignment::AlignDefault,
        row_span: 1,
        col_span: 1,
        content,
    };
    Block::Table(Box::new(Table {
        attr: Attr::default(),
        caption: Caption::default(),
        col_specs: vec![ColSpec {
            align: Alignment::AlignDefault,
            width: ColWidth::ColWidthDefault,
        }],
        head: carta_ast::TableHead::default(),
        bodies: vec![TableBody {
            attr: Attr::default(),
            row_head_columns: 0,
            head: Vec::new(),
            body: vec![Row {
                attr: Attr::default(),
                cells: vec![cell],
            }],
        }],
        foot: TableFoot::default(),
    }))
}

#[test]
fn sizing_a_cell_replays_its_footnote_markers() {
    let note = |text| Inline::Note(vec![Block::Para(vec![s(text)])]);
    let cell = vec![Block::Plain(vec![
        s("s"),
        note("n"),
        note("m"),
        Inline::Space,
        Inline::Space,
    ])];
    assert_eq!(
        render_at(vec![one_cell_table(cell)], 72),
        "| s[fn:1][fn:2]   |\n\n[fn:1] n\n\n[fn:2] m"
    );
}

#[test]
fn deep_table_nesting_lays_out_in_linear_time() {
    let mut block = Block::Plain(vec![s("a")]);
    for _ in 0..64 {
        block = one_cell_table(vec![block]);
    }
    let output = render_at(vec![block], 72);
    assert_eq!(output.lines().count(), 1);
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
        OrgWriter.write(&document, &options).unwrap(),
        "- s /e f/ :: d\n  g"
    );
}

#[test]
fn a_space_before_a_bare_marker_stays() {
    for (word, marker) in [
        (".", true),
        (")", true),
        ("12)", true),
        ("-", true),
        ("a.", false),
        ("..", false),
        (").", false),
    ] {
        assert_eq!(is_list_marker(word), marker, "{word}");
    }
    assert_eq!(render(vec![Inline::Space, s(".")]), " .");
    assert_eq!(
        render_at(vec![Block::Para(vec![s("aaaa"), Inline::Space, s(")")])], 4),
        "aaaa )"
    );
}

#[test]
fn a_nested_list_ending_in_an_empty_item_sets_off_the_next_item() {
    let ordered = |items| {
        Block::OrderedList(
            ListAttributes {
                start: 1,
                style: carta_ast::ListNumberStyle::Decimal,
                delim: ListNumberDelim::Period,
            },
            items,
        )
    };
    let outer = |nested: Block| {
        Block::BulletList(vec![
            vec![Block::Plain(vec![s("a")]), nested],
            vec![Block::Plain(vec![s("b")])],
        ])
    };
    for (nested, expected) in [
        (Block::BulletList(vec![vec![]]), "- a\n  - \n\n- b"),
        (Block::BulletList(Vec::new()), "- a\n\n- b"),
        (ordered(vec![vec![]]), "- a\n  1.\n\n- b"),
        (
            Block::BulletList(vec![vec![], vec![Block::Plain(vec![s("c")])]]),
            "- a\n  - \n  - c\n- b",
        ),
        (
            Block::BulletList(vec![
                vec![Block::Para(vec![s("q")])],
                vec![Block::Plain(vec![s("r")])],
            ]),
            "- a\n  - q\n\n  - r\n- b",
        ),
    ] {
        assert_eq!(render_at(vec![outer(nested)], 72), expected);
    }
    let quoted = Block::BlockQuote(vec![ordered(vec![
        vec![Block::Plain(vec![s("q")])],
        vec![],
    ])]);
    assert_eq!(
        render_at(vec![quoted], 72),
        "#+begin_quote\n1. q\n2.\n#+end_quote"
    );
    assert_eq!(render_at(vec![ordered(vec![vec![]])], 72), "1. ");
}

#[test]
fn a_table_without_rows_keeps_its_caption_as_running_text() {
    let Block::Table(table) = &one_cell_table(Vec::new()) else {
        unreachable!()
    };
    let mut table = table.clone();
    table.bodies.clear();
    table.caption.long = vec![
        Block::Para(vec![s("first")]),
        Block::Para(vec![s("second")]),
    ];
    let mut columnless = table.clone();
    columnless.col_specs.clear();
    for table in [table, columnless] {
        assert_eq!(render_at(vec![Block::Table(table)], 72), "first\n\nsecond");
    }
}
