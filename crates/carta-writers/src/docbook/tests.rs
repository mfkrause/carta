use super::*;
use carta_core::TopLevelDivision;

fn render(blocks: Vec<Block>, options: &WriterOptions) -> String {
    let document = Document {
        blocks,
        ..Document::default()
    };
    DocbookWriter.write(&document, options).unwrap()
}

fn s(text: &str) -> Inline {
    Inline::Str(text.into())
}

#[test]
fn preserve_lays_soft_breaks_out_unwrapped() {
    let blocks = vec![Block::DefinitionList(vec![(
        vec![s("s"), Inline::SoftBreak, s("x")],
        vec![vec![Block::Para(vec![s("d"), Inline::SoftBreak, s("e")])]],
    )])];
    let mut preserve = WriterOptions::default();
    preserve.wrap = WrapMode::Preserve;
    let mut none = WriterOptions::default();
    none.wrap = WrapMode::None;
    let output = render(blocks.clone(), &preserve);
    assert!(output.contains("      s x\n"), "{output}");
    assert!(output.contains("        d e\n"), "{output}");
    assert_eq!(output, render(blocks, &none));
}

/// The opening tag of a section division at `level` held in a quote.
fn quoted_section(level: i64, division: TopLevelDivision) -> String {
    let section = Attr {
        id: "a".into(),
        classes: vec!["section".into()],
        attributes: Vec::new(),
    };
    let heading = Block::Header(level, Box::default(), vec![s("a")]);
    let blocks = vec![Block::BlockQuote(vec![Block::Div(
        Box::new(section),
        vec![heading],
    )])];
    let mut options = WriterOptions::default();
    options.top_level_division = division;
    let output = render(blocks, &options);
    output.lines().nth(1).unwrap().trim().to_owned()
}

#[test]
fn contained_sections_count_levels_from_one() {
    use TopLevelDivision::{Chapter, Default, Part};
    let cases = [
        (1, Default, "section", true),
        (5, Default, "section", false),
        (6, Default, "simplesect", false),
        (0, Default, "chapter", false),
        (-1, Default, "part", false),
        (1, Chapter, "section", false),
        (0, Chapter, "chapter", true),
        (-1, Part, "part", true),
    ];
    for (level, division, name, namespaced) in cases {
        let namespaces = if namespaced { NAMESPACES } else { "" };
        let expected = format!("<{name}{namespaces} xml:id=\"a\">");
        assert_eq!(quoted_section(level, division), expected, "level {level}");
    }
}
