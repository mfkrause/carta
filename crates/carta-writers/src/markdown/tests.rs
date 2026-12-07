use super::yaml::{yaml_inline_scalar, yaml_needs_quoting};

#[test]
fn commonmark_x_keeps_wiki_images_with_spaced_filenames() {
    use carta_ast::{Attr, Block, Document, Inline, Target};
    use carta_core::{Extension, Writer, WriterOptions, presets};
    let document = Document {
        blocks: vec![Block::Para(vec![Inline::Image(
            Box::new(Attr {
                classes: vec!["wikilink".into()],
                ..Attr::default()
            }),
            vec![Inline::Str("caption".into())],
            Box::new(Target {
                url: "page name.png".into(),
                title: "".into(),
            }),
        )])],
        ..Document::default()
    };
    let mut options = WriterOptions::default();
    options.extensions = presets::COMMONMARK_X;
    options
        .extensions
        .insert(Extension::WikilinksTitleAfterPipe);
    assert_eq!(
        super::CommonmarkXWriter.write(&document, &options).unwrap(),
        "<img src=\"page name.png\" class=\"wikilink\" alt=\"caption\" />"
    );
}

#[test]
fn deeply_nested_tables_render_without_compounding_measurement() {
    use super::MarkdownWriter;
    use carta_ast::{
        Alignment, Attr, Block, Cell, ColSpec, ColWidth, Document, Inline, Row, Table, TableBody,
    };
    use carta_core::{Writer, WriterOptions};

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
    let doc = Document {
        blocks: vec![block],
        ..Document::default()
    };
    MarkdownWriter
        .write(&doc, &WriterOptions::default())
        .expect("write");
}

// A heading level is a number, so a few bytes of document buy a marker run of any length. A grid
// pads every line of the table to that run.
#[test]
fn a_grid_widened_by_a_deep_heading_is_refused_past_the_output_ceiling() {
    use super::MarkdownWriter;
    use carta_ast::{
        Alignment, Attr, Block, Cell, ColSpec, ColWidth, Document, Inline, Row, Table, TableBody,
    };
    use carta_core::{Error, Writer, WriterOptions};

    let cell = |content| Cell {
        attr: Attr::default(),
        align: Alignment::AlignDefault,
        row_span: 1,
        col_span: 1,
        content,
    };
    let row = |content| Row {
        attr: Attr::default(),
        cells: vec![cell(content)],
    };
    let mut rows = vec![row(vec![Block::Header(50_000, Box::default(), Vec::new())])];
    rows.extend((0..200).map(|_| row(vec![Block::Para(vec![Inline::Str("cell".into())])])));
    let doc = Document {
        blocks: vec![Block::Table(Box::new(Table {
            col_specs: vec![ColSpec {
                align: Alignment::AlignDefault,
                width: ColWidth::ColWidthDefault,
            }],
            bodies: vec![TableBody {
                body: rows,
                ..TableBody::default()
            }],
            ..Table::default()
        }))],
        ..Document::default()
    };
    assert!(matches!(
        MarkdownWriter.write(&doc, &WriterOptions::default()),
        Err(Error::OutputTooLarge)
    ));
}

#[test]
fn table_measurement_stays_within_the_fill_column() {
    use super::MarkdownWriter;
    use carta_ast::{
        Alignment, Attr, Block, Cell, ColSpec, ColWidth, Document, Inline, Row, Table, TableBody,
    };
    use carta_core::{Writer, WriterOptions};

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

    // Check oversized fractions against the fill width during nested measurement.
    let inner = table(
        ColWidth::ColWidth(1e300),
        vec![Block::Para(vec![Inline::Str("inner".into())])],
    );
    let doc = Document {
        blocks: vec![table(
            ColWidth::ColWidthDefault,
            vec![inner, Block::HorizontalRule],
        )],
        ..Document::default()
    };
    let mut options = WriterOptions::default();
    options.columns = Some(40);
    let rendered = MarkdownWriter.write(&doc, &options).expect("write");
    // Nested borders can exceed the fill width; the measuring width must not determine output.
    let widest = rendered.lines().map(str::len).max().unwrap_or(0);
    assert!(widest < 80, "widest line was {widest} columns");
}

#[test]
fn yaml_quotes_only_scalars_that_would_reparse_wrongly() {
    // Colon, ` #`, leading indicator, surrounding space, emptiness, and bool/null keywords force quoting.
    for forced in [
        "Chapter 1: The Beginning",
        "a:b",
        "ends:",
        "http://example.com",
        "has #comment",
        "-leading",
        "#leading",
        "@leading",
        "!leading",
        "%leading",
        " leading",
        "trailing ",
        "",
        "true",
        "False",
        "NULL",
        "yes",
        "off",
    ] {
        assert!(
            yaml_needs_quoting(forced),
            "expected quoting for {forced:?}"
        );
    }

    for bare in [
        "plain words",
        "interior-dash here",
        "comma,here",
        "has \" quote",
        "back\\slash",
        "123",
        "1.5",
        "None",
        "under_score",
    ] {
        assert!(
            !yaml_needs_quoting(bare),
            "expected no quoting for {bare:?}"
        );
    }
}

#[test]
fn yaml_quote_escapes_backslash_and_quote() {
    assert_eq!(yaml_inline_scalar("a: b"), "\"a: b\"");
    assert_eq!(yaml_inline_scalar("a \" b"), "a \" b");
    assert_eq!(yaml_inline_scalar(": x\\y"), "\": x\\\\y\"");
    assert_eq!(yaml_inline_scalar("plain"), "plain");
}

mod columns {
    use carta_ast::{Block, Document, Inline};
    use carta_core::{Writer, WriterOptions};

    use crate::markdown::MarkdownWriter;

    fn long_paragraph() -> Vec<Block> {
        let words: Vec<Inline> =
            "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu"
                .split(' ')
                .flat_map(|word| [Inline::Str(word.to_owned().into()), Inline::Space])
                .collect();
        vec![Block::Para(words)]
    }

    fn render(blocks: Vec<Block>, columns: Option<usize>) -> String {
        let document = Document {
            blocks,
            ..Document::default()
        };
        let mut options = WriterOptions::default();
        options.columns = columns;
        MarkdownWriter.write(&document, &options).unwrap()
    }

    #[test]
    fn absurd_column_width_stays_bounded() {
        use carta_ast::{Alignment, Attr, Caption, ColSpec, ColWidth, Table, TableFoot, TableHead};
        let table = Table {
            attr: Attr::default(),
            caption: Caption::default(),
            col_specs: vec![ColSpec {
                align: Alignment::AlignCenter,
                width: ColWidth::ColWidth(3.14e99),
            }],
            head: TableHead::default(),
            bodies: Vec::new(),
            foot: TableFoot::default(),
        };
        // A fractional spec far past the whole line must not inflate the rule allocation.
        let output = render(vec![Block::Table(Box::new(table))], None);
        assert!(
            output.len() < 1_000,
            "unbounded table output: {} bytes",
            output.len()
        );
    }

    #[test]
    fn narrow_columns_wraps_a_paragraph_sooner() {
        let narrow = render(long_paragraph(), Some(20));
        let wide = render(long_paragraph(), Some(60));
        assert!(narrow.lines().count() > wide.lines().count());
        assert!(narrow.lines().all(|line| line.chars().count() <= 20));
        assert!(wide.lines().all(|line| line.chars().count() <= 60));
    }

    #[test]
    fn omitted_columns_uses_the_default_fill_width() {
        assert_eq!(
            render(long_paragraph(), None),
            render(long_paragraph(), Some(72))
        );
    }
}

mod raw_blocks {
    use carta_ast::{Block, Document, Format};
    use carta_core::{Writer, WriterOptions};

    use crate::markdown::MarkdownWriter;

    #[test]
    fn raw_attribute_fence_outgrows_a_backtick_run_in_the_body() {
        let document = Document {
            blocks: vec![Block::RawBlock(
                Format("dot".to_owned().into()),
                "```\ngraph {}\n```".to_owned().into(),
            )],
            ..Document::default()
        };
        let output = MarkdownWriter
            .write(&document, &WriterOptions::default())
            .unwrap();
        assert_eq!(output, "````{=dot}\n```\ngraph {}\n```\n````");
    }
}

mod escaping {
    use carta_ast::{Block, Document, Inline, MathType};
    use carta_core::{Extension, Extensions, Writer, WriterOptions, presets};

    use crate::markdown::MarkdownWriter;

    fn s(text: &str) -> Inline {
        Inline::Str(text.to_owned().into())
    }

    fn render(blocks: Vec<Block>) -> String {
        render_with(blocks, presets::MARKDOWN)
    }

    fn render_with(blocks: Vec<Block>, extensions: Extensions) -> String {
        let document = Document {
            blocks,
            ..Document::default()
        };
        let mut options = WriterOptions::default();
        options.extensions = extensions;
        MarkdownWriter.write(&document, &options).unwrap()
    }

    fn without(ext: Extension) -> Extensions {
        let mut extensions = presets::MARKDOWN;
        extensions.remove(ext);
        extensions
    }

    #[test]
    fn legacy_dashes_use_the_selected_smart_spelling() {
        let mut extensions = presets::MARKDOWN;
        extensions.insert(Extension::OldDashes);
        let paragraph = || vec![Block::Para(vec![s("x — y – 2 1–2")])];
        assert_eq!(render_with(paragraph(), extensions), "x -- y – 2 1-2");
        extensions.remove(Extension::Smart);
        assert_eq!(render_with(paragraph(), extensions), "x — y – 2 1–2");
        assert_eq!(render(paragraph()), "x --- y -- 2 1--2");
    }

    #[test]
    fn a_leading_ordered_marker_is_escaped_only_when_a_list_would_open() {
        assert_eq!(
            render(vec![Block::Para(vec![s("1."), Inline::Space, s("Item")])]),
            "1\\. Item"
        );
        assert_eq!(
            render(vec![Block::Para(vec![s("1)"), Inline::Space, s("Item")])]),
            "1\\) Item"
        );
        assert_eq!(
            render(vec![Block::Para(vec![s("12."), Inline::Space, s("Item")])]),
            "12\\. Item"
        );
        assert_eq!(render(vec![Block::Para(vec![s("1.")])]), "1\\.");
        assert_eq!(render(vec![Block::Para(vec![s("1.Item")])]), "1.Item");
    }

    #[test]
    fn a_leading_marker_is_escaped_in_every_numbering() {
        let leading = |word: &str| render(vec![Block::Para(vec![s(word), Inline::Space, s("x")])]);
        assert_eq!(leading("(5)"), "\\(5\\) x");
        assert_eq!(leading("a."), "a\\. x");
        assert_eq!(leading("xiv)"), "xiv\\) x");
        assert_eq!(leading("(MMXX)"), "\\(MMXX\\) x");
        assert_eq!(leading("#."), "#\\. x");
        assert_eq!(leading("(@note)"), "\\(@note\\) x");
        // An initial, a malformed numeral, and an overlong marker open no list.
        assert_eq!(leading("B."), "B. x");
        assert_eq!(leading("vx."), "vx. x");
        assert_eq!(leading("(555555555)"), "(555555555) x");
    }

    #[test]
    fn a_leading_bullet_marker_is_escaped() {
        assert_eq!(
            render(vec![Block::Para(vec![s("-"), Inline::Space, s("x")])]),
            "\\- x"
        );
        assert_eq!(
            render(vec![Block::Para(vec![s("+"), Inline::Space, s("x")])]),
            "\\+ x"
        );
        assert_eq!(
            render(vec![Block::Plain(vec![s("-"), Inline::Space, s("x")])]),
            "\\- x"
        );
    }

    #[test]
    fn a_marker_past_the_first_token_is_left_alone() {
        assert_eq!(
            render(vec![Block::Para(vec![
                s("text"),
                Inline::SoftBreak,
                s("-"),
                Inline::Space,
                s("x"),
            ])]),
            "text - x"
        );
    }

    #[test]
    fn a_space_inside_a_native_script_is_escaped() {
        let script = Inline::Superscript(vec![s("a"), Inline::Space, s("b")]);
        let note = Inline::Note(vec![Block::Para(vec![s("n"), Inline::Space, s("m")])]);
        assert_eq!(render(vec![Block::Para(vec![s("x"), script])]), "x^a\\ b^");
        // A note body is laid out on its own, outside the script that holds its marker.
        assert_eq!(
            render(vec![Block::Para(vec![Inline::Subscript(vec![
                s("a"),
                note
            ])])]),
            "~a[^1]~\n\n[^1]: n m"
        );
    }

    #[test]
    fn a_double_tilde_is_escaped_under_strikeout() {
        assert_eq!(
            render_with(
                vec![Block::Para(vec![s("~~foo~~")])],
                without(Extension::Subscript)
            ),
            "\\~~foo\\~~"
        );
        let mut bare = presets::MARKDOWN;
        bare.remove(Extension::Subscript);
        bare.remove(Extension::Strikeout);
        assert_eq!(
            render_with(vec![Block::Para(vec![s("~~foo~~")])], bare),
            "~~foo~~"
        );
    }

    #[test]
    fn every_backslash_of_a_trailing_run_is_doubled() {
        let exts = without(Extension::RawTex);
        assert_eq!(
            render_with(vec![Block::Para(vec![s("a\\")])], exts),
            "a\\\\"
        );
        assert_eq!(
            render_with(vec![Block::Para(vec![s("a\\\\")])], exts),
            "a\\\\\\\\"
        );
        assert_eq!(
            render_with(vec![Block::Para(vec![s("a\\\\\\")])], exts),
            "a\\\\\\\\\\\\"
        );
        assert_eq!(
            render_with(vec![Block::Para(vec![s("a\\b")])], exts),
            "a\\b"
        );
    }

    #[test]
    fn the_backslash_math_surfaces_wrap_the_expression() {
        let single = {
            let mut exts = presets::MARKDOWN;
            exts.remove(Extension::TexMathDollars);
            exts.insert(Extension::TexMathSingleBackslash);
            exts
        };
        assert_eq!(
            render_with(
                vec![Block::Para(vec![Inline::Math(
                    MathType::InlineMath,
                    "x^2".to_owned().into()
                )])],
                single
            ),
            "\\(x^2\\)"
        );
        assert_eq!(
            render_with(
                vec![Block::Para(vec![Inline::Math(
                    MathType::DisplayMath,
                    "x^2".to_owned().into()
                )])],
                single
            ),
            "\\[x^2\\]"
        );
        let double = {
            let mut exts = presets::MARKDOWN;
            exts.remove(Extension::TexMathDollars);
            exts.insert(Extension::TexMathDoubleBackslash);
            exts
        };
        assert_eq!(
            render_with(
                vec![Block::Para(vec![Inline::Math(
                    MathType::InlineMath,
                    "x^2".to_owned().into()
                )])],
                double
            ),
            "\\\\(x^2\\\\)"
        );
    }

    #[test]
    fn an_unwritable_display_math_falls_back_on_its_own_line() {
        assert_eq!(
            render_with(
                vec![Block::Para(vec![
                    s("before"),
                    Inline::Space,
                    Inline::Math(MathType::DisplayMath, "x^2".to_owned().into()),
                    Inline::Space,
                    s("after"),
                ])],
                without(Extension::TexMathDollars),
            ),
            "before\n*x*^2^\nafter"
        );
    }
}

#[test]
fn pipe_cells_escape_each_pipe_once_by_dialect() {
    use super::{GfmWriter, MarkdownPhpextraWriter};
    use carta_ast::{
        Alignment, Attr, Block, Cell, ColSpec, ColWidth, Document, Inline, Row, Table, TableBody,
        Target,
    };
    use carta_core::{Writer, WriterOptions};
    let content = vec![Block::Plain(vec![
        Inline::Link(
            Box::default(),
            vec![Inline::Str("l".into())],
            Box::new(Target {
                url: "u|v".into(),
                title: "".into(),
            }),
        ),
        Inline::Space,
        Inline::Code(Box::default(), "a|b".into()),
        Inline::Space,
        Inline::Str("|".into()),
    ])];
    let row = Row {
        attr: Attr::default(),
        cells: vec![Cell {
            attr: Attr::default(),
            align: Alignment::AlignDefault,
            row_span: 1,
            col_span: 1,
            content,
        }],
    };
    let document = Document {
        blocks: vec![Block::Table(Box::new(Table {
            col_specs: vec![ColSpec {
                align: Alignment::AlignDefault,
                width: ColWidth::ColWidthDefault,
            }],
            bodies: vec![TableBody {
                body: vec![row],
                ..TableBody::default()
            }],
            ..Table::default()
        }))],
        ..Document::default()
    };
    let options = WriterOptions::default();
    let gfm = GfmWriter.write(&document, &options).unwrap();
    assert!(gfm.contains("| [l](u\\|v) `a\\|b` \\| |"), "{gfm}");
    // A code span keeps its pipe whole where cells are split after inline markup.
    let extra = MarkdownPhpextraWriter.write(&document, &options).unwrap();
    assert!(extra.contains("| [l](u\\|v) `a|b` \\| |"), "{extra}");
}

#[test]
fn raw_blocks_run_on_except_in_definitions_without_native_syntax() {
    use super::{MarkdownPhpextraWriter, MarkdownStrictWriter};
    use carta_ast::{Block, Document, Format, Inline};
    use carta_core::{Writer, WriterOptions};
    fn render(writer: &impl Writer, blocks: Vec<Block>) -> String {
        let document = Document {
            blocks,
            ..Document::default()
        };
        writer.write(&document, &WriterOptions::default()).unwrap()
    }
    let raw = |text: &str| Block::RawBlock(Format("html".into()), text.into());
    assert_eq!(
        render(
            &MarkdownPhpextraWriter,
            vec![
                raw("<p>x</p>"),
                raw("<div>"),
                Block::Plain(vec![Inline::Str("y".into())]),
            ],
        ),
        "<p>x</p>\n<div markdown=\"1\">\ny"
    );
    let definition = Block::DefinitionList(vec![(
        vec![Inline::Str("t".into())],
        vec![vec![
            Block::Plain(vec![Inline::Str("x".into())]),
            raw("<p>y</p>"),
        ]],
    )]);
    assert_eq!(
        render(&MarkdownStrictWriter, vec![definition]),
        "t  \nx\n\n<p>y</p>"
    );
}

#[test]
fn separators_keep_lists_apart_in_notes_and_before_indented_code() {
    use super::{MarkdownStrictWriter, MarkdownWriter};
    use carta_ast::{Attr, Block, Document, Inline};
    use carta_core::{Writer, WriterOptions};
    fn render(writer: &impl Writer, blocks: Vec<Block>) -> String {
        let document = Document {
            blocks,
            ..Document::default()
        };
        writer.write(&document, &WriterOptions::default()).unwrap()
    }
    let list =
        |text: &str| Block::BulletList(vec![vec![Block::Plain(vec![Inline::Str(text.into())])]]);
    let note = Inline::Note(vec![list("a"), list("b")]);
    assert_eq!(
        render(
            &MarkdownWriter,
            vec![Block::Para(vec![Inline::Str("x".into()), note])]
        ),
        "x[^1]\n\n[^1]:\n    - a\n\n    <!-- -->\n\n    - b"
    );
    let code = Block::CodeBlock(
        Box::new(Attr {
            classes: vec!["c".into()],
            ..Attr::default()
        }),
        "c".into(),
    );
    assert_eq!(
        render(&MarkdownStrictWriter, vec![list("a"), code]),
        "- a\n\n<!-- -->\n\n    c"
    );
}

#[test]
fn a_note_body_closing_in_blank_lines_keeps_its_loose_list_item_apart() {
    use super::GfmWriter;
    use carta_ast::{Block, Document, Format, Inline};
    use carta_core::{Writer, WriterOptions};
    let note = Inline::Note(vec![Block::RawBlock(
        Format("markdown".into()),
        "x\n\n\n".into(),
    )]);
    let document = Document {
        blocks: vec![Block::BulletList(vec![
            vec![Block::Para(vec![Inline::Str("a".into()), note])],
            vec![Block::Para(vec![Inline::Str("b".into())])],
        ])],
        ..Document::default()
    };
    let output = GfmWriter
        .write(&document, &WriterOptions::default())
        .unwrap();
    assert!(output.starts_with("- a[^1]\n\n- b\n\n[^1]:"), "{output}");
}

#[test]
fn simple_table_header_needs_a_cell_with_a_block() {
    use super::MarkdownWriter;
    use carta_ast::{
        Alignment, Attr, Block, Cell, ColSpec, ColWidth, Document, Inline, Row, Table, TableBody,
        TableHead,
    };
    use carta_core::{Writer, WriterOptions};
    let render = |blocks: Vec<Block>| {
        let document = Document {
            blocks,
            ..Document::default()
        };
        MarkdownWriter
            .write(&document, &WriterOptions::default())
            .unwrap()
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
fn a_preserved_soft_break_in_a_term_follows_the_term_syntax() {
    use super::{
        CommonmarkXWriter, MarkdownMmdWriter, MarkdownPhpextraWriter, MarkdownStrictWriter,
        MarkdownWriter,
    };
    use carta_ast::{Block, Document, Inline};
    use carta_core::{WrapMode, Writer, WriterOptions};
    let word = |text: &str| Inline::Str(text.into());
    let document = Document {
        blocks: vec![Block::DefinitionList(vec![(
            vec![word("s"), Inline::SoftBreak, word("x")],
            vec![vec![Block::Plain(vec![
                word("d"),
                Inline::SoftBreak,
                word("g"),
            ])]],
        )])],
        ..Document::default()
    };
    let mut options = WriterOptions::default();
    options.wrap = WrapMode::Preserve;
    assert_eq!(
        MarkdownWriter.write(&document, &options).unwrap(),
        "s x\n: d\n  g"
    );
    assert_eq!(
        MarkdownMmdWriter.write(&document, &options).unwrap(),
        "s x\n: d\n  g"
    );
    assert_eq!(
        MarkdownPhpextraWriter.write(&document, &options).unwrap(),
        "s x\n: d\n  g"
    );
    // A CommonMark term may span lines.
    assert_eq!(
        CommonmarkXWriter.write(&document, &options).unwrap(),
        "s\nx\n: d\n  g"
    );
    // Without definition syntax the term is a paragraph line, where the break may stay.
    assert_eq!(
        MarkdownStrictWriter.write(&document, &options).unwrap(),
        "s\nx  \nd\ng"
    );
}

#[test]
fn closing_quote_lines_count_as_the_blank_line_after_an_item_or_quote() {
    use super::MarkdownWriter;
    use carta_ast::{Block, Document, Inline};
    use carta_core::{Writer, WriterOptions};
    let quote = || {
        Block::BlockQuote(vec![
            Block::Para(vec![Inline::Str("x".into())]),
            Block::Table(Box::default()),
        ])
    };
    let document = Document {
        blocks: vec![
            Block::BulletList(vec![
                vec![quote()],
                vec![Block::Plain(vec![Inline::Str("y".into())])],
            ]),
            Block::BlockQuote(vec![quote()]),
            Block::Para(vec![Inline::Str("z".into())]),
        ],
        ..Document::default()
    };
    assert_eq!(
        MarkdownWriter
            .write(&document, &WriterOptions::default())
            .unwrap(),
        "- > x\n  >\n- y\n\n> > x\n> >\nz"
    );
}

#[test]
fn math_before_a_digit_takes_a_comment_separator() {
    use super::{GfmWriter, MarkdownWriter};
    use carta_ast::{Block, Document, Inline, MathType};
    use carta_core::{Writer, WriterOptions};
    let math = |kind| Inline::Math(kind, "m".into());
    let document = Document {
        blocks: vec![Block::Para(vec![
            math(MathType::InlineMath),
            Inline::Str("1".into()),
            Inline::Space,
            math(MathType::DisplayMath),
            Inline::Str("2".into()),
            Inline::Space,
            math(MathType::InlineMath),
            Inline::Str("a".into()),
        ])],
        ..Document::default()
    };
    let options = WriterOptions::default();
    assert_eq!(
        MarkdownWriter.write(&document, &options).unwrap(),
        "$m$`<!-- -->`{=html}1 $$m$$`<!-- -->`{=html}2 $m$a"
    );
    assert!(
        GfmWriter
            .write(&document, &options)
            .unwrap()
            .starts_with("$`m`$<!-- -->1")
    );
}

#[test]
fn padded_pipe_cells_lay_out_as_blocks() {
    use super::GfmWriter;
    use carta_ast::{
        Alignment, Attr, Block, Cell, ColSpec, ColWidth, Document, Format, Inline, Row, Table,
        TableBody,
    };
    use carta_core::{Writer, WriterOptions};
    let cell = |inlines: Vec<Inline>| Cell {
        attr: Attr::default(),
        align: Alignment::AlignDefault,
        row_span: 1,
        col_span: 1,
        content: vec![Block::Plain(inlines)],
    };
    let spec = |align| ColSpec {
        align,
        width: ColWidth::ColWidthDefault,
    };
    let row = |cells| Row {
        attr: Attr::default(),
        cells,
    };
    let document = Document {
        blocks: vec![Block::Table(Box::new(Table {
            col_specs: vec![spec(Alignment::AlignDefault), spec(Alignment::AlignRight)],
            bodies: vec![TableBody {
                body: vec![
                    row(vec![
                        cell(vec![
                            Inline::Str("a".into()),
                            Inline::Space,
                            Inline::Emph(vec![Inline::Space, Inline::Str("x".into())]),
                        ]),
                        cell(vec![Inline::RawInline(
                            Format("html".into()),
                            "<b>aaa\nbbbbbbb</b>\n".into(),
                        )]),
                    ]),
                    row(vec![cell(vec![Inline::Str("b".into())])]),
                ],
                ..TableBody::default()
            }],
            ..Table::default()
        }))],
        ..Document::default()
    };
    // The column is as wide as the cell's widest line with every space it holds.
    assert_eq!(
        GfmWriter
            .write(&document, &WriterOptions::default())
            .unwrap(),
        "|        |             |\n\
         |--------|------------:|\n\
         | a *x*  |       <b>aaa\n          \u{20}bbbbbbb</b> |\n\
         | b      |             |"
    );
}

#[test]
fn tab_stop_sets_ordered_fields_and_note_indents() {
    use carta_ast::{Block, Document, Inline, ListAttributes, ListNumberDelim, ListNumberStyle};
    use carta_core::{Writer, WriterOptions};
    let para = |text: &str| Block::Para(vec![Inline::Str(text.into())]);
    let document = Document {
        blocks: vec![Block::OrderedList(
            ListAttributes {
                start: 1,
                style: ListNumberStyle::Decimal,
                delim: ListNumberDelim::Period,
            },
            vec![vec![
                Block::Para(vec![
                    Inline::Str("a".into()),
                    Inline::Note(vec![para("n"), para("m")]),
                ]),
                para("b"),
            ]],
        )],
        ..Document::default()
    };
    let mut options = WriterOptions::default();
    options.tab_stop = Some(8);
    assert_eq!(
        super::MarkdownWriter.write(&document, &options).unwrap(),
        "1.      a[^1]\n\n        b\n\n[^1]:   n\n\n        m"
    );
}

#[test]
fn yaml_block_leaves_out_empty_values_and_hangs_nested_items() {
    use carta_ast::{Block, Document, Inline, MetaValue};
    use carta_core::{Writer, WriterOptions};

    let text = |value: &str| MetaValue::MetaInlines(vec![Inline::Str(value.into())]);
    let empty = MetaValue::MetaInlines(Vec::new());
    let blocks = MetaValue::MetaBlocks(vec![
        Block::Para(vec![Inline::Str("p".into())]),
        Block::Para(vec![Inline::Str("q".into())]),
    ]);
    let meta = [
        ("a", empty.clone()),
        (
            "b",
            MetaValue::MetaMap(std::collections::BTreeMap::default()),
        ),
        (
            "c",
            MetaValue::MetaList(vec![
                empty,
                MetaValue::MetaList(vec![text("x"), text("y")]),
                blocks,
            ]),
        ),
        ("d", MetaValue::MetaList(Vec::new())),
    ];
    let document = Document {
        meta: meta
            .into_iter()
            .map(|(key, value)| (key.into(), value))
            .collect(),
        ..Document::default()
    };
    let block = super::MarkdownWriter
        .title_block(&document, &WriterOptions::default())
        .unwrap();
    assert_eq!(
        block.as_deref(),
        Some("---\nb: {}\nc:\n- \n- - x\n  - y\n- |\n  p\n\n  q\n---")
    );
}
