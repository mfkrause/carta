use super::escaping::{escape, escape_href, escape_path};
use super::inline::Dimension;
use super::*;
use carta_ast::Format;
use carta_ast::{MathType, QuoteType, Target};

fn render(blocks: Vec<Block>) -> String {
    LatexWriter
        .write(
            &Document {
                blocks,
                ..Document::default()
            },
            &WriterOptions::default(),
        )
        .unwrap()
}

fn render_smart(blocks: Vec<Block>) -> String {
    let mut options = WriterOptions::default();
    options.extensions.insert(Extension::Smart);
    LatexWriter
        .write(
            &Document {
                blocks,
                ..Document::default()
            },
            &options,
        )
        .unwrap()
}

fn str_inlines(text: &str) -> Vec<Inline> {
    vec![Inline::Str(text.to_owned().into())]
}

fn render_columns(blocks: Vec<Block>, columns: usize) -> String {
    let document = Document {
        blocks,
        ..Document::default()
    };
    let mut options = WriterOptions::default();
    options.columns = Some(columns);
    LatexWriter.write(&document, &options).unwrap()
}

fn long_paragraph() -> Vec<Block> {
    let words: Vec<Inline> =
        "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi"
            .split(' ')
            .flat_map(|word| [Inline::Str(word.to_owned().into()), Inline::Space])
            .collect();
    vec![Block::Para(words)]
}

#[test]
fn lists_start_below_definition_terms() {
    let list = Block::BulletList(vec![vec![Block::Plain(str_inlines("Item"))]]);
    for block in [
        list.clone(),
        Block::BlockQuote(vec![list.clone()]),
        Block::Div(Box::default(), vec![list.clone()]),
    ] {
        let output = render(vec![Block::DefinitionList(vec![(
            str_inlines("Term"),
            vec![vec![block]],
        )])]);
        assert!(output.contains("\\hfill\n\\begin{itemize}"), "{output}");
    }
    let output = render(vec![Block::DefinitionList(vec![(
        str_inlines("Term"),
        vec![vec![Block::Plain(str_inlines("Text"))], vec![list.clone()]],
    )])]);
    assert!(!output.contains("\\hfill"));
    let definition = |blocks: Vec<Block>| {
        render(vec![Block::DefinitionList(vec![(
            str_inlines("Term"),
            vec![blocks],
        )])])
    };
    // Every list inside the first block opens below the term, a nested one included.
    let nested_list = Block::BulletList(vec![vec![Block::Plain(str_inlines("a")), list.clone()]]);
    let output = definition(vec![Block::Div(
        Box::default(),
        vec![Block::Para(str_inlines("p")), nested_list],
    )]);
    assert_eq!(output.matches("\\hfill\n").count(), 2, "{output}");
    assert!(output.contains("  \\hfill\n  \\begin{itemize}"), "{output}");
    // Only the first block counts, even when it prints nothing.
    let output = definition(vec![Block::Plain(Vec::new()), list.clone()]);
    assert!(!output.contains("\\hfill"), "{output}");
    // A nested definition list ends the first block's reach.
    let inner = Block::DefinitionList(vec![(
        str_inlines("Inner"),
        vec![vec![Block::Para(str_inlines("p"))]],
    )]);
    let output = definition(vec![Block::Div(Box::default(), vec![inner, list])]);
    assert!(!output.contains("\\hfill"), "{output}");
}

#[test]
fn nested_notes_set_their_texts_after_the_outer_note() {
    let note = |inlines: Vec<Inline>| Inline::Note(vec![Block::Para(inlines)]);
    let text = |value: &str| Inline::Str(value.to_owned().into());
    let output = render(vec![Block::Para(vec![
        text("x"),
        note(vec![text("a"), note(vec![text("b")])]),
    ])]);
    assert_eq!(output, "x\\footnote{a\\footnotemark{}}\\footnotetext{b}");
    // Depth-first numbering: the second mark skips the number of the first note's own note.
    let output = render(vec![Block::Para(vec![
        text("x"),
        note(vec![
            text("a"),
            note(vec![text("b"), note(vec![text("c")])]),
            text("d"),
            note(vec![text("e")]),
        ]),
    ])]);
    assert_eq!(
        output,
        "x\\footnote{a\\footnotemark{}d\\addtocounter{footnote}{1}\\footnotemark{}}\
         \\addtocounter{footnote}{-2}\\footnotetext{b\\footnotemark{}}\\footnotetext{c}\
         \\addtocounter{footnote}{1}\\footnotetext{e}"
    );
}

#[test]
fn bullet_tasks_use_checkbox_markers_and_keep_other_items() {
    let task = |glyph: &str| {
        vec![Block::Plain(vec![
            Inline::Str(glyph.into()),
            Inline::Space,
            Inline::Str("Task".into()),
        ])]
    };
    assert_eq!(
        render(vec![Block::BulletList(vec![
            task("☐"),
            vec![Block::Plain(str_inlines("Ordinary"))],
            task("☒"),
            vec![Block::Plain(str_inlines("☐"))],
        ])]),
        "\\begin{itemize}\n\\tightlist\n\\item[$\\square$]\n  Task\n\\item\n  Ordinary\n\\item[$\\boxtimes$]\n  Task\n\\item\n  ☐\n\\end{itemize}"
    );
}

#[test]
fn line_blocks_keep_code_height_and_trailing_spaces() {
    let code = Inline::Code(Box::default(), "code".into());
    assert_eq!(
        render(vec![Block::LineBlock(vec![
            vec![Inline::Emph(vec![code.clone()]), Inline::Space],
            vec![Inline::Str("text".into()), Inline::Space],
            vec![code],
        ])]),
        "\\emph{\\texttt{code}} \\strut \\\\\ntext \\\\\n\\texttt{code}"
    );
}

#[test]
fn line_block_breaks_participate_in_wrapping() {
    assert_eq!(
        render_columns(
            vec![Block::LineBlock(vec![
                vec![
                    Inline::Str("abcdef".into()),
                    Inline::Space,
                    Inline::Str("abcdef".into()),
                    Inline::Space,
                    Inline::Str("abcdef".into()),
                ],
                str_inlines("Next"),
            ])],
            20
        ),
        "abcdef abcdef\nabcdef\\\\\nNext"
    );
}

#[test]
fn custom_columns_change_paragraph_wrapping() {
    let narrow = render_columns(long_paragraph(), 20);
    let wide = render_columns(long_paragraph(), 70);
    assert!(narrow.lines().count() > wide.lines().count());
    assert!(narrow.lines().all(|line| line.chars().count() <= 20));
}

#[test]
fn omitted_columns_uses_the_default_fill_width() {
    assert_eq!(
        render(long_paragraph()),
        render_columns(long_paragraph(), 72)
    );
}

#[test]
fn dimension_parses_units() {
    assert!(matches!(Dimension::parse("96px"), Some(Dimension::Length(s)) if s == "1in"));
    assert!(matches!(Dimension::parse("96"), Some(Dimension::Length(s)) if s == "1in"));
    assert!(
        matches!(Dimension::parse("50%"), Some(Dimension::Percent(p)) if (p - 50.0).abs() < 1e-9)
    );
    assert!(matches!(Dimension::parse("2in"), Some(Dimension::Length(s)) if s == "2in"));
    assert!(matches!(Dimension::parse("3cm"), Some(Dimension::Length(s)) if s == "3cm"));
    assert!(matches!(Dimension::parse("3CM"), Some(Dimension::Length(s)) if s == "3CM"));
    for unit in ["mm", "pt", "pc", "em"] {
        assert!(matches!(
            Dimension::parse(&format!("4{unit}")),
            Some(Dimension::Length(_))
        ));
    }
    assert!(Dimension::parse("5xyz").is_none());
    assert!(Dimension::parse("notanumber").is_none());
}

#[test]
fn dimension_renders_against_reference() {
    assert_eq!(Dimension::Length("2in".into()).render("\\linewidth"), "2in");
    assert_eq!(
        Dimension::Percent(50.0).render("\\linewidth"),
        "0.5\\linewidth"
    );
}

#[test]
fn trim_number_drops_trailing_zeros() {
    assert_eq!(trim_number(1.0), "1");
    assert_eq!(trim_number(0.5), "0.5");
    assert_eq!(trim_number(1.230_00), "1.23");
}

#[test]
fn escape_text_metacharacters_and_glyphs() {
    assert_eq!(
        escape("a&b%c#d_e$f{g}", EscapeMode::Text),
        "a\\&b\\%c\\#d\\_e\\$f\\{g\\}"
    );
    assert_eq!(escape("a^b", EscapeMode::Text), "a\\^{}b");
    assert_eq!(escape("[x]", EscapeMode::Text), "{[}x{]}");
    assert_eq!(escape("--", EscapeMode::Text), "-\\/-");
    assert_eq!(escape("\u{a0}", EscapeMode::Text), "~");
    assert_eq!(escape("\u{2026}", EscapeMode::Text), "\\ldots{}");
    assert_eq!(escape("\u{2013}\u{2014}", EscapeMode::Text), "-----");
    assert_eq!(escape("-\u{2013}", EscapeMode::Text), "-\\/--");
    assert_eq!(escape("-\u{2014}", EscapeMode::Text), "-\\/---");
    assert_eq!(escape("\u{2013}-", EscapeMode::Text), "---");
    assert_eq!(escape("\u{2018}x\u{2019}", EscapeMode::Text), "`x'");
    assert_eq!(escape("\u{201C}x\u{201D}", EscapeMode::Text), "``x''");
}

#[test]
fn escape_copies_clean_runs_verbatim() {
    assert_eq!(escape("hello world", EscapeMode::Text), "hello world");
    assert_eq!(
        escape("caf\u{e9} au lait", EscapeMode::Text),
        "caf\u{e9} au lait"
    );
    assert_eq!(escape("a & b", EscapeMode::Text), "a \\& b");
    assert_eq!(escape("100%", EscapeMode::Text), "100\\%");
}

#[test]
fn escape_handles_triggers_at_run_edges() {
    assert_eq!(escape("&x", EscapeMode::Text), "\\&x");
    assert_eq!(escape("x&", EscapeMode::Text), "x\\&");
    assert_eq!(escape("&&", EscapeMode::Text), "\\&\\&");
    assert_eq!(escape("caf\u{e9}&", EscapeMode::Text), "caf\u{e9}\\&");
    assert_eq!(escape("&\u{e9}x", EscapeMode::Text), "\\&\u{e9}x");
}

#[test]
fn escape_lookahead_sees_past_a_verbatim_prefix() {
    // Both guards peek at the next character; a verbatim-copied prefix must not hide that lookahead.
    assert_eq!(escape("abc--def", EscapeMode::Text), "abc-\\/-def");
    assert_eq!(escape("x~y", EscapeMode::Text), "x\\textasciitilde y");
    assert_eq!(escape("abc-\u{2013}", EscapeMode::Text), "abc-\\/--");
}

#[test]
fn escape_control_words_pick_separator() {
    assert_eq!(escape("~x", EscapeMode::Text), "\\textasciitilde x");
    assert_eq!(escape("~ ", EscapeMode::Text), "\\textasciitilde{} ");
    assert_eq!(escape("~!", EscapeMode::Text), "\\textasciitilde!");
    assert_eq!(escape("~", EscapeMode::Text), "\\textasciitilde{}");
    assert_eq!(
        escape("<>|\\", EscapeMode::Text),
        "\\textless\\textgreater\\textbar\\textbackslash{}"
    );
    assert_eq!(escape("<\u{a0}a", EscapeMode::Text), "\\textless~a");
    assert_eq!(escape("\u{2026}\u{202f}b", EscapeMode::Text), "\\ldots\\,b");
    assert_eq!(escape("<\u{a0}a", EscapeMode::Code), "\\textless{}~a");
}

#[test]
fn escape_code_mode_handles_space_and_backtick() {
    assert_eq!(escape("a b", EscapeMode::Code), "a\\ b");
    assert_eq!(escape("`", EscapeMode::Code), "\\textasciigrave{}");
    assert_eq!(escape("~", EscapeMode::Code), "\\textasciitilde{}");
}

#[test]
fn escape_breaks_inverted_mark_ligatures_only_for_smart_text() {
    assert_eq!(
        escape("Wow!\u{201C} ?\u{2018} !`", EscapeMode::Text),
        "Wow!{\\kern0pt}`` ?{\\kern0pt}` !{\\kern0pt}`"
    );
    assert_eq!(escape("!\u{201D} a!b", EscapeMode::Text), "!'' a!b");
    assert_eq!(
        super::escaping::escape_smart("!`", EscapeMode::Text, false),
        "!`"
    );
}

#[test]
fn escape_href_encodes_specials_and_spaces() {
    assert_eq!(escape_href("a\\b"), "a/b");
    assert_eq!(escape_href("a#b%c"), "a\\#b\\%c");
    assert_eq!(escape_href("a b<c"), "a\\%20b\\%3Cc");
    assert_eq!(
        escape_href("a\u{a0}b\u{2003}c"),
        "a\\%C2\\%A0b\\%E2\\%80\\%83c"
    );
    assert_eq!(escape_href("café\u{2028}"), "café\u{2028}");
}

#[test]
fn escape_path_keeps_spaces_and_non_ascii() {
    assert_eq!(escape_path("a b\u{a0}é<\\c.png"), "a b\u{a0}é</c.png");
    assert_eq!(escape_path("a{b}#%.png"), "a\\%7Bb\\%7D\\#\\%.png");
}

#[test]
fn header_levels_and_anchors() {
    assert_eq!(
        render(vec![Block::Header(1, Box::default(), str_inlines("T"))]),
        "\\section{T}"
    );
    assert_eq!(
        render(vec![Block::Header(4, Box::default(), str_inlines("T"))]),
        "\\paragraph{T}"
    );
    assert_eq!(
        render(vec![Block::Header(5, Box::default(), str_inlines("T"))]),
        "\\subparagraph{T}"
    );
    assert_eq!(
        render(vec![Block::Header(7, Box::default(), str_inlines("T"))]),
        "T"
    );
}

#[test]
fn header_unnumbered_adds_toc_line() {
    let attr = Attr {
        id: "sec".into(),
        classes: vec!["unnumbered".into()],
        ..Attr::default()
    };
    let out = render(vec![Block::Header(1, Box::new(attr), str_inlines("Title"))]);
    assert!(out.contains("\\section*{Title}\\label{sec}"));
    assert!(out.contains("\\addcontentsline{toc}{section}{Title}"));
}

#[test]
fn header_with_markup_wraps_texorpdfstring() {
    let inlines = vec![Inline::Emph(str_inlines("x"))];
    let out = render(vec![Block::Header(1, Box::default(), inlines)]);
    assert!(out.contains("\\texorpdfstring{\\emph{x}}{x}"));
}

#[test]
fn header_bookmark_string_only_when_markup_reads_differently() {
    let heading = |inlines| render_smart(vec![Block::Header(1, Box::default(), inlines)]);
    let quoted = Inline::Quoted(QuoteType::DoubleQuote, str_inlines("Q"));
    assert_eq!(heading(vec![quoted]), "\\section{``Q''}");
    let trailing = vec![Inline::Str("a".into()), Inline::Space];
    assert_eq!(heading(trailing), "\\section{\\texorpdfstring{a }{a }}");
    let empty = Inline::Quoted(QuoteType::SingleQuote, Vec::new());
    assert_eq!(
        heading(vec![empty]),
        "\\section{\\texorpdfstring{`'}{`\\,'}}"
    );
}

#[test]
fn line_breaks_strut_only_lines_without_material() {
    let code = Inline::Code(Box::default(), "c".into());
    let out = render(vec![Block::Para(vec![
        Inline::Space,
        Inline::LineBreak,
        code,
        Inline::LineBreak,
        Inline::Str("a".into()),
        Inline::LineBreak,
        Inline::Str("b".into()),
    ])]);
    assert_eq!(out, "\\strut \\\\\n\\texttt{c}\\strut \\\\\na\\\\\nb");
    let out = render(vec![Block::Para(vec![
        Inline::Str("x".into()),
        Inline::Emph(vec![Inline::LineBreak, Inline::Str("y".into())]),
    ])]);
    assert_eq!(out, "x\\emph{\\hfill\\break\ny}");
    let note = Inline::Note(vec![
        Block::Para(str_inlines("n")),
        Block::CodeBlock(Box::default(), "c".into()),
    ]);
    let out = render(vec![Block::Para(vec![
        note,
        Inline::LineBreak,
        Inline::Str("z".into()),
    ])]);
    assert!(out.ends_with("}\\strut \\\\\nz"), "{out}");
}

#[test]
fn quote_guards_look_through_spans() {
    let inner = Inline::Span(Box::default(), str_inlines("`a'"));
    let out = render_smart(vec![Block::Para(vec![Inline::Quoted(
        QuoteType::DoubleQuote,
        vec![inner],
    )])]);
    assert_eq!(out, "``\\,{`a\\textquotesingle{}}\\,''");
}

#[test]
fn raw_block_kept_only_for_latex() {
    assert_eq!(
        render(vec![Block::RawBlock(
            Format("latex".into()),
            "\\foo\n".into()
        )]),
        "\\foo"
    );
    assert_eq!(
        render(vec![Block::RawBlock(Format("html".into()), "<b>".into())]),
        ""
    );
}

#[test]
fn empty_item_and_term_render_bare() {
    let out = render(vec![Block::BulletList(vec![vec![]])]);
    assert!(out.contains("\\item"));
    let def = render(vec![Block::DefinitionList(vec![(
        str_inlines("term"),
        vec![],
    )])]);
    assert!(def.contains("\\item[term]"));
}

#[test]
fn ordered_list_styles_set_label_and_counter() {
    let attrs = ListAttributes {
        start: 3,
        style: ListNumberStyle::UpperRoman,
        delim: ListNumberDelim::OneParen,
    };
    let out = render(vec![Block::OrderedList(
        attrs,
        vec![vec![Block::Plain(str_inlines("a"))]],
    )]);
    assert!(out.contains("\\def\\labelenumi{\\Roman{enumi})}"));
    assert!(out.contains("\\setcounter{enumi}{2}"));
}

#[test]
fn nested_ordered_lists_use_deeper_counters() {
    let inner = Block::OrderedList(
        ListAttributes {
            start: 1,
            style: ListNumberStyle::LowerAlpha,
            delim: ListNumberDelim::Period,
        },
        vec![vec![Block::Plain(str_inlines("x"))]],
    );
    let out = render(vec![Block::OrderedList(
        ListAttributes {
            start: 1,
            style: ListNumberStyle::LowerAlpha,
            delim: ListNumberDelim::Period,
        },
        vec![vec![inner]],
    )]);
    assert!(out.contains("\\alph{enumi}"));
    assert!(out.contains("\\alph{enumii}"));
}

#[test]
fn figure_with_id_and_caption() {
    let caption = Caption {
        short: None,
        long: vec![Block::Plain(str_inlines("Cap"))],
    };
    let attr = Attr {
        id: "fig".into(),
        ..Attr::default()
    };
    let out = render(vec![Block::Figure(
        Box::new(attr),
        Box::new(caption),
        vec![Block::Plain(str_inlines("body"))],
    )]);
    assert!(out.contains("\\caption{Cap}\\label{fig}"));
}

#[test]
fn figure_with_id_no_caption_emits_empty_caption() {
    let attr = Attr {
        id: "fig".into(),
        ..Attr::default()
    };
    let out = render(vec![Block::Figure(
        Box::new(attr),
        Box::default(),
        vec![Block::Plain(str_inlines("body"))],
    )]);
    assert!(out.contains("\\caption{}\\label{fig}"));
}

#[test]
fn span_with_id_emits_phantom_label() {
    let span = Inline::Span(
        Box::new(Attr {
            id: "s".into(),
            ..Attr::default()
        }),
        str_inlines("x"),
    );
    let out = render(vec![Block::Para(vec![span])]);
    assert!(out.contains("\\protect\\phantomsection\\label{s}{x}"));
}

#[test]
fn image_with_dimensions_renders_options() {
    let attr = Attr {
        attributes: vec![
            ("width".into(), "50%".into()),
            ("height".into(), "2in".into()),
        ],
        ..Attr::default()
    };
    let image = Inline::Image(
        Box::new(attr),
        str_inlines("alt"),
        Box::new(Target {
            url: "img.png".into(),
            title: String::new().into(),
        }),
    );
    let out = render(vec![Block::Para(vec![image])]);
    assert!(out.contains("width=0.5\\linewidth"));
    assert!(out.contains("height=2in"));
    assert!(out.contains("alt={alt}"));
}

#[test]
fn link_inside_underline_or_strikeout_is_boxed() {
    let link = || {
        Inline::Link(
            Box::default(),
            str_inlines("txt"),
            Box::new(Target {
                url: "http://x.com".into(),
                title: String::new().into(),
            }),
        )
    };
    // A hyperlink inside a soul command is boxed so the command cannot split it apart.
    assert!(
        render(vec![Block::Para(vec![Inline::Underline(vec![link()])])])
            .contains("\\ul{\\mbox{\\href{http://x.com}{txt}}}")
    );
    assert!(
        render(vec![Block::Para(vec![Inline::Strikeout(vec![link()])])])
            .contains("\\st{\\mbox{\\href{http://x.com}{txt}}}")
    );
    let sibling = render(vec![Block::Para(vec![
        Inline::Underline(str_inlines("u")),
        Inline::Space,
        link(),
    ])]);
    assert!(sibling.contains("\\ul{u} \\href{http://x.com}{txt}"));
    assert!(!sibling.contains("\\mbox"));
    let xref = render(vec![Block::Para(vec![Inline::Underline(vec![
        Inline::Link(
            Box::default(),
            str_inlines("txt"),
            Box::new(Target {
                url: "#sec".into(),
                title: String::new().into(),
            }),
        ),
    ])])]);
    assert!(xref.contains("\\ul{\\hyperref[sec]{txt}}"));
    assert!(!xref.contains("\\mbox"));
}

#[test]
fn math_inside_soul_uses_dollar_delimiters() {
    let math = |kind| Inline::Math(kind, "x^2".into());
    let inline = render(vec![Block::Para(vec![Inline::Underline(vec![math(
        MathType::InlineMath,
    )])])]);
    assert!(inline.contains("\\ul{$x^2$}"));
    let display = render(vec![Block::Para(vec![Inline::Strikeout(vec![math(
        MathType::DisplayMath,
    )])])]);
    assert!(display.contains("\\st{$$x^2$$}"));
    assert!(render(vec![Block::Para(vec![math(MathType::InlineMath)])]).contains("\\(x^2\\)"));
}

#[test]
fn footnote_with_code_block_closes_on_own_line() {
    let note = Inline::Note(vec![Block::CodeBlock(Box::default(), "x\n".into())]);
    let out = render(vec![Block::Para(vec![Inline::Str("a".into()), note])]);
    assert!(out.contains("\\begin{Verbatim}"));
    assert!(out.contains("\n}"));
}

#[test]
fn footnote_continuations_indent_without_indenting_following_text() {
    let mut body = Vec::new();
    for word in "alpha beta gamma delta epsilon zeta eta theta".split_whitespace() {
        if !body.is_empty() {
            body.push(Inline::Space);
        }
        body.push(Inline::Str(word.into()));
    }
    let blocks = vec![Block::Para(vec![
        Inline::Str("A".into()),
        Inline::Space,
        Inline::Str("note".into()),
        Inline::Note(vec![Block::Para(body)]),
        Inline::Space,
        Inline::Str("follows.".into()),
    ])];
    for (width, expected) in [
        (
            20,
            "A note\\footnote{alpha\n  beta gamma delta\n  epsilon zeta eta\n  theta} follows.",
        ),
        (
            17,
            "A note\\footnote{alpha\n  beta gamma\n  delta epsilon\n  zeta eta theta}\nfollows.",
        ),
    ] {
        assert_eq!(render_columns(blocks.clone(), width), expected);
    }
}

#[test]
fn footnote_code_keeps_its_spaces_between_indented_paragraphs() {
    let output = render_columns(
        vec![Block::Para(vec![Inline::Note(vec![
            Block::Para(str_inlines("first")),
            Block::CodeBlock(Box::default(), "  alpha\n    beta\n".into()),
            Block::Para(str_inlines("ending")),
        ])])],
        20,
    );
    assert!(
        output.contains("\\begin{Verbatim}\n  alpha\n    beta\n\\end{Verbatim}"),
        "{output}"
    );
    assert!(output.ends_with("\n\n  ending}"), "{output}");
}

#[test]
fn heading_prefixes_preserve_note_indentation() {
    let output = render_columns(
        vec![Block::Header(
            1,
            Box::default(),
            vec![Inline::Str("B".into()), Inline::Note(long_paragraph())],
        )],
        35,
    );
    assert!(
        output.starts_with("\\section[B]{\\texorpdfstring{B\\footnote{alpha"),
        "{output}"
    );
    assert!(
        output.contains("\n  beta gamma delta epsilon zeta eta\n"),
        "{output}"
    );
}

#[test]
fn deeply_nested_notes_keep_every_note() {
    let mut inline = Inline::Str("leaf".into());
    for _ in 0..5_000 {
        inline = Inline::Note(vec![Block::Para(vec![inline])]);
    }
    let output = render(vec![Block::Para(vec![inline])]);
    assert_eq!(output.matches("\\footnote{").count(), 1);
    assert_eq!(output.matches("\\footnotemark{}").count(), 4_999);
    assert_eq!(output.matches("\\footnotetext{").count(), 4_999);
    assert!(output.contains("leaf"));
}

#[test]
fn nested_captioned_tables_do_not_copy_page_headers() {
    use carta_ast::{Alignment, Caption, Cell, ColSpec, ColWidth, Row, Table, TableHead};

    fn captioned_table(content: Vec<Block>) -> Block {
        Block::Table(Box::new(Table {
            caption: Caption {
                long: vec![Block::Plain(str_inlines("c"))],
                ..Caption::default()
            },
            col_specs: vec![ColSpec {
                align: Alignment::AlignDefault,
                width: ColWidth::ColWidthDefault,
            }],
            head: TableHead {
                rows: vec![Row {
                    cells: vec![Cell {
                        attr: Attr::default(),
                        align: Alignment::AlignDefault,
                        row_span: 1,
                        col_span: 1,
                        content,
                    }],
                    ..Row::default()
                }],
                ..TableHead::default()
            },
            ..Table::default()
        }))
    }

    let mut block = Block::Plain(str_inlines("innermost"));
    for _ in 0..40 {
        block = captioned_table(vec![block]);
    }
    let document = Document {
        blocks: vec![block],
        ..Document::default()
    };
    let rendered = LatexWriter
        .write(&document, &WriterOptions::default())
        .unwrap();
    assert_eq!(rendered.matches("innermost").count(), 2);
    assert!(rendered.len() < 100_000);
}

fn one_row_table(width: carta_ast::ColWidth, cells: Vec<Vec<Block>>) -> Block {
    use carta_ast::{Alignment, Cell, ColSpec, Row, Table, TableBody};
    let column = ColSpec {
        align: Alignment::AlignDefault,
        width,
    };
    Block::Table(Box::new(Table {
        col_specs: vec![column; cells.len()],
        bodies: vec![TableBody {
            body: vec![Row {
                cells: cells
                    .into_iter()
                    .map(|content| Cell {
                        attr: Attr::default(),
                        align: Alignment::AlignDefault,
                        row_span: 1,
                        col_span: 1,
                        content,
                    })
                    .collect(),
                ..Row::default()
            }],
            ..TableBody::default()
        }],
        ..Table::default()
    }))
}

fn body_row(output: &str) -> &str {
    output
        .split("\\endlastfoot\n")
        .nth(1)
        .and_then(|rest| rest.split("\n\\end{longtable}").next())
        .unwrap()
}

#[test]
fn preserved_soft_breaks_in_cells_end_lines_with_content() {
    let note = Inline::Note(vec![Block::Para(vec![
        Inline::Str("n".into()),
        Inline::SoftBreak,
        Inline::Str("o".into()),
    ])]);
    let first = vec![Block::Plain(vec![
        Inline::Str("h".into()),
        note,
        Inline::SoftBreak,
        Inline::Str("k".into()),
    ])];
    let second = vec![Block::Plain(vec![
        Inline::SoftBreak,
        Inline::Str("j".into()),
        Inline::SoftBreak,
    ])];
    let document = Document {
        blocks: vec![one_row_table(
            carta_ast::ColWidth::ColWidthDefault,
            vec![first, second],
        )],
        ..Document::default()
    };
    let mut options = WriterOptions::default();
    options.wrap = WrapMode::Preserve;
    let output = LatexWriter.write(&document, &options).unwrap();
    assert_eq!(body_row(&output), "h\\footnote{n\n  o}\nk &\nj\n \\\\");
}

#[test]
fn sized_body_cells_box_only_hard_breaks_and_non_paragraph_blocks() {
    let paragraphs = vec![Block::Para(str_inlines("p")), Block::Para(str_inlines("q"))];
    let note_break = vec![Block::Plain(vec![
        Inline::Str("p".into()),
        Inline::Note(vec![Block::Para(vec![
            Inline::Str("n".into()),
            Inline::LineBreak,
            Inline::Str("o".into()),
        ])]),
    ])];
    let line_block = vec![Block::LineBlock(vec![str_inlines("a"), str_inlines("b")])];
    let table = one_row_table(
        carta_ast::ColWidth::ColWidth(0.3),
        vec![paragraphs, note_break, line_block],
    );
    assert_eq!(
        body_row(&render(vec![table])),
        r"p

q & \begin{minipage}[t]{\linewidth}\raggedright
p\footnote{n\\
  o}\strut
\end{minipage} & \begin{minipage}[t]{\linewidth}\raggedright
a\\
b
\end{minipage} \\"
    );
}

#[cfg(feature = "highlight")]
mod listings {
    use super::super::code::{listings_language, listings_options};
    use super::*;

    fn attr(id: &str, classes: &[&str], attributes: &[(&str, &str)]) -> Attr {
        Attr {
            id: id.into(),
            classes: classes.iter().map(|class| (*class).into()).collect(),
            attributes: attributes
                .iter()
                .map(|(key, value)| ((*key).into(), (*value).into()))
                .collect(),
        }
    }

    fn render_idiomatic(blocks: Vec<Block>) -> String {
        let mut options = WriterOptions::default();
        options.highlight.idiomatic = true;
        LatexWriter
            .write(
                &Document {
                    blocks,
                    ..Document::default()
                },
                &options,
            )
            .unwrap()
    }

    #[test]
    #[allow(clippy::arc_with_non_send_sync)]
    fn highlighted_block_keeps_trailing_blank_lines_flush_in_items() {
        let mut options = WriterOptions::default();
        options.highlight.highlighter =
            Some(std::sync::Arc::new(carta_highlight::Highlighter::new()));
        let code = Block::CodeBlock(Box::new(attr("c", &["unknown"], &[])), "a\n\n".into());
        let document = Document {
            blocks: vec![Block::BulletList(vec![vec![code]])],
            ..Document::default()
        };
        assert_eq!(
            LatexWriter.write(&document, &options).unwrap(),
            "\\begin{itemize}\n\\item\n\\protect\\phantomsection\\label{c}%\n\\begin{Shaded}\n\
             \\begin{Highlighting}[]\n\\NormalTok{a}\n\n\\end{Highlighting}\n\\end{Shaded}\n\
             \\end{itemize}"
        );
    }

    #[test]
    fn language_lookup_is_case_insensitive_and_braces_specials() {
        assert_eq!(listings_language("python"), Some("Python"));
        assert_eq!(listings_language("Python"), Some("Python"));
        assert_eq!(listings_language("C++"), Some("{C++}"));
        assert_eq!(listings_language("cpp"), Some("{C++}"));
        assert_eq!(listings_language("objective-c"), Some("C"));
        assert_eq!(listings_language("rust"), None);
    }

    #[test]
    fn options_order_language_numbers_first_attrs_label() {
        let attr = attr(
            "foo",
            &["python", "numberLines"],
            &[("startFrom", "3"), ("key", "value")],
        );
        assert_eq!(
            listings_options(&attr),
            "language=Python, numbers=left, firstnumber=3, key=value, label=foo"
        );
    }

    #[test]
    fn options_are_empty_for_a_bare_unknown_block() {
        assert_eq!(listings_options(&attr("", &["rust"], &[])), "");
    }

    #[test]
    fn a_non_alphanumeric_attribute_value_is_braced_and_escaped() {
        assert_eq!(
            listings_options(&attr("", &["python"], &[("k", "a_b")])),
            "language=Python, k={a\\_b}"
        );
    }

    #[test]
    fn the_first_mappable_class_names_the_language() {
        let out = render_idiomatic(vec![Block::CodeBlock(
            Box::new(attr("", &["rust", "python"], &[])),
            "a = 1\n".into(),
        )]);
        assert!(out.contains("\\begin{lstlisting}[language=Python]"));
    }

    #[test]
    fn an_identifier_becomes_a_label_option_not_an_anchor() {
        let out = render_idiomatic(vec![Block::CodeBlock(
            Box::new(attr("snippet", &["python"], &[])),
            "a = 1\n".into(),
        )]);
        assert!(out.contains("\\begin{lstlisting}[language=Python, label=snippet]"));
        assert!(!out.contains("phantomsection"));
    }
}

#[test]
fn list_indentation_keeps_literal_environment_contents_unchanged() {
    let code = "before\n\\begin{code}\nx = 1\n\\begin{verbatim}\n  keep\n\\end{verbatim}\n\\end{code}\nafter";
    assert_eq!(
        super::indent_list_body(code, 2),
        "  before\n\\begin{code}\nx = 1\n\\begin{verbatim}\n  keep\n\\end{verbatim}\n\\end{code}\n  after"
    );
    let listing = "\\begin{lstlisting}[numbers=left]\n  keep\n\\end{lstlisting}\n\nafter";
    assert_eq!(
        super::indent_list_body(listing, 2),
        "\\begin{lstlisting}[numbers=left]\n  keep\n\\end{lstlisting}\n\n  after"
    );
    let note = "\\begin{quote}\n\\begin{Verbatim}\nx\n\\end{Verbatim}\n\\end{quote}";
    assert_eq!(
        super::indent_outside_literals(note, 2, false),
        "\\begin{quote}\n\\begin{Verbatim}\nx\n\\end{Verbatim}\n  \\end{quote}"
    );
    assert!(super::ends_with_literal(
        "p\n\n\\begin{Shaded}\nx\n\\end{Shaded}"
    ));
    assert!(!super::ends_with_literal(note));
}

#[test]
fn headings_opening_items_leave_the_marker_line_to_a_space() {
    let heading = || Block::Header(2, Box::default(), str_inlines("H"));
    assert_eq!(
        render(vec![Block::BulletList(vec![vec![heading()]])]),
        "\\begin{itemize}\n\\item ~\n  \\subsection{H}\n\\end{itemize}"
    );
    assert_eq!(
        render(vec![Block::DefinitionList(vec![(
            str_inlines("t"),
            vec![vec![heading()]],
        )])]),
        "\\begin{description}\n\\item[t] ~ \n\\subsection{H}\n\\end{description}"
    );
    assert_eq!(
        render(vec![Block::BlockQuote(vec![Block::BulletList(vec![
            vec![heading()]
        ])])]),
        "\\begin{quote}\n\\begin{itemize}\n\\item ~\n  \\mbox{}%\n  \\subsection{H}\n\\end{itemize}\n\\end{quote}"
    );
}

#[test]
fn collected_runs_keep_blank_claims_at_both_ends() {
    let blank = || Block::Para(vec![Inline::Space]);
    let blocks = [blank(), Block::Para(str_inlines("x")), blank()];
    let options = WriterOptions::default();
    let context = Context::new(&options, Dialect::Article);
    let run = BlockRun::collect(|run| {
        for block in &blocks {
            push_block(run, block, FILL_COLUMN, context, 2);
        }
    });
    assert_eq!(run.text, "  x");
    assert!(run.blank_before && run.blank_after);
    let empty = BlockRun::collect(|run| run.push(&BlockRun::blank()));
    assert!(empty.text.is_empty() && empty.blank_before && empty.blank_after);
}

#[test]
fn deep_quote_and_list_nesting_indents_each_item_once() {
    let mut block = Block::Plain(str_inlines("x"));
    for _ in 0..400 {
        block = Block::BlockQuote(vec![Block::BulletList(vec![vec![block]])]);
    }
    let out = render(vec![block]);
    let innermost = format!("{}x", " ".repeat(800));
    assert!(out.lines().any(|line| line == innermost));
}

#[test]
fn caption_short_form_drops_notes_and_prefers_its_own_text() {
    let note = |text: &str| Inline::Note(vec![Block::Para(str_inlines(text))]);
    let mut inlines = vec![
        Inline::Str("a".into()),
        Inline::Emph(vec![Inline::Str("b".into()), note("n")]),
        note("m"),
    ];
    assert!(drop_notes(&mut inlines));
    assert_eq!(
        inlines,
        vec![
            Inline::Str("a".into()),
            Inline::Emph(vec![Inline::Str("b".into())])
        ]
    );
    assert!(!drop_notes(&mut inlines));
    let figure = |short: Option<Vec<Inline>>| {
        Block::Figure(
            Box::default(),
            Box::new(Caption {
                short,
                long: vec![Block::Plain(vec![Inline::Str("c".into()), note("n")])],
            }),
            vec![Block::Plain(str_inlines("body"))],
        )
    };
    let out = render(vec![figure(None)]);
    assert!(out.contains("\\caption[c]{c\\footnotemark{}}\n\\end{figure}\n\\footnotetext{n}"));
    let out = render(vec![figure(Some(str_inlines("s")))]);
    assert!(out.contains("\\caption[s]{c\\footnotemark{}}"));
}

#[test]
fn divisions_shift_the_sectioning_commands() {
    use carta_core::TopLevelDivision::{Chapter, Default, Part, Section};
    let heading = |level| Block::Header(level, Box::default(), str_inlines("T"));
    let render_with = |division, level| {
        let mut options = WriterOptions::default();
        options.top_level_division = division;
        let document = Document {
            blocks: vec![heading(level)],
            ..Document::default()
        };
        LatexWriter.write(&document, &options).unwrap()
    };
    for (division, level, expected) in [
        (Default, 1, "\\section{T}"),
        (Section, 6, "T"),
        (Chapter, 1, "\\chapter{T}"),
        (Chapter, 2, "\\section{T}"),
        (Chapter, 6, "\\subparagraph{T}"),
        (Part, 1, "\\part{T}"),
        (Part, 2, "\\chapter{T}"),
        (Part, 7, "\\subparagraph{T}"),
        (Part, 0, "T"),
    ] {
        assert_eq!(
            render_with(division, level),
            expected,
            "{division:?} {level}"
        );
    }
}
