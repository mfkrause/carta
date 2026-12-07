//! Golden checks for the Presentation MathML backend. Each expected string is a fixed golden: the
//! exact `<math>` element tree the backend emits for one construct. The suite is fully offline:
//! every value is embedded here, so nothing is generated at test time.

mod atoms;
mod structures;

use super::to_mathml;

#[test]
fn construct_goldens() {
    for (source, display, expected) in atoms::GOLDENS.iter().chain(structures::GOLDENS) {
        assert_eq!(
            to_mathml(source, *display, false).as_deref(),
            *expected,
            "source: {source:?} (display: {display})"
        );
    }
}

#[test]
fn xml_special_characters_are_escaped() {
    let rendered = to_mathml("a<b", false, false).unwrap_or_default();
    assert!(rendered.contains("&lt;"));
    assert!(!rendered.contains("<mo><"));
}

#[test]
fn glyphless_characters_and_quote_marks_become_references() {
    let mut out = String::new();
    super::escape_text(
        "'\"\t\n\r\u{1}\u{a0}é\u{ad}\u{2028}\u{2061}\u{e000}\u{378}\u{1F600}",
        &mut out,
    );
    assert_eq!(
        out,
        "&#39;&quot;&#9;\n&#13;\u{a0}é&#173;&#8232;&#8289;&#57344;&#888;\u{1F600}"
    );
}

#[test]
fn text_collapses_only_gaps_opened_by_a_space_or_tab() {
    let rendered =
        to_mathml("\\text{a \n\t b\n\tc\u{a0}\u{b}\rd}", false, false).unwrap_or_default();
    assert!(rendered.contains(">a b\n c\u{a0}&#13;d</mtext>"));
}

#[test]
fn line_separator_is_an_identifier_not_a_space() {
    let rendered = to_mathml("x\u{2028}y", false, false).unwrap_or_default();
    assert!(rendered.contains("<mi>x</mi><mi>&#8232;</mi><mi>y</mi>"));
}

#[test]
fn function_application_tracks_scripts_and_following_atoms() {
    for (source, display, body) in [
        (
            r"\sin x",
            false,
            "<mrow><mrow><mi mathvariant=\"normal\">sin</mi><mo>&#8289;</mo></mrow><mi>x</mi></mrow>",
        ),
        (
            r"\sin^2",
            false,
            "<msup><mrow><mi mathvariant=\"normal\">sin</mi><mo>&#8289;</mo></mrow><mn>2</mn></msup>",
        ),
        (
            r"\lim_x",
            true,
            "<munder><mi mathvariant=\"normal\">lim</mi><mi>x</mi></munder>",
        ),
        (
            r"\sin\label{f}",
            false,
            "<mi mathvariant=\"normal\">sin</mi>",
        ),
        (
            r"\operatorname{foo} x",
            false,
            "<mrow><mrow><mi mathvariant=\"normal\">foo</mi><mo>&#8289;</mo></mrow><mi>x</mi></mrow>",
        ),
        (
            r"\operatorname*{foo}_x",
            true,
            "<munder><mi mathvariant=\"normal\">foo</mi><mi>x</mi></munder>",
        ),
    ] {
        let mode = if display { "block" } else { "inline" };
        assert_eq!(
            to_mathml(source, display, false),
            Some(format!(
                "<math xmlns=\"http://www.w3.org/1998/Math/MathML\" display=\"{mode}\">{body}</math>"
            )),
            "{source}",
        );
    }
}

#[test]
fn binary_symbols_use_their_surrounding_operands() {
    for (source, body) in [
        (r"\times x", "<mrow><mi>×</mi><mi>x</mi></mrow>"),
        (r"a\times x", "<mrow><mi>a</mi><mo>×</mo><mi>x</mi></mrow>"),
        (
            r"a\times=x",
            "<mrow><mi>a</mi><mi>×</mi><mo>=</mo><mi>x</mi></mrow>",
        ),
        ("++x", "<mrow><mi>+</mi><mo>+</mo><mi>x</mi></mrow>"),
        ("a≤b", "<mrow><mi>a</mi><mo>≤</mo><mi>b</mi></mrow>"),
    ] {
        assert_eq!(
            to_mathml(source, false, false),
            Some(format!(
                "<math xmlns=\"http://www.w3.org/1998/Math/MathML\" display=\"inline\">{body}</math>"
            )),
            "{source}",
        );
    }
}

#[test]
fn greek_letters_keep_explicit_font_choices() {
    for (source, glyph, variant) in [
        (r"\Gamma", "Γ", "normal"),
        (r"\mathit{\Gamma}", "𝛤", "italic"),
        (r"\mathcal{\Gamma}", "Γ", "script"),
        (r"\mathit{\mathrm{\Gamma}}", "Γ", "normal"),
        (r"\mathbf{\alpha}", "𝜶", "bold-italic"),
        (r"\mathit{\partial}", "𝜕", "italic"),
    ] {
        assert_eq!(
            to_mathml(source, false, false),
            Some(format!(
                "<math xmlns=\"http://www.w3.org/1998/Math/MathML\" display=\"inline\"><mi mathvariant=\"{variant}\">{glyph}</mi></math>"
            )),
            "{source}",
        );
    }
}

#[test]
fn deeply_nested_input_does_not_panic() {
    // a pathological brace nest is bounded by the depth limit: no stack overflow
    let source = format!("{}x{}", "{".repeat(400), "}".repeat(400));
    let _ = to_mathml(&source, false, false);
}

#[test]
fn modulo_keeps_grouped_scripts_inside_the_operator_row() {
    for command in ["bmod", "mod"] {
        let source = format!("s\\{command} {{p+q}}^3+t");
        let rendered = to_mathml(&source, false, false).expect("valid math");
        assert!(rendered.contains("<msup><mrow><mi>p</mi><mo>+</mo><mi>q</mi></mrow><mn>3</mn></msup></mrow><mo>+</mo><mi>t</mi>"));
    }
}
