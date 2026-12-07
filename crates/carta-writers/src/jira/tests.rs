use super::*;
use carta_ast::Document;

fn render(blocks: Vec<Block>) -> String {
    let document = Document {
        blocks,
        ..Document::default()
    };
    JiraWriter
        .write(&document, &WriterOptions::default())
        .expect("jira writer is infallible over these inputs")
}

fn para(inlines: Vec<Inline>) -> Block {
    Block::Para(inlines)
}

fn math(kind: MathType, tex: &str) -> Inline {
    Inline::Math(kind, tex.to_owned().into())
}

fn inline(tex: &str) -> String {
    render(vec![para(vec![math(MathType::InlineMath, tex)])])
}

fn display(tex: &str) -> String {
    render(vec![para(vec![math(MathType::DisplayMath, tex)])])
}

fn str_inline(text: &str) -> Inline {
    Inline::Str(text.to_owned().into())
}

#[test]
fn superscript_lowers_to_caret_markup() {
    assert_eq!(inline("a^2"), "_a_^2^");
}

#[test]
fn subscript_lowers_to_tilde_markup() {
    assert_eq!(inline("a_n"), "_a_~_n_~");
}

#[test]
fn binary_operator_and_relation_carry_typographic_spacing() {
    // Math spacing around `+` and `=` is word-like, so following variables get braced markers.
    assert_eq!(
        inline("a^2 + b^2 = c^2"),
        "_a_^2^\u{2005}+\u{2005}{_}b{_}^2^\u{2004}=\u{2004}{_}c{_}^2^"
    );
}

#[test]
fn greek_letters_render_as_unicode() {
    assert_eq!(inline("\\alpha+\\beta"), "_α_\u{2005}+\u{2005}{_}β{_}");
}

#[test]
fn blackboard_alphabet_renders_as_unicode_symbol() {
    assert_eq!(inline("\\mathbb{R}"), "ℝ");
}

#[test]
fn bold_alphabet_lowers_to_strong_markup() {
    assert_eq!(inline("\\mathbf{v}"), "*v*");
}

#[test]
fn accent_renders_as_combining_mark_inside_emphasis() {
    assert_eq!(inline("\\bar{x}"), "_x\u{304}_");
}

#[test]
fn integral_lowers_to_symbol_with_scripts_and_thin_space() {
    // The thin space (`\,`) is word-like, so the differential's variable is brace-guarded.
    assert_eq!(
        inline("\\int_0^1 x \\, dx"),
        "∫{~}0{~}^1^_x_\u{2006}{_}d{_}_x_"
    );
}

#[test]
fn inline_math_threads_surrounding_text_into_edge_guards() {
    let out = render(vec![para(vec![
        str_inline("x"),
        math(MathType::InlineMath, "a^2"),
        str_inline("y"),
    ])]);
    assert_eq!(out, "x{_}a{_}{^}2{^}y");
}

#[test]
fn display_math_stands_on_its_own_line() {
    assert_eq!(display("a^2"), "\n_a_^2^\n");
}

#[test]
fn display_math_breaks_surrounding_inline_content() {
    let out = render(vec![para(vec![
        str_inline("before"),
        Inline::Space,
        math(MathType::DisplayMath, "a^2"),
        Inline::Space,
        str_inline("after"),
    ])]);
    assert_eq!(out, "before \n_a_^2^\n after");
}

#[test]
fn inline_fallback_wraps_source_in_single_dollars() {
    // No single-line form: verbatim in `$…$`, braces escaped, content-flanked backslash literal.
    assert_eq!(inline("\\frac{1}{2}"), "$\\frac\\{1\\}\\{2\\}$");
}

#[test]
fn display_fallback_wraps_source_in_double_dollars_on_its_own_line() {
    assert_eq!(display("\\sqrt{x}"), "\n$$\\sqrt\\{x\\}$$\n");
}

#[test]
fn empty_inline_math_contributes_nothing() {
    let out = render(vec![para(vec![
        str_inline("x"),
        math(MathType::InlineMath, "  "),
        str_inline("y"),
    ])]);
    assert_eq!(out, "xy");
}

#[test]
fn empty_display_math_emits_an_empty_framed_line() {
    let out = render(vec![para(vec![
        str_inline("x"),
        math(MathType::DisplayMath, ""),
        str_inline("y"),
    ])]);
    assert_eq!(out, "x\n\ny");
}

#[test]
fn preceding_emphasis_guards_against_convertible_math_starting_with_a_letter() {
    let out = render(vec![para(vec![
        Inline::Emph(vec![str_inline("word")]),
        math(MathType::InlineMath, "\\mathbb{R}"),
    ])]);
    assert_eq!(out, "{_}word{_}ℝ");
}

#[test]
fn markers_treat_every_space_but_the_plain_one_as_content() {
    assert_eq!(escape_text_with("a\u{a0}_b", None, None), "a\u{a0}_b");
    assert_eq!(
        escape_text_with("*\u{2003}b", Some(' '), None),
        "\\*\u{2003}b"
    );
    assert_eq!(escape_text_with("a\t-", None, Some(' ')), "a\t\\-");
}

#[test]
fn only_plain_space_and_line_break_are_word_boundaries() {
    assert!(is_word_boundary(' '));
    assert!(is_word_boundary(LINE_BREAK));
    assert!(!is_word_boundary('\n'));
    assert!(!is_word_boundary('\u{00a0}'));
    assert!(!is_word_boundary('\u{2004}'));
    assert!(!is_word_boundary('\u{2005}'));
    assert!(!is_word_boundary('\u{2006}'));
    assert!(!is_word_boundary('\t'));
}

#[test]
fn deep_nesting_falls_back_without_panicking() {
    // Past the depth limit conversion must degrade to verbatim, not overflow the stack.
    let tex = format!("{}x{}", "{".repeat(5000), "}".repeat(5000));
    let out = inline(&tex);
    assert!(out.starts_with('$') && out.ends_with('$'));
}

/// Render a single plain-text token as the writer would, with no surrounding inlines.
fn text(value: &str) -> String {
    render(vec![para(vec![str_inline(value)])])
}

#[test]
fn lone_backslash_between_words_stays_literal() {
    assert_eq!(text("a\\b"), "a\\b");
    assert_eq!(text("path\\to\\file"), "path\\to\\file");
}

#[test]
fn backslash_at_an_edge_becomes_the_entity() {
    assert_eq!(text("\\start"), "&bsol;start");
    assert_eq!(text("end\\"), "end&bsol;");
}

#[test]
fn backslash_between_spaces_stays_literal() {
    assert_eq!(text("a \\ b"), "a \\ b");
}

#[test]
fn consecutive_backslashes_become_entities() {
    assert_eq!(text("x\\\\y"), "x&bsol;&bsol;y");
}

#[test]
fn backslash_before_a_marker_becomes_the_entity() {
    assert_eq!(text("a\\*b"), "a&bsol;\\*b");
    assert_eq!(text("\\*end"), "&bsol;\\*end");
}

#[test]
fn open_paren_inside_a_word_stays_bare() {
    assert_eq!(text("a(b)c"), "a(b)c");
    assert_eq!(text("a (b) c"), "a \\(b) c");
}

#[test]
fn open_paren_before_an_emoticon_body_is_escaped() {
    assert_eq!(text("(x)"), "\\(x)");
    assert_eq!(text("(y)"), "\\(y)");
    assert_eq!(text("f(x)"), "f\\(x)");
    assert_eq!(text("(!)"), "\\(!)");
}

#[test]
fn space_flanked_open_paren_escapes_only_at_the_trailing_edge() {
    assert_eq!(text("a ( b"), "a ( b");
    assert_eq!(text("a ( ( b"), "a ( ( b");
    assert_eq!(text("a ( )"), "a ( )");
    assert_eq!(text("a ( "), "a \\(");
}

#[test]
fn space_flanked_open_paren_consults_the_inline_stream_for_the_trailing_edge() {
    // The trailing-edge test must consult the inline stream, not just this token's own tail.
    let prose = render(vec![para(vec![
        str_inline("a"),
        Inline::Space,
        str_inline("("),
        Inline::Space,
        str_inline("b"),
    ])]);
    assert_eq!(prose, "a ( b");
    let trailing_space = render(vec![para(vec![
        str_inline("a"),
        Inline::Space,
        str_inline("("),
        Inline::Space,
    ])]);
    assert_eq!(trailing_space, "a ( ");
    let document_edge = render(vec![para(vec![
        str_inline("a"),
        Inline::Space,
        str_inline("("),
    ])]);
    assert_eq!(document_edge, "a \\(");
    let before_markup = render(vec![para(vec![
        str_inline("a"),
        Inline::Space,
        str_inline("("),
        Inline::Emph(vec![str_inline("b")]),
    ])]);
    assert_eq!(before_markup, "a \\(_b_");
}

#[test]
fn open_paren_at_an_edge_is_escaped() {
    assert_eq!(text("(start"), "\\(start");
    assert_eq!(text("("), "\\(");
}

#[test]
fn open_paren_does_not_over_escape_a_following_marker() {
    assert_eq!(text("z(!)"), "z\\(!)");
}

#[test]
fn text_emoticons_escape_their_leading_punctuation() {
    assert_eq!(text(":)"), "\\:)");
    assert_eq!(text(":("), "\\:(");
    assert_eq!(text(":P"), "\\:P");
    assert_eq!(text(":D"), "\\:D");
    assert_eq!(text(";)"), "\\;)");
    assert_eq!(text(";P"), "\\;P");
    assert_eq!(text(";D"), "\\;D");
}

#[test]
fn colon_emoticon_escapes_when_followed_by_a_word() {
    assert_eq!(text("a:)"), "a\\:)");
    assert_eq!(text(":)x"), ":)x");
}

#[test]
fn wink_letter_emoticon_needs_a_boundary_on_both_sides() {
    assert_eq!(text("a;P"), "a;P");
    assert_eq!(text(";P)"), ";P)");
    assert_eq!(text(" ;P "), " \\;P");
}

#[test]
fn colon_open_paren_emoticon_escapes_the_colon_only() {
    assert_eq!(text(":("), "\\:(");
    assert_eq!(text(":(x"), ":\\(x");
}

#[test]
fn slash_adjacent_open_paren_stays_bare() {
    assert_eq!(text("a(/"), "a(/");
    assert_eq!(text("/(x"), "/(x");
}

#[test]
fn run_of_markers_escapes_every_member() {
    assert_eq!(text("a -- b"), "a \\-\\- b");
    assert_eq!(text("a---b"), "a\\-\\-\\-b");
    assert_eq!(text("__x"), "\\_\\_x");
    assert_eq!(text("++plus++"), "\\+\\+plus\\+\\+");
    assert_eq!(text("a !! b"), "a \\!\\! b");
}

#[test]
fn interior_marker_of_a_long_run_is_escaped() {
    assert_eq!(text("*_*"), "\\*\\_\\*");
    assert_eq!(text("-+-"), "\\-\\+\\-");
    assert_eq!(text("a*-+b"), "a\\*\\-\\+b");
}

#[test]
fn marker_against_punctuation_is_escaped() {
    assert_eq!(text("a:*:b"), "a:\\*:b");
    assert_eq!(text("a)*)b"), "a)*)b");
}

#[test]
fn marker_against_an_entity_backslash_is_escaped() {
    assert_eq!(text("a*\\"), "a\\*&bsol;");
    assert_eq!(text("x*\\y"), "x\\*&bsol;y");
    assert_eq!(text("\\*a"), "&bsol;\\*a");
}

#[test]
fn a_line_break_bounds_markup_like_the_text_edge() {
    let broken = |before: &str, after: &str| {
        render(vec![para(vec![
            str_inline(before),
            Inline::LineBreak,
            str_inline(after),
        ])])
    };
    assert_eq!(broken("a\\", "b"), "a&bsol;\nb");
    assert_eq!(broken("a -", "(b"), "a \\-\n\\(b");
}

#[test]
fn a_newline_inside_text_is_ordinary_content() {
    assert_eq!(text("1\n\\end"), "1\n\\end");
}

#[test]
fn marker_against_a_neutralized_emoticon_stays_bare() {
    assert_eq!(text("a_:)"), "a_\\:)");
    assert_eq!(text(":(*<>:"), "\\:(*<>:");
    assert_eq!(text("a_(x)"), "a_\\(x)");
    assert_eq!(text("a_:x"), "a\\_:x");
}

#[test]
fn lone_marker_keeps_the_boundary_rule() {
    assert_eq!(text("a*b"), "a*b");
    assert_eq!(text("a - b"), "a - b");
    assert_eq!(text("a_b"), "a_b");
}

/// Render a single inline-code token as the writer would, with no surrounding inlines.
fn code(value: &str) -> String {
    render(vec![para(vec![Inline::Code(
        Box::default(),
        value.to_owned().into(),
    )])])
}

#[test]
fn inline_code_escapes_its_boundary_markers() {
    assert_eq!(code("(x)"), "{{\\(x)}}");
    assert_eq!(code("[y]"), "{{\\[y\\]}}");
    assert_eq!(code("*x*"), "{{\\*x\\*}}");
    assert_eq!(code("|x|"), "{{\\|x\\|}}");
}

#[test]
fn inline_code_leaves_interior_content_markers_bare() {
    assert_eq!(code("a*b"), "{{a*b}}");
    assert_eq!(code("a|b"), "{{a|b}}");
    assert_eq!(code("a--b"), "{{a\\-\\-b}}");
}

#[test]
fn inline_code_handles_backslashes_like_running_text() {
    assert_eq!(code("a\\b"), "{{a\\b}}");
    assert_eq!(code("a\\"), "{{a&bsol;}}");
}

#[test]
fn list_items_keep_empty_items_and_leading_code() {
    let items = vec![
        Vec::new(),
        vec![Block::CodeBlock(Box::default(), "code".into())],
        vec![para(vec![str_inline("text")])],
    ];
    assert_eq!(
        render(vec![Block::BulletList(items)]),
        "* \n* {noformat}\ncode{noformat}\n* text"
    );
}

#[test]
fn list_containers_keep_nested_markers_and_anchors() {
    for (child, expected) in [
        (para(vec![str_inline("text")]), "* {anchor:section}text"),
        (
            Block::BulletList(vec![vec![para(vec![str_inline("inner")])]]),
            "* {anchor:section}\n** inner",
        ),
        (
            Block::CodeBlock(Box::default(), "code".into()),
            "* {anchor:section}\n{noformat}\ncode{noformat}",
        ),
    ] {
        let container = Block::Div(
            Box::new(Attr {
                id: "section".into(),
                ..Attr::default()
            }),
            vec![child],
        );
        assert_eq!(
            render(vec![Block::BulletList(vec![vec![container]])]),
            expected
        );
    }
}

#[test]
fn empty_definitions_do_not_add_paragraph_breaks() {
    for (definition, expected) in [
        (Vec::new(), "* *term*"),
        (vec![para(Vec::new())], "* *term*\n"),
    ] {
        assert_eq!(
            render(vec![Block::DefinitionList(vec![(
                vec![str_inline("term")],
                vec![definition],
            )])]),
            expected
        );
    }
}

#[test]
fn mail_link_labelled_by_its_address_stands_alone() {
    let link = Inline::Link(
        Box::default(),
        vec![str_inline("me@e.com")],
        Box::new(Target {
            url: "mailto:me@e.com".into(),
            title: String::new().into(),
        }),
    );
    assert_eq!(render(vec![para(vec![link])]), "[mailto:me@e.com]");
}

#[test]
fn span_macros_bound_the_emphasis_beside_them() {
    let emphasis = |text: &str| Inline::Emph(vec![str_inline(text)]);
    let anchored = Inline::Span(
        Box::new(Attr {
            id: "mark".into(),
            ..Attr::default()
        }),
        vec![str_inline("b")],
    );
    assert_eq!(
        render(vec![para(vec![
            str_inline("a"),
            Inline::Space,
            emphasis("c"),
            anchored,
        ])]),
        "a _c_{anchor:mark}b"
    );
    let colored = Inline::Span(
        Box::new(Attr {
            attributes: vec![("color".into(), "red".into())],
            ..Attr::default()
        }),
        vec![emphasis("a")],
    );
    assert_eq!(
        render(vec![para(vec![colored, str_inline("b")])]),
        "{color:red}_a_{color}b"
    );
}

#[test]
fn an_empty_quotation_counts_as_link_and_alt_text() {
    let empty_quote = || vec![Inline::Quoted(QuoteType::DoubleQuote, Vec::new())];
    let target = |url: &str| {
        Box::new(Target {
            url: url.into(),
            title: "".into(),
        })
    };
    assert_eq!(
        render(vec![para(vec![Inline::Link(
            Box::default(),
            empty_quote(),
            target("")
        )])]),
        "[\"\"|]"
    );
    assert_eq!(
        render(vec![para(vec![Inline::Image(
            Box::default(),
            empty_quote(),
            target("i")
        )])]),
        "!i|alt=“”!"
    );
}
