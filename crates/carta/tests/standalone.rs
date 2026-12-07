//! Standalone-output integration tests: the context builder, metadata precedence, and target-aware
//! interpolation, driven through the public `convert_text` entry point. A single inline template is
//! rendered to two formats so the same metadata produces format-specific markup. Fully offline.

#![cfg(all(feature = "standalone", feature = "read-commonmark"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use carta::ast::MetaValue;
use carta::{ReaderOptions, WriterOptions, convert_text};

#[cfg(feature = "write-html")]
#[test]
fn mathml_standalone_needs_no_script_loader() {
    let mut options = WriterOptions::default();
    options.standalone = true;
    options.math_method = carta::MathMethod::Mathml;
    let output = convert_text(
        "markdown",
        "html",
        "$x$",
        &ReaderOptions::default(),
        &options,
    )
    .unwrap();
    assert!(output.contains("<math display=\"inline\""));
    assert!(!output.contains("<script"));

    options.template = Some(
        "$if(mathml)$MathML$endif$|$if(mathjax)$MathJax$endif$|$if(katex)$KaTeX$endif$|$body$"
            .into(),
    );
    let output = convert_text(
        "markdown",
        "html",
        "$x$",
        &ReaderOptions::default(),
        &options,
    )
    .unwrap();
    assert!(output.starts_with("MathML|||<p><math"));
}

/// Document with a mix of metadata kinds: an inline title (markup), a boolean, a list, and two keys
/// that also appear in higher precedence layers.
const INPUT: &str = "\
---
title: Hello *World*
flag: true
tags:
  - red
  - blue
mover: from-doc
over: from-doc
---
Body text.
";

/// A one-line template touching every context source: rendered metadata, the derived plain-text
/// page title, a conditional, a loop, the precedence-layered keys, and the body.
const TEMPLATE: &str = "T=$title$|PT=$pagetitle$|F=$if(flag)$yes$else$no$endif$|\
G=$for(tags)$$tags$$sep$,$endfor$|O=$over$|M=$mover$|VM=$vm$|D=$deflt$|B=$body$";

/// Build the standalone options shared by both targets: the inline template plus the three extra
/// metadata layers that exercise precedence.
///
/// - `over` lives in the document and in `-V`; the raw `-V` value wins (and stays unescaped).
/// - `mover` lives in the document and in `-M`; the `-M` value wins.
/// - `vm` lives in `-M` and `-V`; the `-V` value wins (`-V` is the very top).
/// - `deflt` lives only in the metadata-file defaults, below the document.
fn options() -> WriterOptions {
    let mut options = WriterOptions::default();
    options.standalone = true;
    options.template = Some(TEMPLATE.into());
    options.variables = vec![
        ("over".to_owned(), "from-V & raw".to_owned()),
        ("vm".to_owned(), "from-V-vm".to_owned()),
    ];
    options.metadata = BTreeMap::from([
        ("mover".to_owned(), MetaValue::MetaString("from-M".into())),
        ("vm".to_owned(), MetaValue::MetaString("from-M-vm".into())),
    ]);
    options.metadata_defaults = BTreeMap::from([(
        "deflt".to_owned(),
        MetaValue::MetaString("default-val".into()),
    )]);
    options
}

#[cfg(feature = "write-html")]
#[test]
fn standalone_html_context_and_precedence() {
    let output = convert_text(
        "markdown",
        "html",
        INPUT,
        &ReaderOptions::default(),
        &options(),
    )
    .unwrap();
    assert_eq!(
        output,
        "T=Hello <em>World</em>|PT=Hello World|F=yes|G=red,blue|\
O=from-V & raw|M=from-M|VM=from-V-vm|D=default-val|B=<p>Body text.</p>"
    );
}

#[cfg(feature = "write-latex")]
#[test]
fn standalone_latex_context_and_precedence() {
    let output = convert_text(
        "markdown",
        "latex",
        INPUT,
        &ReaderOptions::default(),
        &options(),
    )
    .unwrap();
    assert_eq!(
        output,
        "T=Hello \\emph{World}|PT=|F=yes|G=red,blue|\
O=from-V & raw|M=from-M|VM=from-V-vm|D=default-val|B=Body text."
    );
}

/// Block-shaped metadata whose rendered form spans paragraphs, for pinning the trailing-newline
/// difference between the context variable and its `meta-json` form.
const BLOCK_META_INPUT: &str = "\
---
abstract: |
  First para.

  Second para.
---
Body.
";

#[cfg(feature = "write-markdown")]
#[test]
fn meta_json_keeps_a_single_trailing_newline_for_line_oriented_writers() {
    let mut options = WriterOptions::default();
    options.standalone = true;
    options.template = Some("J=[$meta-json$]|A=[$abstract$]".into());
    let output = convert_text(
        "markdown",
        "markdown",
        BLOCK_META_INPUT,
        &ReaderOptions::default(),
        &options,
    )
    .unwrap();
    assert_eq!(
        output,
        "J=[{\"abstract\":\"First para.\\n\\nSecond para.\\n\"}]|A=[First para.\n\nSecond para.\n\n]"
    );
}

/// A document carrying the inputs the plain-text identity variables are built from: a title with
/// markup, an author list, and a date.
const IDENTITY_INPUT: &str = "\
---
title: A *Grand* Report
author:
  - Ada Lovelace
  - Alan Turing
date: 2026-06-20
---
Body.
";

/// Dumps every identity variable, with `author-meta` exercised both flat and as a loop so a list
/// value is distinguishable from a single joined string.
const IDENTITY_TEMPLATE: &str = "TM=[$title-meta$]|AM=[$author-meta$]|DM=[$date-meta$]|\
PT=[$pagetitle$]|AML=[$for(author-meta)$<$author-meta$>$sep$,$endfor$]";

fn identity_options() -> WriterOptions {
    let mut options = WriterOptions::default();
    options.standalone = true;
    options.template = Some(IDENTITY_TEMPLATE.into());
    options
}

#[cfg(feature = "write-html")]
#[test]
fn web_identity_variables_expose_pagetitle_date_and_author_list() {
    let output = convert_text(
        "markdown",
        "html",
        IDENTITY_INPUT,
        &ReaderOptions::default(),
        &identity_options(),
    )
    .unwrap();
    assert_eq!(
        output,
        "TM=[]|AM=[Ada LovelaceAlan Turing]|DM=[2026-06-20]|PT=[A Grand Report]|\
AML=[<Ada Lovelace>,<Alan Turing>]"
    );
}

#[cfg(feature = "write-latex")]
#[test]
fn pdf_identity_variables_expose_title_meta_and_joined_authors() {
    let output = convert_text(
        "markdown",
        "latex",
        IDENTITY_INPUT,
        &ReaderOptions::default(),
        &identity_options(),
    )
    .unwrap();
    assert_eq!(
        output,
        "TM=[A Grand Report]|AM=[Ada Lovelace; Alan Turing]|DM=[]|PT=[]|\
AML=[<Ada Lovelace; Alan Turing>]"
    );
}

#[cfg(feature = "write-plain")]
#[test]
fn plain_title_block_shows_author_and_date_without_a_title() {
    let mut options = WriterOptions::default();
    options.standalone = true;
    let output = convert_text(
        "markdown",
        "plain",
        "---\nauthor: Ada Lovelace\ndate: 2026-06-20\n---\n\nBody text.\n",
        &ReaderOptions::default(),
        &options,
    )
    .unwrap();
    assert_eq!(output, "Ada Lovelace\n2026-06-20\n\nBody text.\n");
}

/// A title mixing markup with a quotation: the identity variables strip the markup but keep the
/// quotation so the target's quote glyphs survive into a `<title>` or PDF property.
const QUOTED_TITLE_INPUT: &str = "\
---
title: An *emphatic* \"Report\"
---
Body.
";

#[cfg(feature = "write-html")]
#[test]
fn web_pagetitle_strips_markup_but_keeps_quote_glyphs() {
    let mut options = WriterOptions::default();
    options.standalone = true;
    options.template = Some("[$pagetitle$]".into());
    let output = convert_text(
        "markdown",
        "html",
        QUOTED_TITLE_INPUT,
        &ReaderOptions::default(),
        &options,
    )
    .unwrap();
    assert_eq!(output, "[An emphatic \u{201c}Report\u{201d}]");
}

#[cfg(feature = "write-latex")]
#[test]
fn pdf_title_meta_strips_markup_but_keeps_quote_glyphs() {
    let mut options = WriterOptions::default();
    options.standalone = true;
    options.template = Some("[$title-meta$]".into());
    let output = convert_text(
        "markdown",
        "latex",
        QUOTED_TITLE_INPUT,
        &ReaderOptions::default(),
        &options,
    )
    .unwrap();
    assert_eq!(output, "[An emphatic ``Report'']");
}

#[cfg(feature = "write-latex")]
#[test]
fn pdf_identity_variables_are_defined_even_without_metadata() {
    let mut options = WriterOptions::default();
    options.standalone = true;
    options.template = Some(
        "AML=[$for(author-meta)$<$author-meta$>$endfor$]|\
TML=[$for(title-meta)$<$title-meta$>$endfor$]"
            .into(),
    );
    let output = convert_text(
        "markdown",
        "latex",
        "Body only.\n",
        &ReaderOptions::default(),
        &options,
    )
    .unwrap();
    assert_eq!(output, "AML=[<>]|TML=[<>]");
}

/// A block-scalar title: its YAML value is a literal block, so the title parses to block metadata
/// rather than inline. A lone paragraph still has an inline form, so its soft line break folds into a
/// space and the text flows into a single-line metadata field.
const BLOCK_SCALAR_TITLE: &str = "\
---
title: |
  Multi-line
  Title Block
---
Body.
";

/// A block-scalar title spanning two paragraphs: several blocks have no single-paragraph inline form,
/// so any variable that requires inline text comes out empty.
const TWO_PARAGRAPH_TITLE: &str = "\
---
title: |
  First Para

  Second Para
---
Body.
";

#[cfg(feature = "write-html")]
#[test]
fn web_pagetitle_flattens_a_lone_paragraph_title() {
    let mut options = WriterOptions::default();
    options.standalone = true;
    options.template = Some("[$pagetitle$]".into());
    let output = convert_text(
        "markdown",
        "html",
        BLOCK_SCALAR_TITLE,
        &ReaderOptions::default(),
        &options,
    )
    .unwrap();
    assert_eq!(output, "[Multi-line Title Block]");
}

#[cfg(feature = "write-latex")]
#[test]
fn pdf_title_meta_flattens_a_lone_paragraph_title() {
    let mut options = WriterOptions::default();
    options.standalone = true;
    options.template = Some("[$title-meta$]".into());
    let output = convert_text(
        "markdown",
        "latex",
        BLOCK_SCALAR_TITLE,
        &ReaderOptions::default(),
        &options,
    )
    .unwrap();
    assert_eq!(output, "[Multi-line Title Block]");
}

#[cfg(feature = "write-latex")]
#[test]
fn pdf_title_meta_is_empty_for_a_multi_paragraph_title() {
    let mut options = WriterOptions::default();
    options.standalone = true;
    options.template = Some("[$title-meta$]".into());
    let output = convert_text(
        "markdown",
        "latex",
        TWO_PARAGRAPH_TITLE,
        &ReaderOptions::default(),
        &options,
    )
    .unwrap();
    assert_eq!(output, "[]");
}

#[cfg(feature = "write-man")]
#[test]
fn man_flattens_block_metadata_into_a_header_field() {
    let mut options = WriterOptions::default();
    options.standalone = true;
    options.template = Some("[$title$]".into());

    let single = convert_text(
        "markdown",
        "man",
        BLOCK_SCALAR_TITLE,
        &ReaderOptions::default(),
        &options,
    )
    .unwrap();
    assert_eq!(single, "[Multi\\-line Title Block]");

    let multi = convert_text(
        "markdown",
        "man",
        TWO_PARAGRAPH_TITLE,
        &ReaderOptions::default(),
        &options,
    )
    .unwrap();
    assert_eq!(multi, "[]");
}

#[cfg(feature = "write-rst")]
#[test]
fn rst_builds_a_title_block_from_a_block_scalar_title() {
    let mut options = WriterOptions::default();
    options.standalone = true;
    options.template = Some("[$titleblock$]".into());
    let output = convert_text(
        "markdown",
        "rst",
        BLOCK_SCALAR_TITLE,
        &ReaderOptions::default(),
        &options,
    )
    .unwrap();
    assert_eq!(
        output,
        "[======================\nMulti-line Title Block\n======================]"
    );
}

#[cfg(feature = "write-rst")]
#[test]
fn rst_defines_the_raw_latex_role_only_when_a_document_writes_it() {
    let mut options = WriterOptions::default();
    options.standalone = true;
    let render = |input: &str| {
        convert_text(
            "markdown",
            "rst",
            input,
            &ReaderOptions::default(),
            &options,
        )
        .unwrap()
    };
    assert_eq!(
        render("a `\\m`{=latex}"),
        ".. role:: raw-latex(raw)\n   :format: latex\n..\n\na :raw-latex:`\\m`\n"
    );
    assert_eq!(render("a `<b>`{=html}"), "a\n");
}

#[cfg(feature = "write-typst")]
#[test]
fn typst_default_template_keeps_structured_author_fields() {
    let mut options = WriterOptions::default();
    options.standalone = true;
    let output = convert_text(
        "markdown",
        "typst",
        "---\nauthor:\n  - name: Grace Hopper\n    affiliation: Navy\n    email: grace@example.test\ntitle: Hi\n---\n\nBody.\n",
        &ReaderOptions::default(),
        &options,
    )
    .unwrap();
    // A structured author must render its name rather than map truthiness.
    assert!(
        output.contains("name: [Grace Hopper], affiliation: [Navy], email: [grace\\@example.test]")
            && output.contains("author: authors.map(author => text-value(author.name))"),
        "structured author name should reach #set document: {output}"
    );
    assert!(
        output.contains("#author.name \\")
            && output.contains("#author.affiliation \\")
            && output.contains("#author.email"),
        "structured author should render in the title block: {output}"
    );
    assert!(
        !output.contains("[true]"),
        "a structured author must not collapse to a boolean: {output}"
    );
}

#[cfg(feature = "write-typst")]
#[test]
fn typst_default_template_defines_horizontal_rules() {
    let mut options = WriterOptions::default();
    options.standalone = true;
    let output = convert_text(
        "markdown",
        "typst",
        include_str!("../../../corpus/standalone/horizontal-rule.md"),
        &ReaderOptions::default(),
        &options,
    )
    .unwrap();
    assert!(output.contains("#let horizontalrule = align(center, line(length: 50%))"));
    assert!(output.contains("\n#horizontalrule\n"));
}

#[cfg(all(
    feature = "write-latex",
    feature = "write-beamer",
    feature = "read-html"
))]
#[test]
fn tex_default_templates_supply_body_commands() {
    let mut options = WriterOptions::default();
    options.standalone = true;
    for target in ["latex", "beamer"] {
        for (from, input, package) in [
            (
                "markdown",
                include_str!("../../../corpus/standalone/strikeout.md"),
                "soul",
            ),
            ("markdown", "[marked]{.mark}\n", "soul"),
            ("html", "<p><u>under</u></p>", "soul"),
            (
                "markdown",
                include_str!("../../../corpus/standalone/svg.md"),
                "svg",
            ),
            (
                "html",
                include_str!("../../../corpus/standalone/rowspan.html"),
                "multirow",
            ),
        ] {
            let output =
                convert_text(from, target, input, &ReaderOptions::default(), &options).unwrap();
            assert!(output.contains(&format!("\\usepackage{{{package}}}")));
        }
        let output = convert_text(
            "markdown",
            target,
            include_str!("../../../corpus/standalone/image.md"),
            &ReaderOptions::default(),
            &options,
        )
        .unwrap();
        let (preamble, body) = output.split_once("\\begin{document}").unwrap();
        let command = body
            .lines()
            .find(|line| line.contains("\\includegraphics["))
            .unwrap()
            .split('{')
            .next()
            .unwrap();
        assert!(preamble.contains(&format!("\\newcommand{{{command}}}[1]")));
        assert!(preamble.contains("\\usepackage{longtable,booktabs,array}"));
        assert!(preamble.contains("\\newcounter{none}"));
        for package in ["soul", "svg", "multirow"] {
            assert!(!preamble.contains(&format!("\\usepackage{{{package}}}")));
        }
    }
}

#[cfg(feature = "write-latex")]
#[test]
fn tex_packages_cover_metadata_and_template_variables() {
    let mut options = WriterOptions::default();
    options.standalone = true;
    options.variables = vec![("include-after".into(), "\\st{After}".into())];
    let output = convert_text(
        "markdown",
        "latex",
        "---\nauthor:\n  - name: '~~Deleted~~'\nabstract: '![](rectangle.svg)'\n---\n\nBody.",
        &ReaderOptions::default(),
        &options,
    )
    .unwrap();
    assert!(output.contains("\\usepackage{soul}"));
    assert!(output.contains("\\usepackage{svg}"));
    assert!(!output.contains("\\usepackage{multirow}"));
    assert!(output.contains("\\st{After}"));
}

#[cfg(feature = "write-docbook")]
#[test]
fn docbook_authors_use_name_elements() {
    use carta::ast::{Block, Inline};
    let inlines = vec![
        Inline::Str("Jane".into()),
        Inline::Space,
        Inline::Str("Doe".into()),
    ];
    for author in [
        MetaValue::MetaString("Jane Doe".into()),
        MetaValue::MetaInlines(inlines.clone()),
        MetaValue::MetaBlocks(vec![Block::Para(inlines)]),
    ] {
        let mut options = WriterOptions::default();
        options.standalone = true;
        options.metadata.insert("author".to_owned(), author);
        let output = convert_text(
            "markdown",
            "docbook",
            "Saved text.",
            &ReaderOptions::default(),
            &options,
        )
        .unwrap();
        assert!(output.contains("<personname>\n          <firstname>Jane</firstname>\n          <surname>Doe</surname>\n        </personname>"), "{output}");
        options.template = Some("$meta-json$".into());
        let output = convert_text(
            "markdown",
            "docbook",
            "Saved text.",
            &ReaderOptions::default(),
            &options,
        )
        .unwrap();
        let metadata: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert_eq!(
            metadata["author"],
            serde_json::json!([
                "<personname>\n  <firstname>Jane</firstname>\n  <surname>Doe</surname>\n</personname>"
            ])
        );
    }
}

#[cfg(feature = "write-docbook")]
#[test]
fn docbook_authors_keep_name_order_and_inline_markup() {
    use carta::ast::Inline;
    let mut options = WriterOptions::default();
    options.standalone = true;
    options.metadata.insert(
        "author".to_owned(),
        MetaValue::MetaList(vec![
            MetaValue::MetaString("Doe, Jane".into()),
            MetaValue::MetaInlines(vec![
                Inline::Str("Jane".into()),
                Inline::Space,
                Inline::Emph(vec![Inline::Str("Doe".into())]),
            ]),
            MetaValue::MetaInlines(vec![Inline::Code(Box::default(), "Jane Doe".into())]),
            MetaValue::MetaString("Jane & Doe".into()),
        ]),
    );
    let output = convert_text(
        "markdown",
        "docbook",
        "Saved text.",
        &ReaderOptions::default(),
        &options,
    )
    .unwrap();
    assert_eq!(output.matches("<personname>").count(), 4);
    assert!(output.contains("<firstname>Jane</firstname>"));
    assert!(output.contains("<surname>Doe</surname>"));
    assert!(output.contains("<firstname>Jane &amp;</firstname>"));
    assert!(!output.contains("&amp;amp;"));
    assert!(
        output.contains("<personname><phrase>Jane <emphasis>Doe</emphasis></phrase></personname>")
    );
    assert!(
        output.contains("<personname><phrase><literal>Jane Doe</literal></phrase></personname>")
    );
    options.template = Some("$author$".into());
    options
        .variables
        .push(("author".to_owned(), "Chosen name".to_owned()));
    assert_eq!(
        convert_text(
            "markdown",
            "docbook",
            "Saved text.",
            &ReaderOptions::default(),
            &options
        )
        .unwrap(),
        "Chosen name"
    );
}

#[cfg(feature = "write-docbook")]
#[test]
fn a_filled_value_wraps_for_the_place_its_template_seats_it() {
    let mut options = WriterOptions::default();
    options.standalone = true;
    let output = convert_text(
        "markdown",
        "docbook",
        "---\ntitle: A report whose title runs on far past the fill column so the writer must wrap the words of it\n---\n\nBody text that also runs long enough to wrap once the writer fills it to the column the template leaves for the body of the document.\n",
        &ReaderOptions::default(),
        &options,
    )
    .unwrap();
    // Body indentation reduces available width; title indentation affects only its first line.
    assert!(
        output.contains(
            "    <title>A report whose title runs on far past the fill column so the\nwriter must wrap the words of it</title>"
        ),
        "title should fill the slot the template seats it in: {output}"
    );
    assert!(
        output.contains(
            "    Body text that also runs long enough to wrap once the writer fills\n    it to the column the template leaves for the body of the document."
        ),
        "body should fill the width its indent leaves: {output}"
    );
}

#[cfg(feature = "write-djot")]
#[test]
fn an_empty_body_line_leaves_no_trailing_blank() {
    use carta::ast::{Block, Document, Inline};

    let render = |blocks: Vec<Block>, title: bool| {
        let mut options = WriterOptions::default();
        options.standalone = true;
        if title {
            options.metadata.insert(
                "title".into(),
                MetaValue::MetaInlines(vec![Inline::Str("T".into())]),
            );
        }
        let document = Document {
            blocks,
            ..Document::default()
        };
        match carta::render_document("djot", document, carta::MediaBag::default(), &options) {
            Ok(carta::Output::Text(text)) => text,
            other => panic!("expected text output, got {other:?}"),
        }
    };
    assert_eq!(render(vec![], false), "");
    assert_eq!(render(vec![], true), "# T\n\n");
    // Blocks rendering nothing still end the body with a blank line, which merges.
    assert_eq!(render(vec![Block::Para(vec![])], false), "");
    assert_eq!(render(vec![Block::Para(vec![])], true), "# T\n");
    let para = Block::Para(vec![Inline::Str("p".into())]);
    assert_eq!(render(vec![para], true), "# T\n\np\n");
}

#[cfg(feature = "write-djot")]
#[test]
fn djot_body_endings_and_blank_metadata_meet_the_template() {
    use carta::ast::{Attr, Block, Document, Format, Inline};

    let render = |blocks: Vec<Block>, metadata: Vec<(&str, MetaValue)>| {
        let mut options = WriterOptions::default();
        options.standalone = true;
        for (key, value) in metadata {
            options.metadata.insert(key.into(), value);
        }
        let document = Document {
            blocks,
            ..Document::default()
        };
        match carta::render_document("djot", document, carta::MediaBag::default(), &options) {
            Ok(carta::Output::Text(text)) => text,
            other => panic!("expected text output, got {other:?}"),
        }
    };
    let text = |value: &str| MetaValue::MetaString(value.into());
    let para = |value: &str| Block::Para(vec![Inline::Str(value.into())]);
    let empty_quote = || Block::BlockQuote(vec![Block::Plain(Vec::new())]);
    let noted = Block::Para(vec![Inline::Str("a".into()), Inline::Note(vec![para("n")])]);
    // Notes end the body with a line end of its own, which every template line end follows.
    assert_eq!(
        render(vec![noted], vec![("include-after", text(""))]),
        "a[^1]\n\n[^1]: n\n\n\n"
    );
    assert_eq!(
        render(
            vec![para("a"), empty_quote()],
            vec![("include-after", text("T"))]
        ),
        "a\n\nT\n"
    );
    let raw = |value: &str| Block::RawBlock(Format("djot".into()), value.into());
    assert_eq!(
        render(vec![raw("\n")], vec![("title", text("T"))]),
        "# T\n\n"
    );
    assert_eq!(
        render(vec![raw("\n\n")], vec![("title", text("T"))]),
        "# T\n\n\n"
    );
    let wrapper = Attr {
        attributes: vec![("wrapper".into(), "1".into())],
        ..Attr::default()
    };
    let hollow = || Block::Div(Box::new(wrapper.clone()), Vec::new());
    assert_eq!(
        render(vec![hollow()], vec![("title", text("T"))]),
        "# T\n\n"
    );
    assert_eq!(
        render(vec![hollow()], vec![("include-after", text("Z"))]),
        "\nZ\n"
    );
    // Block metadata rendering nothing stands for a blank line that merges with its neighbours.
    let blank = || MetaValue::MetaBlocks(vec![raw("")]);
    assert_eq!(
        render(vec![para("body")], vec![("header-includes", blank())]),
        "body\n"
    );
    let listed = MetaValue::MetaList(vec![
        blank(),
        MetaValue::MetaInlines(vec![Inline::Str("b".into())]),
    ]);
    assert_eq!(
        render(vec![para("body")], vec![("include-before", listed)]),
        "b\n\nbody\n"
    );
}

#[cfg(feature = "write-djot")]
#[test]
fn a_block_value_ending_in_notes_keeps_its_line_end_apart_from_the_template() {
    use carta::ast::{Block, Document, Inline};

    let render = |template: Option<&str>| {
        let mut options = WriterOptions::default();
        options.standalone = true;
        options.template = template.map(Into::into);
        let note = Inline::Note(vec![Block::Para(vec![Inline::Str("n".into())])]);
        let value = MetaValue::MetaBlocks(vec![Block::Para(vec![Inline::Str("h".into()), note])]);
        options.metadata.insert("include-before".into(), value);
        let document = Document {
            blocks: vec![Block::Para(vec![Inline::Str("body".into())])],
            ..Document::default()
        };
        match carta::render_document("djot", document, carta::MediaBag::default(), &options) {
            Ok(carta::Output::Text(text)) => text,
            other => panic!("expected text output, got {other:?}"),
        }
    };
    assert_eq!(render(None), "h[^1]\n\n[^1]: n\n\n\nbody\n");
    assert_eq!(render(Some("[$include-before$]")), "[h[^1]\n\n[^1]: n\n]");
}

#[cfg(feature = "write-djot")]
#[test]
fn djot_block_metadata_meets_the_text_its_slot_follows() {
    use carta::ast::{Block, Document, Inline};

    let render = |key: &str, blocks: Vec<Block>| {
        let mut options = WriterOptions::default();
        options.standalone = true;
        options
            .metadata
            .insert(key.into(), MetaValue::MetaBlocks(blocks));
        let document = Document {
            blocks: vec![Block::Para(vec![Inline::Str("b".into())])],
            ..Document::default()
        };
        match carta::render_document("djot", document, carta::MediaBag::default(), &options) {
            Ok(carta::Output::Text(text)) => text,
            other => panic!("expected text output, got {other:?}"),
        }
    };
    // No blocks end the line only when text comes before them.
    assert_eq!(render("title", vec![]), "# \n\n\nb\n");
    assert_eq!(render("date", vec![]), "\n\nb\n");
    let quote = Block::BlockQuote(vec![Block::Para(vec![Inline::Str("q".into())])]);
    assert_eq!(render("title", vec![quote.clone()]), "# q\n\nb\n");
    assert_eq!(render("date", vec![quote]), "> q\n\nb\n");
}
