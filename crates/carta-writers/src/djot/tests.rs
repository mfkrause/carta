use carta_ast::{ListAttributes, ListNumberDelim, ListNumberStyle};

use super::attributes::{auto_id, implied_id};
use super::blocks::ordered_markers;
use super::escaping::{escape_split, escape_text};
use super::layout::{Item, Start, fill, split_line_ends};

#[test]
fn escaping_depends_on_neighbours() {
    assert_eq!(escape_text("a--b", false), "a\\--b");
    assert_eq!(escape_text("x-:", false), "x-\\:");
    assert_eq!(escape_text("a: b", false), "a: b");
    assert_eq!(escape_text("a:b", false), "a\\:b");
    assert_eq!(escape_text("$`x", false), "\\$`x");
    assert_eq!(escape_text("...", false), "\\...");
    assert_eq!(escape_text("a$", false), "a\\$");
}

#[test]
fn smart_punctuation_turns_back_into_ascii() {
    assert_eq!(escape_text("a\u{2014}b\u{2026}", true), "a---b...");
}

#[test]
fn heading_identifier_splits_on_punctuation_but_keeps_underscores() {
    assert_eq!(auto_id("1. \u{dc}ber  a_b!c"), "1-\u{dc}ber-a_b-c");
    assert_eq!(auto_id("!?"), "?");
    assert_eq!(auto_id("()"), "sec");
    // Line and paragraph separators and NEL are not spaces.
    assert_eq!(
        auto_id("a\u{2028}b\u{85}c\u{a0}d\u{2029}"),
        "a\u{2028}b\u{85}c-d\u{2029}"
    );
    // The identifier drops one byte order mark opening the key, even when it is all there is.
    assert_eq!(implied_id(&auto_id("=\u{feff}\u{feff}y")), "\u{feff}y");
    assert_eq!(implied_id(&auto_id("\u{feff} a")), "-a");
    assert_eq!(implied_id(&auto_id("\u{feff}!")), "");
}

#[test]
fn ordered_markers_follow_style_and_delimiter() {
    let roman = ListAttributes {
        start: 3999,
        style: ListNumberStyle::UpperRoman,
        delim: ListNumberDelim::TwoParens,
    };
    assert_eq!(ordered_markers(&roman, 1), ["(MMMCMXCIX)"]);
    let alpha = ListAttributes {
        start: 26,
        style: ListNumberStyle::LowerAlpha,
        delim: ListNumberDelim::OneParen,
    };
    assert_eq!(ordered_markers(&alpha, 2), ["z)", "{)"]);
}

#[test]
fn embedded_newlines_always_end_the_line() {
    let items = split_line_ends(vec![
        Item::Text("`a\n\nb`".to_owned()),
        Item::Space,
        Item::Text("y\n".to_owned()),
        Item::Space,
        Item::Text("z".to_owned()),
    ]);
    let start = Start {
        column: 0,
        fresh_line: true,
        flush: false,
        hang: Some(0),
    };
    assert_eq!(fill(&items, Some(5), start), ["`a", "", "b` y", "z"]);
}

#[test]
fn only_a_space_of_the_text_after_a_newline_needs_a_guard() {
    use carta_ast::{Block, Format, Inline};

    let para = |inlines: Vec<Inline>| render(vec![Block::Para(inlines)], 72);
    let text = |text: &str| Inline::Str(text.into());
    assert_eq!(para(vec![text("y\n"), Inline::Space, text("z")]), "y\n{} z");
    assert_eq!(
        para(vec![text("y\n"), Inline::SoftBreak, text("z")]),
        "y\nz"
    );
    let raw = Inline::RawInline(Format("djot".into()), "y\n".into());
    assert_eq!(para(vec![raw, Inline::SoftBreak, text(" z")]), "y\n{} z");
}

#[test]
fn template_text_before_the_slot_shortens_the_first_line() {
    use carta_ast::{Block, Document, Inline};
    use carta_core::{Slot, Writer, WriterOptions};

    let words = "a long title with many words".split(' ');
    let mut inlines = Vec::new();
    for (index, word) in words.enumerate() {
        if index > 0 {
            inlines.push(Inline::Space);
        }
        inlines.push(Inline::Str(word.into()));
    }
    let document = Document {
        blocks: vec![Block::Plain(inlines)],
        ..Document::default()
    };
    let mut options = WriterOptions::default();
    options.columns = Some(28);
    options.slot = Slot {
        column: 2,
        indent: 0,
    };
    assert_eq!(
        super::DjotWriter.write(&document, &options).ok().as_deref(),
        Some("a long title with many\nwords")
    );
}

#[test]
fn code_fence_outgrows_every_backtick_line() {
    use carta_ast::{Block, Document};
    use carta_core::{Writer, WriterOptions};

    let fenced = |text: &str| {
        let document = Document {
            blocks: vec![Block::CodeBlock(Box::default(), text.into())],
            ..Document::default()
        };
        super::DjotWriter
            .write(&document, &WriterOptions::default())
            .unwrap_or_default()
    };
    assert_eq!(fenced("a\n```\nb"), "````\na\n```\nb\n````");
    assert_eq!(fenced("a\n \t````\nb"), "`````\na\n \t````\nb\n`````");
    assert_eq!(fenced("a ```\n``"), "```\na ```\n``\n```");
}

#[test]
fn heading_too_deep_to_write_fails() {
    use carta_ast::{Block, Document};
    use carta_core::{Error, Writer, WriterOptions};

    let document = Document {
        blocks: vec![Block::Header(i64::MAX, Box::default(), Vec::new())],
        ..Document::default()
    };
    assert!(matches!(
        super::DjotWriter.write(&document, &WriterOptions::default()),
        Err(Error::OutputTooLarge)
    ));
}

/// Renders `blocks` as Djot with lines filled to `columns`.
fn render(blocks: Vec<carta_ast::Block>, columns: usize) -> String {
    use carta_core::{Writer, WriterOptions};

    let document = carta_ast::Document {
        blocks,
        ..carta_ast::Document::default()
    };
    let mut options = WriterOptions::default();
    options.columns = Some(columns);
    super::DjotWriter
        .write(&document, &options)
        .unwrap_or_default()
}

#[test]
fn text_of_no_width_at_the_first_column_keeps_the_line_start() {
    let items = [
        Item::Text("\t".to_owned()),
        Item::Space,
        Item::Text("a".to_owned()),
    ];
    let start = |flush| Start {
        column: 0,
        fresh_line: true,
        flush,
        hang: Some(0),
    };
    assert_eq!(fill(&items, None, start(true)), ["\ta"]);
    assert_eq!(fill(&items, None, start(false)), ["\t a"]);
}

#[test]
fn a_group_opening_after_a_blank_escapes_its_first_colon() {
    assert_eq!(
        escape_split("a :", false, 2),
        ("a ".to_owned(), "\\:".to_owned())
    );
    assert_eq!(
        escape_split("a\t:", false, 2),
        ("a\t".to_owned(), "\\:".to_owned())
    );
    assert_eq!(
        escape_split("a:", false, 1),
        ("a".to_owned(), ":".to_owned())
    );
    assert_eq!(
        escape_split("a :", false, 3),
        ("a :".to_owned(), String::new())
    );
}

#[test]
fn a_quote_ending_in_a_blank_line_separates_except_before_a_quote() {
    use carta_ast::{Block, Inline};

    let para = |text: &str| Block::Para(vec![Inline::Str(text.into())]);
    let ending_blank = Block::BlockQuote(vec![
        para("a"),
        Block::BlockQuote(vec![Block::Plain(vec![])]),
    ]);
    assert_eq!(
        render(vec![ending_blank.clone(), para("b")], 72),
        "> a\n>\nb"
    );
    assert_eq!(
        render(vec![ending_blank, Block::BlockQuote(vec![para("b")])], 72),
        "> a\n>\n\n> b"
    );
}

#[test]
fn a_lone_note_label_keeps_the_gap_of_blocks_rendering_nothing() {
    use carta_ast::{Block, Inline};

    let note = Inline::Note(vec![
        Block::Para(vec![]),
        Block::Para(vec![Inline::Str("a".into())]),
    ]);
    assert_eq!(
        render(vec![Block::Para(vec![note])], 5),
        "[^1]\n\n[^1]:\n\n    a"
    );
}

#[test]
fn an_opening_soft_break_breaks_only_past_the_page_width() {
    use carta_ast::{Attr, Block, Inline};

    let opening = |word: &str| Block::Para(vec![Inline::SoftBreak, Inline::Str(word.into())]);
    let note = |word: &str| Block::Para(vec![Inline::Note(vec![opening(word)])]);
    assert_eq!(render(vec![note("a")], 5), "[^1]\n\n[^1]:\n    a");
    assert_eq!(render(vec![note("aaaaa")], 5), "[^1]\n\n[^1]:\n\n    aaaaa");
    let decimal = ListAttributes {
        start: 1,
        style: ListNumberStyle::Decimal,
        delim: ListNumberDelim::Period,
    };
    let ordered = Block::OrderedList(decimal, vec![vec![opening("a")]]);
    assert_eq!(render(vec![ordered], 2), "1.\n   a");
    let quote = |word: &str| Block::BlockQuote(vec![opening(word)]);
    assert_eq!(render(vec![quote("aaa")], 4), "> aaa");
    assert_eq!(render(vec![quote("aaaa")], 4), ">\n> aaaa");
    // Below an attribute line the opening space never breaks.
    let attr = Attr {
        attributes: vec![("wrapper".into(), "1".into()), ("k".into(), "v".into())],
        ..Attr::default()
    };
    let wrapped = Block::Div(Box::new(attr), vec![opening("aaaa")]);
    assert_eq!(render(vec![wrapped], 2), "{k=\"v\"}\naaaa");
    // A term below a lone marker measures against the page, prefixes not yet laid down.
    let term = |inlines: Vec<Inline>| Block::DefinitionList(vec![(inlines, vec![])]);
    let code = || Inline::Code(Box::default(), "x".into());
    assert_eq!(
        render(vec![term(vec![Inline::SoftBreak, code()])], 1),
        ":\n\n  `x`"
    );
    let spaced = vec![Inline::SoftBreak, Inline::Space, Inline::Str("a".into())];
    assert_eq!(render(vec![term(spaced)], 1), ":\n  {}\n  a");
    let bullets = |block| Block::BulletList(vec![vec![block]]);
    let nested = bullets(bullets(term(vec![Inline::SoftBreak, code()])));
    assert_eq!(render(vec![nested], 5), "- - :\n      `x`");
}

#[test]
fn only_blanks_and_line_ends_at_an_edge_brace_the_delimiters() {
    use carta_ast::{Block, Inline};

    let para = Block::Para(vec![
        Inline::Str("x".into()),
        Inline::Emph(vec![Inline::Str("\na".into())]),
        Inline::Str("y".into()),
        Inline::Emph(vec![Inline::Str("\u{a0}b".into())]),
        Inline::Strong(vec![Inline::Str("c\u{3000}".into())]),
    ]);
    assert_eq!(render(vec![para], 72), "x{_\na_}y_\u{a0}b_*c\u{3000}*");
    let soft = Block::Para(vec![
        Inline::Str("x".into()),
        Inline::Emph(vec![Inline::SoftBreak, Inline::Str("a".into())]),
        Inline::Strong(vec![Inline::LineBreak, Inline::Str("b".into())]),
    ]);
    assert_eq!(render(vec![soft], 72), "x{_ a_}*\\\nb*");
}

#[test]
fn a_pipe_cell_drops_a_last_line_of_blank_text_and_takes_a_column_when_filled() {
    use carta_ast::{Alignment, Block, Cell, ColSpec, ColWidth, Inline, Row, Table, TableBody};

    let cell = |inlines: Vec<Inline>| Cell {
        attr: carta_ast::Attr::default(),
        align: Alignment::AlignDefault,
        row_span: 1,
        col_span: 1,
        content: vec![Block::Plain(inlines)],
    };
    let text = |text: &str| vec![Inline::Str(text.into())];
    let column = |align| ColSpec {
        align,
        width: ColWidth::ColWidthDefault,
    };
    let rows = vec![
        Row {
            attr: carta_ast::Attr::default(),
            cells: vec![cell(text("\t")), cell(text("\t\n\t")), cell(text("a\n\t"))],
        },
        Row {
            attr: carta_ast::Attr::default(),
            cells: vec![cell(vec![]), cell(text("\u{200b}")), cell(text("bb"))],
        },
    ];
    let table = Table {
        col_specs: vec![
            column(Alignment::AlignDefault),
            column(Alignment::AlignRight),
            column(Alignment::AlignDefault),
        ],
        bodies: vec![TableBody {
            body: rows,
            ..TableBody::default()
        }],
        ..Table::default()
    };
    assert_eq!(
        render(vec![Block::Table(Box::new(table))], 72),
        "|   | \t  | a  |\n|  | \u{200b}  | bb |"
    );
}

#[test]
fn a_listed_table_row_ending_in_a_blank_line_needs_no_other() {
    use carta_ast::{Alignment, Block, Cell, ColSpec, ColWidth, Inline, Row, Table, TableBody};

    let row = |content: Vec<Block>| Row {
        attr: carta_ast::Attr::default(),
        cells: vec![Cell {
            attr: carta_ast::Attr::default(),
            align: Alignment::AlignDefault,
            row_span: 1,
            col_span: 1,
            content,
        }],
    };
    let word = |text: &str| vec![Inline::Str(text.into())];
    let quote_of_nothing = Block::BlockQuote(vec![Block::Plain(vec![])]);
    let table = Table {
        col_specs: vec![ColSpec {
            align: Alignment::AlignDefault,
            width: ColWidth::ColWidthDefault,
        }],
        bodies: vec![TableBody {
            body: vec![
                row(vec![Block::Para(word("a")), quote_of_nothing]),
                row(vec![Block::Plain(word("f"))]),
            ],
            ..TableBody::default()
        }],
        ..Table::default()
    };
    assert_eq!(
        render(vec![Block::Table(Box::new(table))], 72),
        "{.table}\n- \n\n- + a\n\n- + f"
    );
}

#[test]
fn an_empty_term_below_a_lone_marker_is_a_blank_line() {
    use carta_ast::{Block, Inline};

    let entry = |definition: Vec<Block>| {
        Block::DefinitionList(vec![(vec![Inline::SoftBreak], vec![definition])])
    };
    assert_eq!(render(vec![entry(vec![Block::Para(vec![])])], 1), ":");
    let word = Block::Para(vec![Inline::Str("d".into())]);
    assert_eq!(render(vec![entry(vec![word])], 1), ":\n\n  d");
    // A quote of nothing is a line of its own, which the blank term line merges into.
    let hollow_quote = Block::BlockQuote(vec![Block::Para(vec![])]);
    assert_eq!(render(vec![entry(vec![hollow_quote.clone()])], 1), ":\n");
    assert_eq!(render(vec![entry(vec![hollow_quote])], 2), ": \n");
}

#[test]
fn a_line_block_row_trims_through_wrappers_that_add_no_attributes() {
    use carta_ast::{Attr, Block, Citation, Inline};

    let wrapper = |classes: &[&str], children: Vec<Inline>| {
        let attr = Attr {
            classes: classes.iter().map(|class| (*class).into()).collect(),
            attributes: vec![("wrapper".into(), "1".into())],
            ..Attr::default()
        };
        Inline::Span(Box::new(attr), children)
    };
    let text = |text: &str| Inline::Str(text.into());
    let rows = vec![
        vec![text("a"), Inline::Space, wrapper(&[], vec![Inline::Space])],
        vec![
            text("b"),
            Inline::Space,
            wrapper(&["c"], vec![Inline::Space]),
        ],
        // Trimmed blanks still keep the break from the attributed span before them.
        vec![
            text("c"),
            Inline::Space,
            wrapper(&["c"], vec![Inline::Space]),
            wrapper(&[], vec![Inline::Space]),
        ],
        vec![
            text("d"),
            Inline::Space,
            Inline::Cite(Vec::<Citation>::new(), vec![wrapper(&[], vec![text(" ")])]),
        ],
        vec![text("e")],
    ];
    assert_eq!(
        render(vec![Block::LineBlock(rows)], 72),
        "a\\\nb {.c}\\\nc  {.c}\\\nd\\\ne"
    );
}

#[test]
fn two_empty_quotes_ending_a_tight_item_keep_their_blank_line() {
    use carta_ast::{Block, Inline};

    let quote = || Block::BlockQuote(vec![Block::Para(Vec::new())]);
    let plain = |text: &str| Block::Plain(vec![Inline::Str(text.into())]);
    let list = Block::BulletList(vec![
        vec![Block::Plain(Vec::new()), quote(), quote()],
        vec![plain("b"), quote(), quote()],
        vec![plain("c"), quote()],
        vec![plain("d")],
    ]);
    assert_eq!(render(vec![list], 72), "- \n\n- b\n\n- c\n- d");
    let note = Block::Para(vec![
        Inline::Str("a".into()),
        Inline::Note(vec![Block::Para(Vec::new()), quote()]),
    ]);
    assert_eq!(render(vec![note], 72), "a[^1]\n\n[^1]: \n");
}

#[test]
fn only_top_level_blocks_rendering_nothing_open_the_body() {
    use carta_ast::{Block, Document, Format, Inline};
    use carta_core::{BodyOpening, Writer, WriterOptions};

    let opening = |blocks| {
        let document = Document {
            blocks,
            ..Document::default()
        };
        super::DjotWriter
            .write_body(&document, &WriterOptions::default())
            .map(|(_, opening)| opening)
            .unwrap_or_default()
    };
    let hollow = || Block::RawBlock(Format("html".into()), "".into());
    let quote = || Block::BlockQuote(vec![hollow()]);
    let para = || Block::Para(vec![Inline::Str("x".into())]);
    let expected = |gap, empty_lines, marked_line: Option<&str>| BodyOpening {
        gap,
        empty_lines,
        marked_line: marked_line.map(str::to_owned),
        ..BodyOpening::default()
    };
    assert_eq!(
        opening(vec![hollow(), quote(), para()]),
        expected(true, 1, None)
    );
    assert_eq!(opening(vec![quote(), hollow()]), expected(false, 1, None));
    assert_eq!(
        opening(vec![Block::BlockQuote(vec![hollow(), para()])]),
        expected(false, 0, Some(">"))
    );
    assert_eq!(
        opening(vec![Block::Div(
            Box::default(),
            vec![hollow(), quote(), para()]
        )]),
        expected(false, 0, None)
    );
}

#[test]
fn quote_prefixes_on_the_marker_line_strip_through_wrapper_divs() {
    use super::blocks::strip_quote_prefixes;
    use carta_ast::{Attr, Block, Inline};

    let wrapper = |blocks: Vec<Block>| {
        let attr = Attr {
            attributes: vec![("wrapper".into(), "1".into())],
            ..Attr::default()
        };
        Block::Div(Box::new(attr), blocks)
    };
    let quote = |blocks: Vec<Block>| Block::BlockQuote(blocks);
    let para = Block::Para(vec![Inline::Str("a".into())]);
    let nested = [
        wrapper(vec![wrapper(vec![])]),
        quote(vec![wrapper(vec![]), quote(vec![para])]),
    ];
    assert_eq!(strip_quote_prefixes("> > a", &nested), "a");
    // A quote of no content shows its bare prefix.
    let hollow = [wrapper(vec![]), quote(vec![wrapper(vec![])])];
    assert_eq!(strip_quote_prefixes(">", &hollow), ">");
}

#[test]
fn a_division_ends_a_section_only_through_its_opening_blocks() {
    use super::sections::ends_section;
    use carta_ast::{Block, Inline};

    let heading = |level| Block::Header(level, Box::default(), vec![Inline::Str("h".into())]);
    let div = |blocks: Vec<Block>| Block::Div(Box::default(), blocks);
    assert!(ends_section(&div(vec![div(vec![heading(3)])]), 4));
    assert!(!ends_section(&div(vec![div(vec![heading(5)])]), 4));
    assert!(!ends_section(
        &div(vec![Block::HorizontalRule, heading(3)]),
        4
    ));
}

#[test]
fn code_fences_outgrow_only_lines_that_would_close_them() {
    use carta_ast::{Attr, Block};

    let fence = |text: &str, attributes: Vec<(&str, &str)>| {
        let attr = Attr {
            attributes: attributes
                .into_iter()
                .map(|(key, value)| (key.into(), value.into()))
                .collect(),
            ..Attr::default()
        };
        let rendered = render(vec![Block::CodeBlock(Box::new(attr), text.into())], 72);
        rendered
            .lines()
            .find(|line| line.starts_with('`'))
            .unwrap_or_default()
            .to_owned()
    };
    assert_eq!(fence("```x", vec![]), "```");
    assert_eq!(fence("````x", vec![]), "````");
    assert_eq!(fence("  ````x", vec![]), "```");
    assert_eq!(fence("  ````", vec![]), "`````");
    assert_eq!(fence("```` \t", vec![]), "`````");
    assert_eq!(fence("x", vec![("lang", "py"), ("lang", "rb")]), "``` py");
    // A language that would not read back as one plain fence word stays off the fence.
    for lossy in ["a b", "`", "=html", "a\nb"] {
        assert_eq!(fence("x", vec![("lang", lossy)]), "```");
    }
    assert_eq!(fence("x", vec![("lang", ""), ("lang", "rb")]), "```");
    // The language stays on the fence line however narrow the page.
    let attr = Attr {
        attributes: vec![("lang".into(), "py".into())],
        ..Attr::default()
    };
    let narrow = render(vec![Block::CodeBlock(Box::new(attr), "x".into())], 5);
    assert_eq!(narrow, "{lang=\"py\"}\n``` py\nx\n```");
}

#[test]
fn body_endings_follow_what_the_body_ends_with() {
    use carta_ast::{Attr, Block, Document, Format, Inline};
    use carta_core::{BodyEnding, Writer, WriterOptions};

    let opening = |blocks| {
        let document = Document {
            blocks,
            ..Document::default()
        };
        super::DjotWriter
            .write_body(&document, &WriterOptions::default())
            .unwrap_or_default()
    };
    let para = || Block::Para(vec![Inline::Str("a".into())]);
    let empty_quote = || Block::BlockQuote(vec![Block::Plain(Vec::new())]);
    let raw = |text: &str| Block::RawBlock(Format("djot".into()), text.into());
    let wrapper = Attr {
        attributes: vec![("wrapper".into(), "1".into())],
        ..Attr::default()
    };
    let noted = Block::Para(vec![Inline::Note(vec![para(), empty_quote()])]);
    assert_eq!(opening(vec![noted]).1.ending, BodyEnding::Line);
    assert_eq!(
        opening(vec![para(), empty_quote()]).1.ending,
        BodyEnding::Soft
    );
    assert_eq!(opening(vec![para()]).1.ending, BodyEnding::Blank);
    let hollow = Block::Div(Box::new(wrapper), Vec::new());
    assert_eq!(opening(vec![hollow]).1.ending, BodyEnding::Break);
    let (text, newlines) = opening(vec![raw("\n\n\n"), empty_quote()]);
    assert_eq!((text.as_str(), newlines.hard_lines), ("\n", 2));
    let lone = opening(vec![raw("\n"), Block::Para(Vec::new())]).1;
    assert_eq!((lone.gap, lone.empty_lines), (false, 1));
    let gap = opening(vec![raw("\n"), empty_quote()]).1;
    assert_eq!((gap.gap, gap.empty_lines), (true, 1));
}

#[test]
fn edge_text_joins_its_strings_and_a_quote_opens_on_a_soft_break() {
    use carta_ast::{Block, Inline, QuoteType};

    let text = |value: &str| Inline::Str(value.into());
    let para = Block::Para(vec![
        Inline::Emph(vec![text(""), Inline::Space, text("a")]),
        Inline::Strong(vec![text("b"), Inline::Space, text("")]),
        Inline::Emph(vec![text("")]),
        Inline::Quoted(QuoteType::DoubleQuote, vec![Inline::SoftBreak, text("c")]),
        Inline::Quoted(QuoteType::SingleQuote, vec![text("d"), Inline::SoftBreak]),
        Inline::Emph(vec![Inline::SoftBreak, text("e")]),
    ]);
    assert_eq!(render(vec![para], 72), "{_ a_}{*b *}__\" c\"{'d '}{_ e_}");
}

#[test]
fn separators_swallow_line_ends_at_the_edges_of_text_blocks() {
    use carta_ast::{Block, Inline};

    let para = |value: &str| Block::Para(vec![Inline::Str(value.into())]);
    let div = Block::Div(Box::default(), vec![para("\na")]);
    assert_eq!(render(vec![div], 72), ":::\n\na\n\n:::");
    assert_eq!(render(vec![para("x"), para("\n\na")], 72), "x\n\na");
    assert_eq!(render(vec![para("a\n\n\n"), para("b")], 72), "a\n\nb");
    let quote = Block::BlockQuote(vec![para("a\n\n")]);
    assert_eq!(render(vec![quote], 72), "> a");
    let definitions = Block::DefinitionList(vec![(
        vec![Inline::Str("t".into())],
        vec![vec![Block::Plain(vec![Inline::Str("\n\nd".into())])]],
    )]);
    assert_eq!(render(vec![definitions], 72), ": t\n\n  d");
}

#[test]
fn raw_djot_keeps_the_empty_lines_after_its_last_line_end() {
    use carta_ast::{Block, Format, Inline};

    let raw = |text: &str| Block::RawBlock(Format("djot".into()), text.into());
    let para = Block::Para(vec![Inline::Str("y".into())]);
    assert_eq!(
        render(vec![Block::BlockQuote(vec![raw("foo\n\n\n")])], 72),
        "> foo\n>"
    );
    assert_eq!(render(vec![raw("foo\n\n\n\n"), para], 72), "foo\n\n\ny");
}

#[test]
fn a_metadata_value_with_notes_ends_on_its_own_line_end() {
    use carta_ast::{Block, Inline};
    use carta_core::{BodyEnding, Writer, WriterOptions};

    let ending = |inlines| {
        let (text, layout) = super::DjotWriter
            .write_meta_blocks(&[Block::Para(inlines)], &WriterOptions::default())
            .unwrap_or_default()
            .unwrap_or_default();
        (text, layout.ending)
    };
    let noted = vec![
        Inline::Str("h".into()),
        Inline::Note(vec![Block::Para(vec![Inline::Str("n".into())])]),
    ];
    assert_eq!(
        ending(noted),
        ("h[^1]\n\n[^1]: n".to_owned(), BodyEnding::Line)
    );
    assert_eq!(
        ending(vec![Inline::Str("h".into())]),
        ("h".to_owned(), BodyEnding::Blank)
    );
}

#[test]
fn a_heading_omits_the_key_of_an_implied_identifier_with_its_byte_order_mark() {
    use carta_ast::{Attr, Block, Inline};

    let heading = |id: &str, text: &str| {
        let attr = Attr {
            id: id.into(),
            ..Attr::default()
        };
        Block::Header(2, Box::new(attr), vec![Inline::Str(text.into())])
    };
    // The first heading implies `y` from the key `\u{feff}y`, which the second then omits.
    let blocks = vec![heading("y", "\u{feff}y"), heading("\u{feff}y", "z")];
    assert_eq!(render(blocks, 72), "## \u{feff}y\n\n## z");
    let blocks = vec![heading("y", "\u{feff}y"), heading("y", "z")];
    assert_eq!(render(blocks, 72), "## \u{feff}y\n\n{#y}\n## z");
}

#[test]
fn an_autolink_measures_its_text_apart_from_the_bracket() {
    use carta_ast::{Attr, Block, Inline, Target};

    let link = Inline::Link(
        Box::new(Attr {
            classes: vec!["uri".into()],
            ..Attr::default()
        }),
        vec![Inline::Str("\u{301}:".into())],
        Box::new(Target {
            url: "\u{301}:".into(),
            title: "".into(),
        }),
    );
    // A leading combining mark takes a column, so the line breaks before `b`.
    let para = Block::Para(vec![
        link,
        Inline::Space,
        Inline::Str("a".into()),
        Inline::Space,
        Inline::Str("b".into()),
    ]);
    assert_eq!(render(vec![para], 7), "<\u{301}:> a\nb");
}

#[test]
fn a_list_below_an_attribute_line_on_a_marker_line_gets_no_extra_room() {
    use carta_ast::{Attr, Block, Inline};

    let words = |text: &str| {
        let mut inlines = Vec::new();
        for (index, word) in text.split(' ').enumerate() {
            if index > 0 {
                inlines.push(Inline::Space);
            }
            inlines.push(Inline::Str(word.into()));
        }
        inlines
    };
    let wrapper = Attr {
        classes: vec!["c".into()],
        attributes: vec![("wrapper".into(), "1".into())],
        ..Attr::default()
    };
    let inner = Block::BulletList(vec![vec![Block::Plain(words("aaaa bbbb cccc"))]]);
    let quote = Block::BlockQuote(vec![Block::Div(Box::new(wrapper), vec![inner])]);
    let list = Block::BulletList(vec![vec![quote]]);
    assert_eq!(
        render(vec![list], 18),
        "- {.c}\n  > - aaaa bbbb\n  >   cccc"
    );
}

#[test]
fn metadata_blocks_render_as_inside_a_container() {
    use carta_ast::{Attr, Block, Inline};
    use carta_core::{BodyEnding, Writer, WriterOptions};

    let value = |blocks: Vec<Block>| {
        let (text, layout) = super::DjotWriter
            .write_meta_blocks(&blocks, &WriterOptions::default())
            .unwrap_or_default()
            .unwrap_or_default();
        (text, layout.ending)
    };
    // No blocks at all still end the line the value lands on.
    assert_eq!(value(vec![]), (String::new(), BodyEnding::Line));
    let attr = Attr {
        id: "a".into(),
        attributes: vec![("class".into(), "z".into())],
        ..Attr::default()
    };
    let heading = Block::Header(1, Box::new(attr), vec![Inline::Str("a".into())]);
    assert_eq!(value(vec![heading.clone()]).0, "{#a .z}\n# a");
    assert_eq!(
        value(vec![Block::Div(Box::default(), vec![heading])]).0,
        ":::\n{#a .z}\n# a\n\n:::"
    );
}

#[test]
fn template_text_before_the_slot_takes_the_place_of_opening_quote_prefixes() {
    use carta_ast::{Block, Document, Inline};
    use carta_core::{Slot, Writer, WriterOptions};

    let para = |text: &str| Block::Para(vec![Inline::Str(text.into())]);
    let quoted = |column| {
        let document = Document {
            blocks: vec![Block::BlockQuote(vec![
                Block::BlockQuote(vec![para("q")]),
                para("r"),
            ])],
            ..Document::default()
        };
        let mut options = WriterOptions::default();
        options.slot = Slot { column, indent: 0 };
        super::DjotWriter
            .write(&document, &options)
            .unwrap_or_default()
    };
    assert_eq!(quoted(0), "> > q\n>\n> r");
    assert_eq!(quoted(2), "q\n>\n> r");
}

#[test]
fn a_heading_below_level_one_has_no_hashes() {
    use carta_ast::{Attr, Block, Inline};

    let heading = |level| {
        let attr = Attr {
            classes: vec!["c".into()],
            ..Attr::default()
        };
        Block::Header(level, Box::new(attr), vec![Inline::Str("a".into())])
    };
    assert_eq!(render(vec![heading(-1)], 72), "{.c}\na");
    assert_eq!(render(vec![heading(0)], 72), "{.c}\na");
}
