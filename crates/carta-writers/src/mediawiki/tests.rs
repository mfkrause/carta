use super::*;

fn attr(pairs: &[(&str, &str)]) -> Attr {
    Attr {
        attributes: pairs
            .iter()
            .map(|(key, value)| ((*key).into(), (*value).into()))
            .collect(),
        ..Attr::default()
    }
}

#[test]
fn image_size_converts_dimensions_to_pixels() {
    assert_eq!(
        image_size(&attr(&[("width", "1in"), ("height", "0.5in")])),
        Some("96x48px".to_owned())
    );
    assert_eq!(
        image_size(&attr(&[("width", "2in")])),
        Some("192px".to_owned())
    );
    assert_eq!(
        image_size(&attr(&[("height", "1in")])),
        Some("x96px".to_owned())
    );
    assert_eq!(
        image_size(&attr(&[("width", "120px")])),
        Some("120px".to_owned())
    );
    assert_eq!(image_size(&attr(&[("width", "50%")])), None);
    assert_eq!(image_size(&attr(&[])), None);
}

#[test]
fn plain_runs_on_into_the_next_block() {
    let plain = Block::Plain(Vec::new());
    let para = Block::Para(Vec::new());
    assert_eq!(separator(&plain, &para, false), "\n");
    assert_eq!(separator(&plain, &Block::HorizontalRule, false), "\n\n");
    assert_eq!(separator(&para, &plain, false), "\n\n");
}

#[test]
fn definition_lists_keep_html_context_through_containers() {
    let list = Block::BulletList(vec![
        vec![Block::Plain(vec![Inline::Str("alpha".into())])],
        vec![Block::Plain(vec![Inline::Str("beta".into())])],
    ]);
    for (content, expected) in [
        (
            list.clone(),
            "<ol start=\"2\">\n<li><dl>\n<dt>term</dt>\n<dd><ul>\n<li>alpha</li>\n<li>beta</li></ul></dd></dl></li></ol>",
        ),
        (
            Block::Div(Box::default(), vec![list]),
            "<ol start=\"2\">\n<li><dl>\n<dt>term</dt>\n<dd><div>\n<ul>\n<li>alpha</li>\n<li>beta</li></ul>\n\n</div></dd></dl></li></ol>",
        ),
    ] {
        let document = Document {
            blocks: vec![Block::OrderedList(
                ListAttributes {
                    start: 2,
                    style: ListNumberStyle::DefaultStyle,
                    delim: carta_ast::ListNumberDelim::DefaultDelim,
                },
                vec![vec![Block::DefinitionList(vec![(
                    vec![Inline::Str("term".into())],
                    vec![vec![content]],
                )])]],
            )],
            ..Document::default()
        };
        assert_eq!(
            MediawikiWriter
                .write(&document, &WriterOptions::default())
                .unwrap(),
            expected
        );
    }
}

fn render(blocks: Vec<Block>) -> String {
    let document = Document {
        blocks,
        ..Document::default()
    };
    MediawikiWriter
        .write(&document, &WriterOptions::default())
        .unwrap()
}

fn text(content: &str) -> Inline {
    Inline::Str(content.into())
}

#[test]
fn a_leading_rule_stands_off_from_its_container() {
    assert_eq!(
        render(vec![Block::BlockQuote(vec![Block::HorizontalRule])]),
        "<blockquote>\n\n-----\n</blockquote>"
    );
    assert_eq!(
        render(vec![Block::BulletList(vec![vec![Block::Div(
            Box::default(),
            vec![Block::HorizontalRule],
        )]])]),
        "<ul>\n<li><div>\n\n-----\n\n</div></li></ul>"
    );
    assert_eq!(
        render(vec![Block::Para(vec![
            text("a"),
            Inline::Note(vec![Block::HorizontalRule]),
        ])]),
        "a<ref>-----</ref>\n\n<references />"
    );
}

#[test]
fn a_blank_line_absorbs_the_newlines_around_text_blocks() {
    assert_eq!(
        render(vec![
            Block::Para(vec![text("a")]),
            Block::Para(vec![text("\nb")]),
            Block::Para(vec![text("c\n")]),
            Block::RawBlock(Format("mediawiki".into()), "\n\n".into()),
            Block::Para(vec![text("d")]),
        ]),
        "a\n\nb\n\nc\n\nd"
    );
}

#[test]
fn breaking_spaces_vanish_only_at_line_edges() {
    assert_eq!(
        render(vec![Block::LineBlock(vec![
            vec![text("a"), Inline::Space],
            vec![Inline::Space, text("b")],
        ])]),
        "a <br />\nb"
    );
    assert_eq!(
        render(vec![Block::Para(vec![
            text("x"),
            Inline::SmallCaps(vec![Inline::Space, text("a")]),
            text("y"),
        ])]),
        "x ay"
    );
    assert_eq!(
        render(vec![Block::Para(vec![Inline::Space, text(" ")])]),
        " "
    );
    let mut preserve = WriterOptions::default();
    preserve.wrap = WrapMode::Preserve;
    let quote = Document {
        blocks: vec![Block::BlockQuote(vec![Block::Para(vec![
            Inline::SoftBreak,
            Inline::Space,
            text("a"),
        ])])],
        ..Document::default()
    };
    assert_eq!(
        MediawikiWriter.write(&quote, &preserve).unwrap(),
        "<blockquote>\na\n</blockquote>"
    );
}

#[test]
fn a_wiki_link_drops_its_label_only_when_the_rendered_label_is_the_url() {
    let link = |label: Vec<Inline>, url: &str| {
        let target = Box::new(Target {
            url: url.into(),
            title: "".into(),
        });
        render(vec![Block::Para(vec![Inline::Link(
            Box::default(),
            label,
            target,
        )])])
    };
    assert_eq!(link(vec![text("a b")], "a b"), "[[a b]]");
    assert_eq!(link(vec![text("x\"y")], "x\"y"), "[[x\"y|x&quot;y]]");
    assert_eq!(
        link(
            vec![Inline::Quoted(
                carta_ast::QuoteType::DoubleQuote,
                Vec::new()
            )],
            ""
        ),
        "[[|“”]]"
    );
}

#[test]
fn spaces_opening_a_container_end_the_line_of_its_markup() {
    let blank_then = |next: Block| vec![Block::Plain(vec![Inline::Space]), next];
    let item = Block::BulletList(vec![blank_then(Block::Plain(vec![text("k")]))]);
    assert_eq!(render(vec![item]), "<ul>\n<li>\nk</li></ul>");
    let quote = Block::BlockQuote(blank_then(Block::Para(vec![text("b")])));
    assert_eq!(render(vec![quote]), "<blockquote>\nb\n</blockquote>");
    let top = blank_then(Block::Plain(vec![text("b")]));
    assert_eq!(render(top), "b");
}
