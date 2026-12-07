use super::*;
use carta_ast::Document;

fn render(blocks: Vec<Block>) -> String {
    let document = Document {
        blocks,
        ..Document::default()
    };
    PlainWriter
        .write(&document, &WriterOptions::default())
        .unwrap()
}

fn render_columns(blocks: Vec<Block>, columns: usize) -> String {
    let document = Document {
        blocks,
        ..Document::default()
    };
    let mut options = WriterOptions::default();
    options.columns = Some(columns);
    PlainWriter.write(&document, &options).unwrap()
}

#[test]
fn deeply_nested_tables_render_without_compounding_measurement() {
    use carta_ast::{Alignment, Cell, ColSpec, ColWidth, Row, Table, TableBody};

    fn nested_table(content: Vec<Block>) -> Block {
        let cell = Cell {
            attr: Attr::default(),
            align: Alignment::AlignDefault,
            row_span: 1,
            col_span: 1,
            content,
        };
        let filler = Cell {
            content: vec![Block::Para(vec![Inline::Str("cell".into())])],
            ..cell.clone()
        };
        let spec = ColSpec {
            align: Alignment::AlignDefault,
            width: ColWidth::ColWidthDefault,
        };
        Block::Table(Box::new(Table {
            col_specs: vec![spec.clone(), spec],
            bodies: vec![TableBody {
                body: vec![Row {
                    attr: Attr::default(),
                    cells: vec![cell, filler],
                }],
                ..TableBody::default()
            }],
            ..Table::default()
        }))
    }

    let mut block = Block::Para(vec![Inline::Str("innermost".into())]);
    for _ in 0..9 {
        block = nested_table(vec![block]);
    }
    render(vec![block]);
}

#[test]
fn table_measurement_stays_within_the_fill_column() {
    use carta_ast::{Alignment, Cell, ColSpec, ColWidth, Row, Table, TableBody};

    fn table(width: ColWidth, content: Vec<Block>) -> Block {
        Block::Table(Box::new(Table {
            col_specs: vec![ColSpec {
                align: Alignment::AlignDefault,
                width,
            }],
            bodies: vec![TableBody {
                body: vec![Row {
                    attr: Attr::default(),
                    cells: vec![Cell {
                        attr: Attr::default(),
                        align: Alignment::AlignDefault,
                        row_span: 1,
                        col_span: 1,
                        content,
                    }],
                }],
                ..TableBody::default()
            }],
            ..Table::default()
        }))
    }

    // Check oversized fractions against fill width during nested measurement.
    let inner = table(
        ColWidth::ColWidth(1e300),
        vec![Block::Para(vec![Inline::Str("inner".into())])],
    );
    let outer = table(
        ColWidth::ColWidthDefault,
        vec![inner, Block::HorizontalRule],
    );
    let rendered = render_columns(vec![outer], 40);
    // Nested borders may exceed fill width; measuring width must not determine output.
    let widest = rendered.lines().map(str::len).max().unwrap_or(0);
    assert!(widest < 80, "widest line was {widest} columns");
}

fn long_paragraph() -> Vec<Block> {
    let words: Vec<Inline> = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda"
        .split(' ')
        .flat_map(|word| [Inline::Str(word.to_owned().into()), Inline::Space])
        .collect();
    vec![Block::Para(words)]
}

#[test]
fn narrow_columns_wraps_a_paragraph_sooner() {
    let wide = render_columns(long_paragraph(), 40);
    let narrow = render_columns(long_paragraph(), 20);
    assert!(narrow.lines().count() > wide.lines().count());
    assert!(narrow.lines().all(|line| line.chars().count() <= 20));
    assert!(wide.lines().all(|line| line.chars().count() <= 40));
}

#[test]
fn omitted_columns_uses_the_default_fill_width() {
    assert_eq!(
        render(long_paragraph()),
        render_columns(long_paragraph(), 72)
    );
}

fn math_para(kind: MathType, tex: &str) -> Block {
    Block::Para(vec![Inline::Math(kind, tex.to_owned().into())])
}

fn inline(tex: &str) -> String {
    render(vec![math_para(MathType::InlineMath, tex)])
}

fn display(tex: &str) -> String {
    render(vec![math_para(MathType::DisplayMath, tex)])
}

#[test]
fn variable_with_superscript_uses_unicode_exponent() {
    assert_eq!(inline("a^2"), "a\u{b2}");
}

#[test]
fn polynomial_lays_out_with_operator_and_relation_spacing() {
    // binary operators take U+2005, the relation U+2004; digit exponents map to superscripts
    assert_eq!(
        inline("a^2 + b^2 = c^2"),
        "a\u{b2}\u{2005}+\u{2005}b\u{b2}\u{2004}=\u{2004}c\u{b2}"
    );
}

#[test]
fn subscript_falls_back_to_parenthesized_form_for_letters() {
    // A letter index has no unicode subscript glyph, so it renders parenthesized.
    assert_eq!(inline("a_n"), "a_(n)");
}

#[test]
fn greek_letters_render_as_their_codepoints() {
    assert_eq!(
        inline("\\alpha + \\beta"),
        "\u{3b1}\u{2005}+\u{2005}\u{3b2}"
    );
}

#[test]
fn blackboard_bold_renders_as_letterlike_symbol() {
    assert_eq!(inline("\\mathbb{R}"), "\u{211d}");
}

#[test]
fn accent_renders_as_combining_mark() {
    assert_eq!(inline("\\bar{x}"), "x\u{304}");
}

#[test]
fn integral_uses_unicode_scripts_and_thin_space() {
    // the integral carries its limits as unicode sub/superscripts; `\,` renders as U+2006
    assert_eq!(
        display("\\int_0^1 x \\, dx"),
        "\u{222b}\u{2080}\u{b9}x\u{2006}dx"
    );
}

#[test]
fn inline_fallback_emits_verbatim_single_dollars() {
    assert_eq!(inline("\\frac{1}{2}"), "$\\frac{1}{2}$");
}

#[test]
fn display_fallback_emits_verbatim_double_dollars() {
    assert_eq!(display("\\sqrt{x}"), "$$\\sqrt{x}$$");
}

#[test]
fn inline_fallback_trims_edge_whitespace() {
    assert_eq!(inline("\\sqrt{x} "), "$\\sqrt{x}$");
    assert_eq!(inline(" \\sqrt{x}"), "$\\sqrt{x}$");
    assert_eq!(inline("  \\sqrt{x}  "), "$\\sqrt{x}$");
    assert_eq!(inline("\\sqrt{x}   y"), "$\\sqrt{x}   y$");
}

#[test]
fn display_fallback_keeps_edge_whitespace() {
    assert_eq!(display("\\sqrt{x} "), "$$\\sqrt{x} $$");
    assert_eq!(display(" \\sqrt{x}"), "$$ \\sqrt{x}$$");
}

#[test]
fn inline_fallback_of_lone_backslash() {
    assert_eq!(inline("\\"), "$\\$");
}

#[test]
fn math_flows_inside_surrounding_text() {
    let blocks = vec![Block::Para(vec![
        Inline::Str("value".to_owned().into()),
        Inline::Space,
        Inline::Math(MathType::InlineMath, "E = mc^2".to_owned().into()),
    ])];
    assert_eq!(render(blocks), "value E\u{2004}=\u{2004}mc\u{b2}");
}

/// Render a single subscript/superscript run from a plain string of inner text.
fn sub(text: &str) -> String {
    render(vec![Block::Para(vec![Inline::Subscript(vec![
        Inline::Str(text.to_owned().into()),
    ])])])
}
fn sup(text: &str) -> String {
    render(vec![Block::Para(vec![Inline::Superscript(vec![
        Inline::Str(text.to_owned().into()),
    ])])])
}

#[test]
fn ordinary_subscript_digits_use_subscript_glyphs() {
    assert_eq!(sub("12"), "\u{2081}\u{2082}");
    assert_eq!(sub("-1"), "\u{208b}\u{2081}");
    assert_eq!(sub("+1"), "\u{208a}\u{2081}");
    assert_eq!(sub("=1"), "\u{208c}\u{2081}");
    assert_eq!(sub("(1)"), "\u{208d}\u{2081}\u{208e}");
}

#[test]
fn math_minus_has_no_subscript_glyph_so_the_run_flips_to_superscript() {
    // U+2212 exists only in the superscript script, so the run maps wholly to superscripts
    assert_eq!(sub("\u{2212}1"), "\u{207b}\u{00b9}");
    assert_eq!(sub("\u{2212}2"), "\u{207b}\u{00b2}");
    assert_eq!(sub("\u{2212}"), "\u{207b}");
    assert_eq!(sub("1\u{2212}2"), "\u{00b9}\u{207b}\u{00b2}");
    assert_eq!(sup("\u{2212}1"), "\u{207b}\u{00b9}");
}

#[test]
fn run_that_maps_under_neither_script_falls_back_to_parentheses() {
    // A letter beside the math minus maps under neither script, so the whole run is parenthesized.
    assert_eq!(sub("\u{2212}a"), "_(\u{2212}a)");
    assert_eq!(sub("1\u{2212}a"), "_(1\u{2212}a)");
}

#[test]
fn math_spaces_pass_through_the_script_mappers_unchanged() {
    assert_eq!(
        sub("\u{2004}=\u{2004}1"),
        "\u{2004}\u{208c}\u{2004}\u{2081}"
    );
    assert_eq!(sub("1\u{2005}2"), "\u{2081}\u{2005}\u{2082}");
    assert_eq!(sub("1\u{2006}2"), "\u{2081}\u{2006}\u{2082}");
    assert_eq!(sub("1\u{2009}2"), "\u{2081}\u{2009}\u{2082}");
    assert_eq!(sub("1\u{00a0}2"), "\u{2081}\u{00a0}\u{2082}");
    assert_eq!(
        sup("\u{2004}=\u{2004}1"),
        "\u{2004}\u{207c}\u{2004}\u{00b9}"
    );
}

#[test]
fn non_space_separators_and_format_marks_do_not_pass_through() {
    // A line/paragraph separator or zero-width mark is not a space, so it forces the fallback.
    assert!(!is_script_space('\u{2028}')); // line separator (Zl)
    assert!(!is_script_space('\u{2029}')); // paragraph separator (Zp)
    assert!(!is_script_space('\u{200b}')); // zero-width space (Cf)
    assert!(!is_script_space('\u{0085}')); // next line (Cc)
    assert!(!is_script_space('\u{feff}')); // byte-order mark (Cf)
    assert_eq!(sub("1\u{2028}2"), "_(1\u{2028}2)");
    for ch in [
        ' ', '\t', '\n', '\u{000b}', '\u{000c}', '\r', '\u{00a0}', '\u{1680}', '\u{2000}',
        '\u{200a}', '\u{202f}', '\u{205f}', '\u{3000}',
    ] {
        assert!(
            is_script_space(ch),
            "expected {:#x} to be a script space",
            ch as u32
        );
    }
}

#[test]
fn formatted_subscript_content_flips_the_whole_run_to_superscript() {
    let flipped = render(vec![Block::Para(vec![Inline::Subscript(vec![
        Inline::Emph(vec![Inline::Str("2".to_owned().into())]),
    ])])]);
    assert_eq!(flipped, "\u{00b2}");
    let fallback = render(vec![Block::Para(vec![Inline::Subscript(vec![
        Inline::Emph(vec![Inline::Str("a".to_owned().into())]),
    ])])]);
    assert_eq!(fallback, "_(a)");
}

#[test]
fn absurd_column_width_stays_bounded() {
    use carta_ast::{
        Alignment, Caption, Cell, ColSpec, ColWidth, Row, Table, TableBody, TableFoot, TableHead,
    };
    let cell = Cell {
        attr: Attr::default(),
        align: Alignment::AlignLeft,
        row_span: 1,
        col_span: 1,
        content: vec![Block::Para(vec![Inline::Str("x".to_owned().into())])],
    };
    let table = Table {
        attr: Attr::default(),
        caption: Caption::default(),
        col_specs: vec![ColSpec {
            align: Alignment::AlignLeft,
            width: ColWidth::ColWidth(1.9e53),
        }],
        head: TableHead::default(),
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
    };
    // a fractional spec far past the line must not inflate the rule into a huge allocation
    let output = render(vec![Block::Table(Box::new(table))]);
    assert!(
        output.len() < 1_000,
        "unbounded table output: {} bytes",
        output.len()
    );
}

#[test]
fn gutenberg_preserves_emphasis_and_merges_heading_margins() {
    let document = Document {
        blocks: vec![
            Block::Header(1, Box::default(), vec![Inline::Str("First Straße".into())]),
            Block::Header(1, Box::default(), vec![Inline::Str("Second".into())]),
            Block::Para(vec![
                Inline::Emph(vec![Inline::Str("soft words".into())]),
                Inline::Space,
                Inline::Strong(vec![Inline::Str("strong Straße".into())]),
            ]),
            Block::Header(2, Box::default(), vec![Inline::Str("Subheading".into())]),
            Block::Para(vec![Inline::Str("last".into())]),
        ],
        ..Document::default()
    };
    let mut options = WriterOptions::default();
    options.extensions.insert(Extension::Gutenberg);
    assert_eq!(
        PlainWriter.write(&document, &options).unwrap(),
        "\n\nFIRST STRASSE\n\n\n\nSECOND\n\n\n_soft words_ STRONG STRASSE\n\n\nSubheading\n\nlast"
    );
    let quoted = Document {
        blocks: vec![Block::BlockQuote(vec![
            Block::Header(1, Box::default(), vec![Inline::Str("Title".into())]),
            Block::Para(vec![Inline::Str("body".into())]),
        ])],
        ..Document::default()
    };
    assert_eq!(
        PlainWriter.write(&quoted, &options).unwrap(),
        "  \n\n\n\n  TITLE\n\n\n  body"
    );
    options.extensions.remove(Extension::Gutenberg);
    assert_eq!(
        PlainWriter.write(&document, &options).unwrap(),
        "First Straße\n\nSecond\n\nsoft words strong Straße\n\nSubheading\n\nlast"
    );
}

#[test]
fn script_spaces_join_the_line_unless_the_content_is_parenthesized() {
    let para = |script: Inline| {
        render(vec![Block::Para(vec![
            Inline::Str("x".to_owned().into()),
            Inline::Space,
            script,
            Inline::Space,
            Inline::Str("z".to_owned().into()),
        ])])
    };
    let word = |text: &str| Inline::Str(text.to_owned().into());
    assert_eq!(para(Inline::Superscript(vec![Inline::Space])), "x z");
    assert_eq!(
        para(Inline::Subscript(vec![
            Inline::Space,
            word("1"),
            Inline::Space
        ])),
        "x \u{2081} z"
    );
    assert_eq!(
        para(Inline::Superscript(vec![
            Inline::Space,
            word("y"),
            Inline::Space
        ])),
        "x ^(y) z"
    );
    assert_eq!(
        para(Inline::Subscript(vec![
            Inline::Space,
            Inline::Emph(vec![word("2")]),
            Inline::Space,
        ])),
        "x \u{b2} z"
    );
}

fn word(text: &str) -> Inline {
    Inline::Str(text.into())
}

#[test]
fn container_openings_keep_their_marker_line() {
    use carta_ast::{
        Alignment, Cell, ColSpec, ColWidth, ListNumberDelim, ListNumberStyle, Row, Table, TableBody,
    };
    let cell = Cell {
        attr: Attr::default(),
        align: Alignment::AlignDefault,
        row_span: 1,
        col_span: 1,
        content: vec![Block::Plain(vec![word("cell")])],
    };
    let table = Block::Table(Box::new(Table {
        col_specs: vec![ColSpec {
            align: Alignment::AlignDefault,
            width: ColWidth::ColWidthDefault,
        }],
        bodies: vec![TableBody {
            body: vec![Row {
                attr: Attr::default(),
                cells: vec![cell],
            }],
            ..TableBody::default()
        }],
        ..Table::default()
    }));
    assert_eq!(
        render(vec![Block::BulletList(vec![vec![table]])]),
        "- ------\n    cell\n    ------"
    );
    assert_eq!(
        render(vec![Block::BulletList(vec![vec![
            Block::Plain(Vec::new()),
            Block::Plain(vec![word("y")]),
        ]])]),
        "- \n  y"
    );
    assert_eq!(
        render(vec![Block::BulletList(vec![vec![Block::Div(
            Box::default(),
            vec![Block::Plain(vec![Inline::Space, word("t")])],
        )]])]),
        "-  t"
    );
    let attributes = ListAttributes {
        start: 1,
        style: ListNumberStyle::Decimal,
        delim: ListNumberDelim::Period,
    };
    let rule = Block::OrderedList(attributes, vec![vec![Block::HorizontalRule]]);
    assert_eq!(
        render_columns(vec![rule], 20),
        format!("1.  \n\n    {}", "-".repeat(20))
    );
}

#[test]
fn definition_term_keeps_its_spaces_and_drops_empty_lines() {
    let term = vec![
        Inline::Space,
        word("t"),
        Inline::LineBreak,
        Inline::LineBreak,
        word("u"),
    ];
    assert_eq!(
        render(vec![Block::DefinitionList(vec![(
            term,
            vec![vec![Block::Plain(vec![word("d")])]],
        )])]),
        " t\nu\n  d"
    );
}

#[test]
fn simple_table_header_needs_a_cell_with_a_block() {
    use carta_ast::{
        Alignment, Attr, Cell, ColSpec, ColWidth, Inline, Row, Table, TableBody, TableHead,
    };
    let cell = |content: Vec<Block>| Cell {
        attr: Attr::default(),
        align: Alignment::AlignDefault,
        row_span: 1,
        col_span: 1,
        content,
    };
    let row = |content: Vec<Block>| Row {
        attr: Attr::default(),
        cells: vec![cell(content)],
    };
    let table = |head: Vec<Block>| {
        Block::Table(Box::new(Table {
            col_specs: vec![ColSpec {
                align: Alignment::AlignDefault,
                width: ColWidth::ColWidthDefault,
            }],
            head: TableHead {
                attr: Attr::default(),
                rows: vec![row(head)],
            },
            bodies: vec![TableBody {
                body: vec![
                    row(vec![]),
                    row(vec![Block::Plain(vec![Inline::Str("y".into())])]),
                ],
                ..TableBody::default()
            }],
            ..Table::default()
        }))
    };
    // An empty header line and an empty single-cell row both leave no line behind.
    assert_eq!(
        render(vec![table(vec![Block::Plain(vec![])])]),
        "  ---\n  y"
    );
    assert_eq!(render(vec![table(vec![])]), "  ---\n  y\n  ---");
}

#[test]
fn tab_stop_sets_ordered_fields_code_indent_and_note_labels() {
    use carta_ast::{ListNumberDelim, ListNumberStyle};
    let document = Document {
        blocks: vec![
            Block::OrderedList(
                ListAttributes {
                    start: 1,
                    style: ListNumberStyle::Decimal,
                    delim: ListNumberDelim::Period,
                },
                vec![vec![Block::Plain(vec![
                    Inline::Str("a".into()),
                    Inline::Note(vec![Block::Para(vec![Inline::Str("n".into())])]),
                ])]],
            ),
            Block::CodeBlock(Box::default(), "x".into()),
        ],
        ..Document::default()
    };
    let mut options = WriterOptions::default();
    options.tab_stop = Some(8);
    assert_eq!(
        PlainWriter.write(&document, &options).unwrap(),
        "1.      a[1]\n\n        x\n\n[1]   n"
    );
}

#[test]
fn title_block_ends_only_the_lines_that_hold_text() {
    use carta_ast::MetaValue;

    let block = |entries: Vec<(&str, MetaValue)>| {
        let document = Document {
            meta: entries
                .into_iter()
                .map(|(key, value)| (key.into(), value))
                .collect(),
            ..Document::default()
        };
        PlainWriter
            .title_block(&document, &WriterOptions::default())
            .unwrap()
    };
    let text = |value: &str| MetaValue::MetaInlines(vec![Inline::Str(value.into())]);
    assert_eq!(block(Vec::new()), None);
    assert_eq!(block(vec![("title", text("t"))]).unwrap(), "t\n\0");
    assert_eq!(block(vec![("date", text("d"))]).unwrap(), "\n\0d");
    assert_eq!(block(vec![("lang", text("en"))]).unwrap(), "\n\0");
    let authors = MetaValue::MetaList(vec![text("a"), MetaValue::MetaBool(true)]);
    assert_eq!(
        block(vec![("author", authors), ("title", text("t"))]).unwrap(),
        "t\n\0"
    );
    let blank = MetaValue::MetaBlocks(vec![Block::Plain(Vec::new())]);
    assert_eq!(
        block(vec![("author", text("a")), ("date", blank)]).unwrap(),
        "\n\0a\n\n"
    );
}
