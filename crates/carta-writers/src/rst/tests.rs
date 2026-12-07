use super::*;

use super::block::{join_loose_items, show_dimension};
use super::inline::escape;
use carta_ast::{Attr, Citation, CitationMode, ColWidth, QuoteType, Row, Table, Target};

fn unit(simple: bool, text: &str) -> (bool, String) {
    (simple, text.to_string())
}

#[test]
fn escape_flanking_tests_see_the_neighbor_before_a_trigger() {
    assert_eq!(escape("text *star", false), "text \\*star");
    assert_eq!(escape("text* tail", false), "text\\* tail");
    assert_eq!(escape("a*b", false), "a*b");
}

#[test]
fn escape_underscore_depends_on_both_neighbors() {
    assert_eq!(escape("snake_case", false), "snake_case");
    assert_eq!(escape("word_ end", false), "word\\_ end");
    assert_eq!(escape("tail_", false), "tail\\_");
}

#[test]
fn escape_multibyte_neighbors_survive_the_verbatim_copy() {
    assert_eq!(escape("caf\u{e9}_x", false), "caf\u{e9}_x");
    assert_eq!(escape("\u{e9} *x", true), "\u{e9} \\*x");
}

#[test]
fn escape_treats_non_ascii_punctuation_as_a_markup_boundary() {
    assert_eq!(escape("\u{2026}**", false), "\u{2026}\\*\\*");
    assert_eq!(escape("\u{2019}*+", false), "\u{2019}\\*+");
    assert_eq!(escape("\u{2026}_w", false), "\u{2026}\\_w");
    assert_eq!(escape("a|\u{2026}", false), "a\\|\u{2026}");
    assert_eq!(
        escape("\u{ff08}*a*\u{ff09}", false),
        "\u{ff08}\\*a\\*\u{ff09}"
    );
    assert_eq!(escape("\u{2026}**", true), "...\\*\\*");
    assert_eq!(escape("\u{203f}*a", false), "\u{203f}*a");
}

#[test]
fn smart_punctuation_keeps_literal_dash_and_dot_runs() {
    for (text, expected) in [
        ("a--b", "a\\--b"),
        ("a---b", "a\\-\\--b"),
        ("a...b", "a\\...b"),
        ("a....b", "a\\.\\...b"),
        ("\u{e9}...x--y", "\u{e9}\\...x\\--y"),
    ] {
        assert_eq!(escape(text, true), expected);
        assert_eq!(escape(text, false), text);
    }
    assert_eq!(escape("\u{2013} \u{2014} \u{2026}", true), "-- --- ...");
}

#[test]
fn smart_punctuation_leaves_code_literal() {
    let mut options = WriterOptions::default();
    options.extensions.insert(Extension::Smart);
    let document = Document {
        blocks: vec![
            Block::Para(vec![Inline::Str("-- ...".into())]),
            Block::CodeBlock(Box::default(), "-- ...".into()),
        ],
        ..Document::default()
    };
    let output = RstWriter.write(&document, &options).unwrap();
    assert!(output.contains("\\-- \\..."));
    assert!(output.contains("-- ..."));
}

#[test]
fn all_single_line_units_join_tightly() {
    let joined = join_loose_items(vec![unit(true, "a"), unit(true, "b"), unit(true, "c")]);
    assert_eq!(joined, "a\nb\nc");
}

#[test]
fn all_multi_line_units_join_loosely() {
    let joined = join_loose_items(vec![unit(false, "a"), unit(false, "b")]);
    assert_eq!(joined, "a\n\nb");
}

#[test]
fn the_gap_below_a_unit_follows_that_unit_not_the_whole_list() {
    let joined = join_loose_items(vec![
        unit(true, "one"),
        unit(false, "two\n\n  - sub"),
        unit(true, "three"),
    ]);
    assert_eq!(joined, "one\ntwo\n\n  - sub\n\nthree");
}

#[test]
fn empty_units_are_dropped_and_do_not_set_the_gap() {
    let joined = join_loose_items(vec![unit(false, ""), unit(true, "a"), unit(true, "b")]);
    assert_eq!(joined, "a\nb");
}

#[test]
fn show_dimension_normalizes_lengths() {
    assert_eq!(show_dimension("1.0in"), Some("1in".to_owned()));
    assert_eq!(show_dimension("2in"), Some("2in".to_owned()));
    assert_eq!(show_dimension("0.5in"), Some("0.5in".to_owned()));
    assert_eq!(show_dimension("50%"), Some("50.0%".to_owned()));
    assert_eq!(show_dimension("200px"), Some("200px".to_owned()));
    assert_eq!(show_dimension("200"), Some("200px".to_owned()));
    assert_eq!(show_dimension("4ex"), None);
}

#[test]
fn substitution_names_stay_unique() {
    let mut state = State::default();
    assert_eq!(state.substitution_name("image".to_owned()), "image");
    assert_eq!(state.substitution_name("image".to_owned()), "image1");
    assert_eq!(state.substitution_name("logo".to_owned()), "logo");
    assert_eq!(state.substitution_name(String::new()), "image2");
    assert_eq!(state.substitution_name("image".to_owned()), "image3");
}

#[test]
fn image_run_names_dedupe_across_registrations() {
    // Shared image labels need distinct substitution names.
    let link = Inline::Link(
        Box::default(),
        vec![Inline::Str("L".into())],
        Box::new(Target {
            url: "http://x".into(),
            ..Default::default()
        }),
    );
    let with_link = Inline::Image(
        Box::default(),
        vec![Inline::Str("dup".into()), Inline::Space, link],
        Box::new(Target {
            url: "a.png".into(),
            ..Default::default()
        }),
    );
    let plain = Inline::Image(
        Box::default(),
        vec![Inline::Str("dup".into())],
        Box::new(Target {
            url: "b.png".into(),
            ..Default::default()
        }),
    );
    let doc = Document {
        blocks: vec![Block::Para(vec![with_link]), Block::Para(vec![plain])],
        ..Document::default()
    };
    let out = RstWriter.write(&doc, &WriterOptions::default()).unwrap();
    assert_eq!(out.matches(".. |dup| image::").count(), 1);
    assert!(out.contains(".. |image1| image:: b.png"));
}

#[test]
fn table_measurement_keeps_note_numbers_and_image_names() {
    use carta_ast::{Alignment, Cell, ColSpec, TableBody};

    let image = Inline::Image(
        Box::default(),
        Vec::new(),
        Box::new(Target {
            url: "a.png".into(),
            ..Target::default()
        }),
    );
    let note = Inline::Note(vec![Block::Para(vec![Inline::Str("note".into())])]);
    let cell = Cell {
        attr: Attr::default(),
        align: Alignment::AlignDefault,
        row_span: 1,
        col_span: 1,
        content: vec![Block::Para(vec![
            Inline::Str("long".into()),
            Inline::Space,
            Inline::Str("cell".into()),
            Inline::Space,
            Inline::Str("text".into()),
            Inline::Space,
            note,
            Inline::Space,
            image,
        ])],
    };
    let spec = ColSpec {
        align: Alignment::AlignDefault,
        width: ColWidth::ColWidthDefault,
    };
    let mut anchored_cell = cell.clone();
    if let Some(Block::Para(inlines)) = anchored_cell.content.first_mut() {
        inlines.insert(
            0,
            Inline::Span(
                Box::new(Attr {
                    id: "cell".into(),
                    ..Attr::default()
                }),
                Vec::new(),
            ),
        );
    }
    let document = Document {
        blocks: vec![Block::Table(Box::new(Table {
            col_specs: vec![spec.clone(), spec],
            bodies: vec![TableBody {
                body: vec![Row {
                    cells: vec![anchored_cell, cell],
                    ..Row::default()
                }],
                ..TableBody::default()
            }],
            ..Table::default()
        }))],
        ..Document::default()
    };
    for (columns, border) in [(72, '='), (10, '+')] {
        let mut options = WriterOptions::default();
        options.columns = Some(columns);
        let output = RstWriter.write(&document, &options).unwrap();
        assert!(output.starts_with(border));
        assert_eq!(output.matches(".. _cell:").count(), 1);
        if border == '+' {
            let width = output.lines().next().unwrap().len();
            assert!(
                output
                    .lines()
                    .filter(|line| line.starts_with('|'))
                    .all(|line| line.len() == width)
            );
        }
        for number in 1..=2 {
            assert_eq!(output.matches(&format!(" [{number}]_")).count(), 1);
            assert_eq!(output.matches(&format!(".. [{number}]\n")).count(), 1);
            assert_eq!(
                output
                    .matches(&format!(".. |image{number}| image:: a.png"))
                    .count(),
                1
            );
        }
        assert!(!output.contains(".. [3]"));
        assert!(!output.contains("image3"));
    }
}

#[test]
fn deeply_nested_tables_render_without_compounding_measurement() {
    use carta_ast::{Alignment, Cell, ColSpec, TableBody};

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
    for _ in 0..16 {
        block = nested_table(vec![block]);
    }
    let doc = Document {
        blocks: vec![block],
        ..Document::default()
    };
    RstWriter
        .write(&doc, &WriterOptions::default())
        .expect("write");
}

#[test]
fn column_spans_wider_than_the_line_fall_back_to_a_grid_table() {
    use carta_ast::{Alignment, Cell, ColSpec, TableBody};

    let cell = |text: &str, col_span| Cell {
        attr: Attr::default(),
        align: Alignment::AlignDefault,
        row_span: 1,
        col_span,
        content: vec![Block::Plain(vec![Inline::Str(text.into())])],
    };
    let spec = ColSpec {
        align: Alignment::AlignDefault,
        width: ColWidth::ColWidthDefault,
    };
    let rows = vec![
        Row {
            cells: vec![cell("a", i64::MAX), cell("b", i64::MAX)],
            ..Row::default()
        },
        Row {
            cells: vec![cell("c", 1), cell("d", 1)],
            ..Row::default()
        },
    ];
    let document = Document {
        blocks: vec![Block::Table(Box::new(Table {
            col_specs: vec![spec.clone(), spec],
            bodies: vec![TableBody {
                body: rows,
                ..TableBody::default()
            }],
            ..Table::default()
        }))],
        ..Document::default()
    };
    let output = RstWriter
        .write(&document, &WriterOptions::default())
        .unwrap();
    assert_eq!(
        output,
        "+---+---+\n| a     |\n+---+---+\n| c | d |\n+---+---+"
    );
}

#[test]
fn deeply_nested_links_render_each_label_once() {
    // a probing render per ancestor would be exponential down a chain of links in labels
    let mut inline = Inline::Str("innermost".into());
    for level in 0..24 {
        inline = Inline::Link(
            Box::default(),
            vec![Inline::Str("label".into()), Inline::Space, inline],
            Box::new(Target {
                url: format!("https://example.com/{level}").into(),
                ..Target::default()
            }),
        );
    }
    let doc = Document {
        blocks: vec![Block::Para(vec![inline])],
        ..Document::default()
    };
    RstWriter
        .write(&doc, &WriterOptions::default())
        .expect("write");
}

#[test]
fn a_run_flush_against_a_math_directive_keeps_the_null_separator() {
    use carta_ast::MathType;

    let math = |tex: &str| Inline::Math(MathType::DisplayMath, tex.into());
    let doc = Document {
        blocks: vec![Block::Para(vec![
            Inline::Str("a".into()),
            math("x"),
            Inline::Str("b".into()),
            Inline::Space,
            math("y"),
            Inline::Str("c".into()),
        ])],
        ..Document::default()
    };
    let out = RstWriter.write(&doc, &WriterOptions::default()).unwrap();
    assert_eq!(out, "a\\ \n\n.. math:: x\n\n\\ b\n\n.. math:: y\n\n\\ c");
}

#[test]
fn only_the_first_math_directive_hands_a_spaced_run_back_the_flow() {
    use carta_ast::MathType;

    let math = |tex: &str| Inline::Math(MathType::DisplayMath, tex.into());
    let spaced = |blocks| Document {
        blocks,
        ..Document::default()
    };
    let doc = spaced(vec![Block::Para(vec![
        Inline::Str("a".into()),
        Inline::Space,
        math("x"),
        Inline::Space,
        Inline::Str("b".into()),
        Inline::Space,
        math("y"),
        Inline::Space,
        Inline::Str("c".into()),
    ])]);
    let out = RstWriter.write(&doc, &WriterOptions::default()).unwrap();
    assert_eq!(out, "a\n\n.. math:: x\n\n\\ b\n\n.. math:: y\n\nc");

    let broken = spaced(vec![Block::Para(vec![
        Inline::Str("a".into()),
        Inline::Space,
        math("x"),
        Inline::SoftBreak,
        Inline::Str("b".into()),
    ])]);
    let out = RstWriter.write(&broken, &WriterOptions::default()).unwrap();
    assert_eq!(out, "a\n\n.. math:: x\n\nb");
}

#[test]
fn figures_keep_names_captions_and_non_image_content() {
    let image = Inline::Image(
        Box::default(),
        vec![Inline::Str("Alt".into())],
        Box::new(Target {
            url: "image.png".into(),
            title: "".into(),
        }),
    );
    let paragraph = |text: &str| Block::Para(vec![Inline::Str(text.into())]);
    for (blocks, expected) in [
        (
            Vec::new(),
            ".. container:: figure\n   :name: named\n\n   Caption",
        ),
        (
            vec![Block::Plain(vec![image.clone()])],
            ".. figure:: image.png\n   :name: named\n   :alt: Alt\n\n   Caption",
        ),
        (
            vec![
                paragraph("Before"),
                Block::Plain(vec![image.clone()]),
                paragraph("After"),
            ],
            ".. container:: figure\n   :name: named\n\n   Before\n\n   |Alt|\n   After\n\n   Caption\n\n.. |Alt| image:: image.png",
        ),
        (
            vec![Block::Para(vec![
                Inline::Str("Before".into()),
                Inline::Space,
                image,
            ])],
            ".. container:: figure\n   :name: named\n\n   Before |Alt|\n\n   Caption\n\n.. |Alt| image:: image.png",
        ),
    ] {
        let document = Document {
            blocks: vec![Block::Figure(
                Box::new(Attr {
                    id: "named".into(),
                    ..Attr::default()
                }),
                Box::new(carta_ast::Caption {
                    long: vec![paragraph("Caption")],
                    ..carta_ast::Caption::default()
                }),
                blocks,
            )],
            ..Document::default()
        };
        let output = RstWriter
            .write(&document, &WriterOptions::default())
            .unwrap();
        assert_eq!(output, expected);
    }
}

#[test]
fn inline_targets_keep_text_and_empty_destinations() {
    let document = Document {
        blocks: vec![Block::Para(vec![
            Inline::Span(
                Box::new(Attr {
                    id: "empty".into(),
                    ..Attr::default()
                }),
                Vec::new(),
            ),
            Inline::Emph(vec![Inline::Span(
                Box::new(Attr {
                    id: "named".into(),
                    ..Attr::default()
                }),
                vec![Inline::Str("Text".into())],
            )]),
        ])],
        ..Document::default()
    };
    assert_eq!(
        RstWriter
            .write(&document, &WriterOptions::default())
            .unwrap(),
        ".. _empty:\n\n.. _named:\n\n*Text*"
    );
}

#[test]
fn caption_targets_stay_outside_the_caption_and_note_targets_stay_inside_notes() {
    let anchor = |id: &str, text: &str| {
        Inline::Span(
            Box::new(Attr {
                id: id.into(),
                ..Attr::default()
            }),
            vec![Inline::Str(text.into())],
        )
    };
    let document = Document {
        blocks: vec![Block::Figure(
            Box::default(),
            Box::new(carta_ast::Caption {
                long: vec![Block::Para(vec![
                    anchor("caption", "Caption"),
                    Inline::Note(vec![Block::Para(vec![anchor("note", "Note")])]),
                ])],
                ..carta_ast::Caption::default()
            }),
            vec![Block::Plain(vec![Inline::Image(
                Box::default(),
                Vec::new(),
                Box::new(Target {
                    url: "a.png".into(),
                    ..Target::default()
                }),
            )])],
        )],
        ..Document::default()
    };
    assert_eq!(
        RstWriter
            .write(&document, &WriterOptions::default())
            .unwrap(),
        ".. _caption:\n\n.. figure:: a.png\n\n   Caption [1]_\n\n.. [1]\n   .. _note:\n\n   Note"
    );
}

fn write_blocks(blocks: Vec<Block>) -> String {
    let document = Document {
        blocks,
        ..Document::default()
    };
    RstWriter
        .write(&document, &WriterOptions::default())
        .unwrap()
}

fn text(word: &str) -> Inline {
    Inline::Str(word.into())
}

#[test]
fn a_note_opening_on_a_list_or_empty_paragraph_leaves_a_blank_line_under_its_label() {
    let note = |blocks: Vec<Block>| write_blocks(vec![Block::Para(vec![Inline::Note(blocks)])]);
    assert_eq!(
        note(vec![Block::BulletList(vec![vec![Block::Plain(vec![
            text("a")
        ])]])]),
        " [1]_\n\n.. [1]\n\n   - a"
    );
    assert_eq!(
        note(vec![Block::Para(Vec::new()), Block::Para(vec![text("b")])]),
        " [1]_\n\n.. [1]\n\n   b"
    );
    assert_eq!(
        note(vec![Block::Plain(Vec::new()), Block::Para(vec![text("b")])]),
        " [1]_\n\n.. [1]\n   b"
    );
}

#[test]
fn passthrough_ends_open_like_plain_text() {
    let raw = |source: &str| Block::RawBlock(carta_ast::Format("rst".into()), source.into());
    assert_eq!(
        write_blocks(vec![raw("raw"), Block::Para(vec![text("z")])]),
        "raw\nz"
    );
    assert_eq!(
        write_blocks(vec![raw("raw\n\n"), Block::HorizontalRule]),
        format!("raw\n\n{}", "-".repeat(14))
    );
    assert_eq!(
        write_blocks(vec![
            raw("raw"),
            Block::BlockQuote(vec![Block::Para(vec![text("q")])])
        ]),
        "raw\n..\n\n   q"
    );
    assert_eq!(
        write_blocks(vec![
            Block::Plain(vec![text("a")]),
            Block::Para(Vec::new()),
            Block::Para(vec![text("z")])
        ]),
        "a\n\nz"
    );
}

#[test]
fn cell_width_counts_spaces_at_the_edges_of_its_text() {
    use carta_ast::{Alignment, Cell, ColSpec};

    let cell = |inlines: Vec<Inline>| Cell {
        attr: Attr::default(),
        align: Alignment::AlignDefault,
        row_span: 1,
        col_span: 1,
        content: vec![Block::Para(inlines)],
    };
    let table = Block::Table(Box::new(Table {
        col_specs: vec![ColSpec {
            align: Alignment::AlignDefault,
            width: ColWidth::ColWidthDefault,
        }],
        bodies: vec![carta_ast::TableBody {
            body: vec![Row {
                cells: vec![cell(vec![Inline::Space, text("abc"), Inline::Space])],
                ..Row::default()
            }],
            ..carta_ast::TableBody::default()
        }],
        ..Table::default()
    }));
    assert_eq!(write_blocks(vec![table]), "+-------+\n| abc   |\n+-------+");
}

#[test]
fn caption_space_runs_collapse_and_no_line_opens_with_one_after_a_break() {
    use carta_ast::Caption;

    let caption = Caption {
        short: None,
        long: vec![Block::Plain(vec![
            Inline::Str("c".into()),
            Inline::Space,
            Inline::Space,
            Inline::LineBreak,
            Inline::Space,
            Inline::Str("t".into()),
            Inline::Space,
            Inline::SoftBreak,
            Inline::Str("u".into()),
        ])],
    };
    let document = Document {
        blocks: vec![Block::Table(Box::new(Table {
            caption,
            ..Table::default()
        }))],
        ..Document::default()
    };
    let output = RstWriter
        .write(&document, &WriterOptions::default())
        .unwrap();
    assert_eq!(output, ".. table:: c\nt u");
}

#[test]
fn a_preserved_soft_break_in_a_term_stays_on_the_term_line() {
    let document = Document {
        blocks: vec![Block::DefinitionList(vec![(
            vec![text("s"), Inline::SoftBreak, text("x")],
            vec![vec![Block::Plain(vec![
                text("d"),
                Inline::SoftBreak,
                text("g"),
            ])]],
        )])],
        ..Document::default()
    };
    let mut options = WriterOptions::default();
    options.wrap = WrapMode::Preserve;
    assert_eq!(
        RstWriter.write(&document, &options).unwrap(),
        "s x\n   d\n   g"
    );
}

#[test]
fn escape_leaves_an_underscore_before_a_word_bare_after_an_opening_bracket() {
    assert_eq!(escape("\u{ff08}_w", false), "\u{ff08}_w");
    assert_eq!(escape("\u{201a}_w", false), "\u{201a}_w");
    assert_eq!(escape("\u{ff09}_w", false), "\u{ff09}\\_w");
    assert_eq!(escape("\u{ff08}_ x", false), "\u{ff08}\\_ x");
}

#[test]
fn quotation_marks_keep_edge_spaces_inside() {
    use carta_ast::QuoteType;

    let quoted = |inlines: Vec<Inline>| Inline::Quoted(QuoteType::DoubleQuote, inlines);
    assert_eq!(
        write_blocks(vec![Block::Para(vec![
            text("a"),
            quoted(vec![Inline::Space, text("q"), Inline::Space]),
            text("x"),
        ])]),
        "a\u{201c} q \u{201d}x"
    );
    assert_eq!(
        write_blocks(vec![Block::Para(vec![
            Inline::Strong(vec![text("s")]),
            quoted(vec![Inline::Space, text("q")]),
        ])]),
        "**s**\\ \u{201c} q\u{201d}"
    );
}

#[test]
fn display_math_keeps_its_whitespace() {
    use carta_ast::MathType;

    let math = |tex: &str| {
        write_blocks(vec![Block::Para(vec![Inline::Math(
            MathType::DisplayMath,
            tex.into(),
        )])])
    };
    assert_eq!(math(" a\t"), ".. math::  a\t");
    assert_eq!(math("a\n \nb\n"), ".. math::\n\n   a\n    \n   b");
}

fn para(inlines: Vec<Inline>) -> String {
    write_blocks(vec![Block::Para(inlines)])
}

fn emph(word: &str) -> Inline {
    Inline::Emph(vec![text(word)])
}

fn span(classes: &[&str], inlines: Vec<Inline>) -> Inline {
    let attr = Attr {
        classes: classes.iter().map(|class| (*class).into()).collect(),
        ..Attr::default()
    };
    Inline::Span(Box::new(attr), inlines)
}

#[test]
fn a_span_meets_neighbouring_markup_as_one_unit() {
    assert_eq!(
        para(vec![emph("a"), span(&[], vec![text("-b")])]),
        "*a*\\ -b"
    );
    assert_eq!(
        para(vec![
            emph("a"),
            span(&[], vec![Inline::SoftBreak]),
            text("b")
        ]),
        "*a*\\  b"
    );
    assert_eq!(
        para(vec![span(&[], vec![emph("a"), text("c")]), text("b")]),
        "*a*\\ c\\ b"
    );
    assert_eq!(
        para(vec![span(&[], vec![text("c"), emph("a")]), text("b")]),
        "c\\ *a*\\ b"
    );
    assert_eq!(
        para(vec![
            emph("a"),
            span(&[], vec![span(&[], vec![text("")])]),
            text("-")
        ]),
        "*a*-"
    );
}

#[test]
fn a_mark_role_borders_punctuation_but_not_words() {
    let mark = |word: &str| span(&["mark"], vec![text(word)]);
    assert_eq!(
        para(vec![mark("a"), text("\u{2019}s")]),
        ":mark:`a`\u{2019}s"
    );
    assert_eq!(para(vec![text("\u{201c}"), mark("a")]), "\u{201c}:mark:`a`");
    assert_eq!(para(vec![mark("a"), mark("b")]), ":mark:`a`:mark:`b`");
    assert_eq!(para(vec![mark("a"), text("\u{ff09}")]), ":mark:`a`\u{ff09}");
    assert_eq!(
        para(vec![mark("a"), text("\u{ff08}")]),
        ":mark:`a`\\ \u{ff08}"
    );
    assert_eq!(para(vec![mark("a"), text("\u{a7}")]), ":mark:`a`\\ \u{a7}");
    assert_eq!(para(vec![mark("a"), text("s")]), ":mark:`a`\\ s");
    assert_eq!(para(vec![text("s"), mark("a")]), "s\\ :mark:`a`");
}

#[test]
fn dashes_border_markup_like_a_hyphen() {
    let code = Inline::Code(Box::default(), "x".into());
    assert_eq!(
        para(vec![text("a\u{2013}"), code.clone()]),
        "a\u{2013}``x``"
    );
    assert_eq!(para(vec![code, text("\u{2014}b")]), "``x``\u{2014}b");
    assert_eq!(para(vec![emph("x"), text("\u{2010}b")]), "*x*\\ \u{2010}b");
}

#[test]
fn a_nested_link_parts_the_runs_of_its_outer_label() {
    let link = |label: Vec<Inline>, url: &str| {
        Inline::Link(
            Box::default(),
            label,
            Box::new(Target {
                url: url.into(),
                ..Target::default()
            }),
        )
    };
    let inner = || link(vec![text("a")], "v");
    assert_eq!(
        para(vec![link(vec![text("x"), inner(), text("y")], "u")]),
        "`x\\  <u>`__\\ `a <v>`__\\ `\\ y <u>`__"
    );
    assert_eq!(
        para(vec![link(vec![inner(), inner()], "u")]),
        "`a <v>`__\\ `\\  <u>`__\\ `a <v>`__"
    );
    assert_eq!(
        para(vec![link(vec![text("x"), Inline::SoftBreak, inner()], "u")]),
        "`x <u>`__\\ `a <v>`__"
    );
}

fn write_narrow(blocks: Vec<Block>, columns: usize) -> String {
    let document = Document {
        blocks,
        ..Document::default()
    };
    let mut options = WriterOptions::default();
    options.columns = Some(columns);
    RstWriter.write(&document, &options).unwrap()
}

#[test]
fn a_container_keeps_its_classes_on_the_directive_line_at_any_width() {
    let attr = Attr {
        id: "a".into(),
        classes: vec!["section".into(), "wide".into()],
        ..Attr::default()
    };
    let div = Block::Div(Box::new(attr), vec![Block::Para(vec![text("body")])]);
    assert_eq!(
        write_narrow(vec![div], 5),
        ".. container:: section wide\n   :name: a\n\n   body"
    );
}

#[test]
fn flattened_markup_stays_breakable_and_parted_from_abutting_text() {
    let superscript = Inline::Superscript(vec![text("aaaa"), Inline::Space, text("xxxx")]);
    let emphasis = Inline::Emph(vec![text("bbbb"), superscript, text("cccc")]);
    assert_eq!(
        write_narrow(vec![Block::Para(vec![emphasis])], 8),
        "*bbbb\\ aaaa\nxxxx\\ cccc*"
    );
}

#[test]
fn spaces_opening_a_list_item_end_its_marker_line() {
    let item = |first: Vec<Inline>| {
        Block::BulletList(vec![vec![
            Block::Plain(first),
            Block::Plain(vec![text("k")]),
        ]])
    };
    assert_eq!(write_blocks(vec![item(vec![Inline::Space])]), "- \n  k");
    assert_eq!(write_blocks(vec![item(vec![text("")])]), "- k");
}

#[test]
fn edge_breaks_leave_flattened_markup_like_spaces() {
    let soft = Inline::Superscript(vec![Inline::SoftBreak, text("a")]);
    assert_eq!(para(vec![text("x"), soft]), "x :sup:`a`");
    let hard = Inline::Subscript(vec![text("a"), Inline::LineBreak]);
    assert_eq!(
        para(vec![
            text("x"),
            Inline::Space,
            hard,
            Inline::Space,
            text("y")
        ]),
        "x :sub:`a`\ny"
    );
    let spaced = Inline::Superscript(vec![span(&[], vec![Inline::Space, text("s")])]);
    assert_eq!(para(vec![text("x"), spaced]), "x :sup:`s`");
    let blank = Inline::Emph(vec![span(&[], vec![Inline::Space])]);
    assert_eq!(para(vec![text("a"), blank, text("b")]), "a b");
    let mark = span(&["mark"], vec![Inline::LineBreak]);
    assert_eq!(para(vec![text("a"), mark, text("b")]), "a\nb");
}

#[test]
fn quote_marks_restore_markup_inside_flattened_text() {
    let quoted = Inline::Quoted(QuoteType::DoubleQuote, vec![emph("a")]);
    let link = Inline::Link(
        Box::default(),
        vec![quoted],
        Box::new(Target {
            url: "u".into(),
            ..Target::default()
        }),
    );
    assert_eq!(para(vec![link]), "`\u{201c}*a*\u{201d} <u>`__");
}

#[test]
fn only_written_raw_tex_turns_on_the_role_preamble() {
    let raw = || Inline::RawInline(Format("tex".into()), "m".into());
    let flags = |blocks: Vec<Block>, meta: Option<MetaValue>| {
        let document = Document {
            blocks,
            meta: meta.into_iter().map(|value| ("k".into(), value)).collect(),
            ..Document::default()
        };
        RstWriter.template_flags(&document)
    };
    let note = Inline::Note(vec![Block::Plain(vec![raw()])]);
    assert_eq!(flags(vec![Block::Para(vec![note])], None), ["rawtex"]);
    let listed = MetaValue::MetaList(vec![MetaValue::MetaInlines(vec![raw()])]);
    assert_eq!(flags(Vec::new(), Some(listed)), ["rawtex"]);
    let citation = Citation {
        id: "k".into(),
        prefix: vec![raw()],
        suffix: Vec::new(),
        mode: CitationMode::NormalCitation,
        note_num: 0,
        hash: 0,
    };
    let cite = Inline::Cite(vec![citation], vec![text("x")]);
    assert!(flags(vec![Block::Para(vec![cite])], None).is_empty());
    let html = Inline::RawInline(Format("html".into()), "m".into());
    assert!(flags(vec![Block::Para(vec![html])], None).is_empty());
}
