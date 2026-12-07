//! Engine unit tests: every construct, pipe, and whitespace rule, pinned to the documented behavior.

use std::collections::BTreeMap;

use super::Value;
use super::node::Template;

fn no_partials(_: &str) -> Option<String> {
    None
}

fn render(src: &str, ctx: &Value) -> String {
    Template::parse(src)
        .expect("template should parse")
        .render(ctx, &no_partials)
        .expect("template should render")
}

/// Render with an in-memory partial set, returning the render result so missing-partial errors can
/// be asserted.
fn try_render_with(
    src: &str,
    ctx: &Value,
    partials: &[(&str, &str)],
) -> Result<String, super::TemplateError> {
    let owned: Vec<(String, String)> = partials
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect();
    let resolve = |name: &str| {
        owned
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    };
    Template::parse(src)
        .expect("template should parse")
        .render(ctx, &resolve)
}

fn render_with(src: &str, ctx: &Value, partials: &[(&str, &str)]) -> String {
    try_render_with(src, ctx, partials).expect("template should render")
}

fn s(text: &str) -> Value {
    Value::Str(text.to_string())
}

fn map(entries: &[(&str, Value)]) -> Value {
    let mut m = BTreeMap::new();
    for (k, v) in entries {
        m.insert((*k).to_string(), v.clone());
    }
    Value::Map(m)
}

fn list(items: &[Value]) -> Value {
    Value::List(items.to_vec())
}

#[test]
fn literal_and_escaped_dollar() {
    assert_eq!(render("a $$ b", &map(&[])), "a $ b");
    assert_eq!(render("$$body$$", &map(&[])), "$body$");
}

#[test]
fn variable_present_and_absent() {
    let ctx = map(&[("x", s("hi"))]);
    assert_eq!(render("[$x$]", &ctx), "[hi]");
    assert_eq!(render("[$missing$]", &ctx), "[]");
}

#[test]
fn nested_field_walks_maps() {
    let ctx = map(&[("a", map(&[("b", s("deep"))]))]);
    assert_eq!(render("$a.b$", &ctx), "deep");
    assert_eq!(render("$a.missing$", &ctx), "");
    assert_eq!(render("$a.b.c$", &ctx), "");
}

#[test]
fn bool_renders_and_is_conditionally_falsy() {
    assert_eq!(render("$x$", &map(&[("x", Value::Bool(true))])), "true");
    assert_eq!(render("$x$", &map(&[("x", Value::Bool(false))])), "false");
    assert_eq!(
        render("$if(x)$Y$else$N$endif$", &map(&[("x", Value::Bool(false))])),
        "N"
    );
    assert_eq!(
        render("$if(x)$Y$else$N$endif$", &map(&[("x", Value::Bool(true))])),
        "Y"
    );
}

#[test]
fn truthiness_of_empty_values() {
    let cond = "$if(x)$Y$else$N$endif$";
    assert_eq!(render(cond, &map(&[])), "N");
    assert_eq!(render(cond, &map(&[("x", s(""))])), "N");
    assert_eq!(render(cond, &map(&[("x", list(&[]))])), "N");
    assert_eq!(render(cond, &map(&[("x", s("v"))])), "Y");
    assert_eq!(render(cond, &map(&[("x", list(&[s("v")]))])), "Y");
    assert_eq!(render(cond, &map(&[("x", map(&[]))])), "Y");
    assert_eq!(render(cond, &map(&[("x", map(&[("k", s("v"))]))])), "Y");
    assert_eq!(render(cond, &map(&[("x", list(&[s(""), s("")]))])), "N");
    assert_eq!(render(cond, &map(&[("x", list(&[list(&[])]))])), "N");
    assert_eq!(render(cond, &map(&[("x", list(&[s(""), s("v")]))])), "Y");
}

#[test]
fn map_stringifies_to_true() {
    let ctx = map(&[("author", map(&[("name", s("Z"))]))]);
    assert_eq!(render("$author$", &ctx), "true");
}

#[test]
fn elseif_chain() {
    let t = "$if(a)$A$elseif(b)$B$elseif(c)$C$else$none$endif$";
    assert_eq!(render(t, &map(&[("b", Value::Bool(true))])), "B");
    assert_eq!(render(t, &map(&[("c", Value::Bool(true))])), "C");
    assert_eq!(render(t, &map(&[])), "none");
    assert_eq!(render(t, &map(&[("a", s("x"))])), "A");
}

#[test]
fn for_loop_and_separator() {
    let ctx = map(&[("xs", list(&[s("a"), s("b"), s("c")]))]);
    assert_eq!(render("$for(xs)$$it$$sep$, $endfor$", &ctx), "a, b, c");
    assert_eq!(render("$for(xs)$$xs$$endfor$", &ctx), "abc");
}

#[test]
fn direct_list_interpolation_has_no_separator() {
    let ctx = map(&[("xs", list(&[s("a"), s("b")]))]);
    assert_eq!(render("$xs$", &ctx), "ab");
}

#[test]
fn variable_interpolates_twice_from_one_context() {
    let ctx = map(&[("body", s("content"))]);
    assert_eq!(render("<$body$>-<$body$>", &ctx), "<content>-<content>");
}

#[test]
fn for_scalar_is_single_element() {
    let ctx = map(&[("x", s("solo"))]);
    assert_eq!(render("$for(x)$[$it$]$endfor$", &ctx), "[solo]");
}

#[test]
fn for_over_borrowed_and_owned_lists_render_identically() {
    let ctx = map(&[("xs", list(&[s("a"), s("b"), s("c")]))]);
    let borrowed = render("$for(xs)$<$it$>$sep$,$endfor$", &ctx);
    let owned = render("$for(xs/nowrap)$<$it$>$sep$,$endfor$", &ctx);
    assert_eq!(borrowed, "<a>,<b>,<c>");
    assert_eq!(borrowed, owned);
}

#[test]
fn nested_for_descends_through_an_owned_outer_element() {
    let ctx = map(&[(
        "groups",
        list(&[map(&[("items", list(&[s("x"), s("y")]))])]),
    )]);
    assert_eq!(
        render(
            "$for(groups/nowrap)$$for(it.items)$<$it$>$endfor$$endfor$",
            &ctx
        ),
        "<x><y>"
    );
}

#[test]
fn bare_it_outside_a_loop_reads_the_root() {
    let ctx = map(&[("it", s("rootval"))]);
    assert_eq!(render("[$it$]", &ctx), "[rootval]");
    let ctx = map(&[("it", map(&[("tags", list(&[s("one"), s("two")]))]))]);
    assert_eq!(render("$for(it.tags)$<$it$>$endfor$", &ctx), "<one><two>");
}

#[test]
fn for_over_list_of_maps() {
    let ctx = map(&[(
        "people",
        list(&[
            map(&[("name", s("Ann")), ("email", s("ann@x"))]),
            map(&[("name", s("Bob")), ("email", s("bob@y"))]),
        ]),
    )]);
    assert_eq!(
        render("$for(people)$$it.name$ <$it.email$> $endfor$", &ctx),
        "Ann <ann@x> Bob <bob@y> "
    );
}

#[test]
fn nested_for_rebinds_it_to_inner() {
    let ctx = map(&[(
        "groups",
        list(&[
            map(&[("name", s("g1")), ("items", list(&[s("a"), s("b")]))]),
            map(&[("name", s("g2")), ("items", list(&[s("c")]))]),
        ]),
    )]);
    let t = "$for(groups)$[$it.name$:$for(it.items)$$it$,$endfor$]$endfor$";
    assert_eq!(render(t, &ctx), "[g1:a,b,][g2:c,]");
}

#[test]
fn for_pairs_is_key_sorted() {
    let ctx = map(&[("m", map(&[("z", s("1")), ("a", s("2")), ("m", s("3"))]))]);
    assert_eq!(
        render("$for(m/pairs)$$it.key$=$it.value$ $endfor$", &ctx),
        "a=2 m=3 z=1 "
    );
}

#[test]
fn pipes_string_case() {
    let ctx = map(&[("x", s("Hello World"))]);
    assert_eq!(render("$x/uppercase$", &ctx), "HELLO WORLD");
    assert_eq!(render("$x/lowercase$", &ctx), "hello world");
    assert_eq!(render("$x/uppercase/reverse$", &ctx), "DLROW OLLEH");
}

#[test]
fn lowercase_is_codepoint_by_codepoint() {
    // capital sigma lowercases to σ, never the word-final ς a whole-string mapping would pick
    let ctx = map(&[("x", s("ΟΔΟΣ"))]);
    assert_eq!(render("$x/lowercase$", &ctx), "οδοσ");
}

#[test]
fn string_pipes_leave_a_bool_untouched() {
    let t = map(&[("x", Value::Bool(true))]);
    assert_eq!(render("$x/uppercase$", &t), "true");
    assert_eq!(render("$x/lowercase$", &t), "true");
    assert_eq!(render("[$x/length$]", &t), "[0]");
}

#[test]
fn pipe_chain_applies_to_an_absent_value() {
    let ctx = map(&[("present", s("x"))]);
    assert_eq!(render("[$gone/length$]", &ctx), "[0]");
    assert_eq!(render("[$gone/uppercase$]", &ctx), "[]");
    assert_eq!(render("[$gone/uppercase/length$]", &ctx), "[0]");
    assert_eq!(render("[$gone$]", &ctx), "[]");
}

#[test]
fn pipes_length_and_list_ops() {
    let ctx = map(&[("xs", list(&[s("a"), s("b"), s("c")])), ("w", s("hello"))]);
    assert_eq!(render("$xs/length$", &ctx), "3");
    assert_eq!(render("$w/length$", &ctx), "5");
    assert_eq!(render("$xs/first$", &ctx), "a");
    assert_eq!(render("$xs/last$", &ctx), "c");
    assert_eq!(render("$xs/rest$", &ctx), "bc");
    assert_eq!(render("$xs/allbutlast$", &ctx), "ab");
    assert_eq!(render("$w/reverse$", &ctx), "olleh");
}

#[test]
fn list_selection_pipes_pass_strings_through() {
    let ctx = map(&[("w", s("hello"))]);
    assert_eq!(render("$w/first$", &ctx), "hello");
    assert_eq!(render("$w/last$", &ctx), "hello");
    assert_eq!(render("$w/rest$", &ctx), "hello");
    assert_eq!(render("$w/allbutlast$", &ctx), "hello");
    assert_eq!(render("[$e/first$]", &map(&[("e", list(&[]))])), "[]");
}

#[test]
fn alpha_is_single_letter_cyclic() {
    let a = |n: &str| render("$n/alpha$", &map(&[("n", s(n))]));
    assert_eq!(a("1"), "a");
    assert_eq!(a("3"), "c");
    assert_eq!(a("25"), "y");
    assert_eq!(a("26"), "`");
    assert_eq!(a("27"), "a");
    assert_eq!(a("0"), "`");
    assert_eq!(a("-1"), "-1");
    assert_eq!(a("abc"), "abc");
    assert_eq!(a(" 3 "), " 3 ");
    assert_eq!(a("+3"), "+3");
}

#[test]
fn roman_numbers_and_passthrough() {
    let r = |n: &str| render("$n/roman$", &map(&[("n", s(n))]));
    assert_eq!(r("1"), "i");
    assert_eq!(r("4"), "iv");
    assert_eq!(r("2024"), "mmxxiv");
    assert_eq!(r("3999"), "mmmcmxcix");
    assert_eq!(r("0"), "");
    assert_eq!(r("4000"), "4000");
    assert_eq!(r("999999999"), "999999999");
    assert_eq!(r("-1"), "-1");
    assert_eq!(r("abc"), "abc");
    assert_eq!(r(" 4 "), " 4 ");
    assert_eq!(r("+4"), "+4");
}

#[test]
fn pipes_chomp_and_nowrap() {
    assert_eq!(render("$x/chomp$", &map(&[("x", s("line\n\n"))])), "line");
    assert_eq!(render("$x/nowrap$", &map(&[("x", s("a b"))])), "a b");
}

#[test]
fn pipes_block_padding() {
    let ctx = map(&[("x", s("Hello World"))]);
    assert_eq!(
        render(r#"$x/left 20 "[" "]"$"#, &ctx),
        "[Hello World         ]"
    );
    assert_eq!(
        render(r#"$x/right 20 "[" "]"$"#, &ctx),
        "[         Hello World]"
    );
    assert_eq!(render(r#"$x/center 13 "[" "]"$"#, &ctx), "[ Hello World ]");
    assert_eq!(render("[$x/left 20$]", &ctx), "[Hello World]");
}

#[test]
fn partial_plain_and_mapped() {
    let ctx = map(&[
        ("who", s("World")),
        ("names", list(&[s("x"), s("y"), s("z")])),
    ]);
    assert_eq!(
        render_with("$greet()$", &ctx, &[("greet", "Hi $who$")]),
        "Hi World"
    );
    assert_eq!(
        render_with("$names:item()[, ]$", &ctx, &[("item", "($it$)")]),
        "(x), (y), (z)"
    );
}

#[test]
fn standalone_partial_absorbs_its_following_newline() {
    let p = &[("p", "PARTIAL\n")];
    assert_eq!(render_with("A\n$p()$\nB\n", &map(&[]), p), "A\nPARTIALB\n");
    assert_eq!(
        render_with("A\n  $p()$\nB\n", &map(&[]), p),
        "A\n  PARTIALB\n"
    );
    assert_eq!(
        render_with("A\n$p()$  \nB\n", &map(&[]), p),
        "A\nPARTIAL  \nB\n"
    );
    assert_eq!(render_with("XX$p()$\nB\n", &map(&[]), p), "XXPARTIAL\nB\n");
    assert_eq!(render_with("A $p()$ B\n", &map(&[]), p), "A PARTIAL B\n");
}

#[test]
fn missing_partial_is_an_error() {
    // an unresolvable partial aborts the render, so a typo never silently drops content
    let result = try_render_with("[$gone()$]", &map(&[]), &[]);
    assert!(result.is_err(), "expected an error, got {result:?}");
}

#[test]
fn comment_to_end_of_line() {
    assert_eq!(render("X\n$-- c\nY\n", &map(&[])), "X\nY\n");
    assert_eq!(render("X\n $-- c\nY\n", &map(&[])), "X\n \nY\n");
    assert_eq!(render("X $-- c\nY\n", &map(&[])), "X \nY\n");
}

#[test]
fn standalone_control_directive_consumes_its_line() {
    let t = "START\n$if(a)$\nLINE-A\n$endif$\nEND\n";
    assert_eq!(
        render(t, &map(&[("a", Value::Bool(true))])),
        "START\nLINE-A\nEND\n"
    );
    assert_eq!(render(t, &map(&[])), "START\nEND\n");
}

#[test]
fn indented_control_directive_keeps_its_indentation() {
    let ctx = map(&[("items", list(&[s("a")]))]);
    assert_eq!(
        render("X\n  $if(items)$\nIN\n  $endif$\nY\n", &ctx),
        "X\n  IN\n  Y\n"
    );
    assert_eq!(
        render("X\n  $if(items)$\n  $endif$\nY\n", &ctx),
        "X\n    Y\n"
    );
}

#[test]
fn non_standalone_control_keeps_line() {
    assert_eq!(
        render("$if(a)$X\n$endif$\n", &map(&[("a", Value::Bool(true))])),
        "X\n\n"
    );
    let ctx = map(&[("xs", list(&[s("a"), s("b"), s("c")]))]);
    let t = "$for(xs)$\n$if(it)$[$it$]$endif$\n$endfor$\n";
    assert_eq!(render(t, &ctx), "[a]\n[b]\n[c]\n");
}

#[test]
fn block_ness_is_decided_by_the_opening_directive() {
    let ctx = map(&[("xs", list(&[s("a"), s("b")]))]);
    assert_eq!(
        render("$for(xs)$- $it$\n$endfor$\nZ\n", &ctx),
        "- a\n- b\n\nZ\n"
    );
    assert_eq!(
        render("P$for(xs)$\n- $it$\n$endfor$\nZ\n", &ctx),
        "P- a\n- b\nZ\n"
    );
}

#[test]
fn for_body_literal_indent_repeats() {
    let ctx = map(&[("xs", list(&[s("a"), s("b"), s("c")]))]);
    let t = "$for(xs)$\n  - $it$\n$endfor$\n";
    assert_eq!(render(t, &ctx), "  - a\n  - b\n  - c\n");
}

#[test]
fn space_prefixed_variable_indents_continuations() {
    let ctx = map(&[("body", s("<p>p1</p>\n<p>p2</p>"))]);
    assert_eq!(
        render(
            "$if(a)$\n  $body$\n$endif$\n",
            &map_merge(&ctx, "a", Value::Bool(true))
        ),
        "  <p>p1</p>\n  <p>p2</p>\n"
    );
}

#[test]
fn marked_lines_claim_column_zero() {
    let body = format!("<pre>\n{0}verbatim\n  {0}</pre>\ntail", crate::FLUSH_LINE);
    let ctx = map(&[("body", s(&body))]);
    assert_eq!(
        render("  $body$\n", &ctx),
        "  <pre>\nverbatim\n</pre>\n  tail\n"
    );
}

#[test]
fn a_line_end_opening_a_marked_value_ends_only_a_line_holding_text() {
    let line_end = format!("\n{}", crate::FLUSH_LINE);
    let ctx = map(&[("end", s(&line_end)), ("next", s(&format!("{line_end}a")))]);
    assert_eq!(render("X$end$Y", &ctx), "X\nY");
    assert_eq!(render("$end$Y", &ctx), "Y");
    assert_eq!(render("X\n$next$", &ctx), "X\na");
    assert_eq!(render("X $next$", &ctx), "X \na");
}

#[test]
fn non_space_prefix_suppresses_indent() {
    let ctx = map(&[("body", s("<p>p1</p>\n<p>p2</p>"))]);
    assert_eq!(render("XY: $body$\n", &ctx), "XY: <p>p1</p>\n<p>p2</p>\n");
    assert_eq!(render("\t$body$\n", &ctx), "\t<p>p1</p>\n<p>p2</p>\n");
}

#[test]
fn output_is_verbatim_no_added_newline() {
    assert_eq!(render("no newline", &map(&[])), "no newline");
    assert_eq!(render("one newline\n", &map(&[])), "one newline\n");
}

#[test]
fn value_trailing_newline_absorbs_the_line_break_after_it() {
    let ctx = map(&[("body", s("first\n\nsecond\n\n"))]);
    assert_eq!(
        render("before\n$body$\nafter\n", &ctx),
        "before\nfirst\n\nsecond\n\nafter\n"
    );
    let inline = map(&[("title", s("Hello"))]);
    assert_eq!(render("a\n$title$\nb\n", &inline), "a\nHello\nb\n");
    assert_eq!(
        render("before\n$body$\n\n\nafter\n", &ctx),
        "before\nfirst\n\nsecond\n\nafter\n"
    );
}

#[test]
fn absorption_survives_pieces_that_add_nothing() {
    let ctx = map(&[("body", s("p\n\n")), ("empty", s(""))]);
    assert_eq!(render("$body$\n$empty$\n\nafter\n", &ctx), "p\n\nafter\n");
    assert_eq!(
        render("$body$\n$if(missing)$x$endif$\n\nafter\n", &ctx),
        "p\n\nafter\n"
    );
}

#[test]
fn an_indented_value_absorbs_only_one_newline() {
    let ctx = map(&[("body", s("p\n\nq\n\n"))]);
    assert_eq!(
        render(":\n  $body$\nafter\n", &ctx),
        ":\n  p\n\n  q\n\nafter\n"
    );
    assert_eq!(
        render(":\n  $body$\n$if(missing)$x$endif$\n\nafter\n", &ctx),
        ":\n  p\n\n  q\n\n\n\nafter\n"
    );
}

#[test]
fn newline_only_value_merges_with_the_newlines_before_it() {
    let ctx = map(&[("blank", s("\n\n"))]);
    assert_eq!(render("$blank$\nafter\n", &ctx), "after\n");
    assert_eq!(render("a\n\n$blank$\nb\n", &ctx), "a\n\nb\n");
    assert_eq!(render("a\n$blank$\nb\n", &ctx), "a\n\nb\n");
    assert_eq!(render("a$blank$b\n", &ctx), "a\n\nb\n");
}

fn blocks(text: &str, layout: crate::BodyOpening) -> Value {
    Value::Blocks {
        text: text.to_string(),
        layout,
    }
}

fn render_document(src: &str, body: &str, layout: crate::BodyOpening) -> String {
    Template::parse(src)
        .expect("template should parse")
        .render_document(&map(&[("body", blocks(body, layout))]), &no_partials)
        .expect("template should render")
}

#[test]
fn a_body_gap_takes_the_place_of_one_line_end_before_it() {
    let gap = || crate::BodyOpening {
        gap: true,
        ..crate::BodyOpening::default()
    };
    assert_eq!(render_document("\n\n$body$\n", "x\n\n", gap()), "\nx\n");
    assert_eq!(
        render_document("A\n$body$\nB\n", "x\n\n", gap()),
        "A\n\nx\n\nB\n"
    );
    assert_eq!(
        render_document("A\n\n\n$body$\nB\n", "\n\n", gap()),
        "A\n\nB\n"
    );
    assert_eq!(render_document("A\n\n$body$\n", "\n\n", gap()), "A\n");
}

#[test]
fn body_empty_lines_keep_their_blank_line_open() {
    let lines = |empty_lines| crate::BodyOpening {
        empty_lines,
        ..crate::BodyOpening::default()
    };
    assert_eq!(render_document("A\n\n$body$\n", "\n\n", lines(1)), "A\n\n");
    assert_eq!(render_document("A\n$body$", "\n\n", lines(1)), "A\n");
    assert_eq!(render_document("A\n$body$", "\n\n", lines(2)), "A\n\n");
    assert_eq!(
        render_document("A\n$body$\nB\n", "x\n\n", lines(1)),
        "A\n\nx\n\nB\n"
    );
    assert_eq!(
        render_document("\n\n$body$\nB\n", "\n\n", lines(2)),
        "\n\nB\n"
    );
}

#[test]
fn a_marked_body_line_shows_only_where_no_blank_line_is() {
    let marked = || crate::BodyOpening {
        marked_line: Some(">".to_owned()),
        ..crate::BodyOpening::default()
    };
    assert_eq!(
        render_document("A$body$\n", "> x\n\n", marked()),
        "A\n>\n> x\n"
    );
    assert_eq!(
        render_document("A\n\n$body$\n", "> x\n\n", marked()),
        "A\n\n> x\n"
    );
    assert_eq!(render_document("$body$\n", "> x\n\n", marked()), "> x\n");
}

#[test]
fn body_endings_meet_the_template_text_after_them() {
    use crate::BodyEnding;

    let ending = |ending, hard_lines| crate::BodyOpening {
        hard_lines,
        ending,
        ..crate::BodyOpening::default()
    };
    let line = || ending(BodyEnding::Line, 0);
    assert_eq!(
        render_document("$body$\n\nB\n", "x\n", line()),
        "x\n\n\nB\n"
    );
    assert_eq!(render_document("[$body$]\n", "x\n\n", line()), "[x\n\n]\n");
    let soft = || ending(BodyEnding::Soft, 0);
    assert_eq!(render_document("$body$\n$x$\n", "x\n\n\n", soft()), "x\n\n");
    assert_eq!(
        render_document("$body$\nB\n", "x\n\n\n", soft()),
        "x\n\nB\n"
    );
    let line_end = || ending(BodyEnding::Break, 0);
    assert_eq!(render_document("A$body$B\n", "\n\n", line_end()), "A\nB\n");
    assert_eq!(
        render_document("A\n\n$body$\n\nB\n", "\n\n", line_end()),
        "A\n\n\n\nB\n"
    );
    // An empty body leaves the line ends of the value before it absorbing the template's.
    let ctx = map(&[("x", s("x\n\n")), ("body", blocks("", line_end()))]);
    let rendered = Template::parse("$x$\n$body$\n")
        .expect("template should parse")
        .render_document(&ctx, &no_partials)
        .expect("template should render");
    assert_eq!(rendered, "x\n");
    let hard = |count| ending(BodyEnding::Blank, count);
    assert_eq!(render_document("$body$\n", "\n\n\n", hard(2)), "\n\n");
    assert_eq!(
        render_document("A$body$B\n", "\nx\n\n", hard(1)),
        "A\n\nx\n\nB\n"
    );
}

#[test]
fn blocks_keep_their_layout_under_any_name() {
    let line = || crate::BodyOpening {
        ending: crate::BodyEnding::Line,
        ..crate::BodyOpening::default()
    };
    let ctx = map(&[
        ("note", blocks("x\n", line())),
        ("notes", Value::List(vec![blocks("x\n", line()), s("")])),
    ]);
    let partials = [("p", "$note$\nB")];
    let expected = Ok("x\n\nB".to_owned());
    assert_eq!(try_render_with("$p()$", &ctx, &partials), expected);
    for source in [
        "$for(note)$$it$$endfor$\n\nB\n",
        "$note/uppercase$\n\nB\n",
        "$notes$\n\nB\n",
    ] {
        assert_eq!(render(source, &ctx).to_lowercase(), "x\n\n\nb\n");
    }
}

#[test]
fn a_list_of_blank_values_shows_one_blank_line() {
    let blank = || s("\n\n");
    let ctx = map(&[("x", Value::List(vec![blank(), blank()]))]);
    assert_eq!(render("A$x$B\n", &ctx), "A\n\nB\n");
}

fn map_merge(base: &Value, key: &str, value: Value) -> Value {
    let Value::Map(m) = base else {
        return base.clone();
    };
    let mut m = m.clone();
    m.insert(key.to_string(), value);
    Value::Map(m)
}

#[test]
fn parse_errors_are_reported() {
    assert!(Template::parse("$if(a)$ no end").is_err());
    assert!(Template::parse("$for(a)$ no end").is_err());
    assert!(Template::parse("$endif$").is_err());
    assert!(Template::parse("$x/boguspipe$").is_err());
    assert!(Template::parse("$unterminated").is_err());
}
