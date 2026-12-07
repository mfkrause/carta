//! Render slide sections as LaTeX presentation frames without a preamble or trailing newline.

use std::sync::LazyLock;

use carta_ast::{Attr, Block, Document, Inline};
use carta_core::{MetaVarStyle, Result, TocStyle, Writer, WriterOptions};

use crate::latex::{
    Context, Dialect, anchor, render_blocks, render_heading, render_slide_body, render_titled_open,
};
use crate::slides::{FrameTitle, Slide, segment, slide_level};

/// Renders a document to a slide-deck fragment.
#[derive(Debug, Default, Clone, Copy)]
pub struct BeamerWriter;

impl Writer for BeamerWriter {
    fn render_document(&self, document: &Document, options: &WriterOptions) -> Result<String> {
        if document.blocks.is_empty() {
            return Ok("\\begin{frame}\n\\end{frame}".to_owned());
        }
        let blocks = carta_core::sections::merge_heading_divs(&document.blocks);
        let level = slide_level(&blocks);
        let width = options.columns.unwrap_or(crate::common::FILL_COLUMN);
        let context = Context::new(options, Dialect::slide(level))
            .with_division(options.top_level_division, false);
        let units: Vec<String> = segment(&blocks, level)
            .iter()
            .map(|slide| render_slide(slide, width, context))
            .collect();
        Ok(units.join("\n\n"))
    }

    fn default_template(&self) -> Option<&'static str> {
        static TEMPLATE: LazyLock<String> = LazyLock::new(|| {
            crate::latex::with_image_bounds(include_str!("templates/default.beamer"))
        });
        Some(&TEMPLATE)
    }

    fn meta_var_style(&self) -> MetaVarStyle {
        MetaVarStyle::Pdf
    }

    fn toc_style(&self) -> TocStyle {
        TocStyle::Native
    }

    fn numbers_sections_natively(&self) -> bool {
        true
    }

    fn render_meta_inlines(&self, inlines: &[Inline], options: &WriterOptions) -> Result<String> {
        render_metadata(vec![Block::Plain(inlines.to_vec())], options)
    }

    fn render_meta_blocks(&self, blocks: &[Block], options: &WriterOptions) -> Result<String> {
        render_metadata(blocks.to_vec(), options)
    }
}

fn render_metadata(blocks: Vec<Block>, options: &WriterOptions) -> Result<String> {
    let document = Document {
        blocks,
        ..Document::default()
    };
    carta_core::budget::scope(&document, || {
        Ok(render_blocks(
            &document.blocks,
            options.columns.unwrap_or(crate::common::FILL_COLUMN),
            Context::new(options, Dialect::slide(crate::slides::MAX_LEVEL)),
        )
        .trim_end_matches('\n')
        .to_owned())
    })
}

/// The frame classes recognized as presentation options, in the order they are emitted within a
/// frame's `[…]`. A class not in this set is dropped; `fragile` is added on its own when the frame
/// holds code.
const FRAME_CLASSES: &[&str] = &[
    "allowdisplaybreaks",
    "allowframebreaks",
    "b",
    "c",
    "containsverbatim",
    "environment",
    "fragile",
    "label",
    "noframenumbering",
    "plain",
    "s",
    "shrink",
    "squeeze",
    "standout",
    "t",
];

/// Render one slide unit. A section's own blocks follow its heading as a frame under the section's
/// title; a slide-holding division contributes only an anchor for its identifier before its slides.
fn render_slide(slide: &Slide, width: usize, context: Context<'_>) -> String {
    match slide {
        Slide::Section {
            level,
            attr,
            section,
            title,
            body,
        } => {
            let heading_attr = Attr {
                id: section.id.clone(),
                ..(*attr).clone()
            };
            let heading = render_heading(*level, &heading_attr, title, width, context);
            if body.is_empty() {
                return heading;
            }
            // the heading already carries the anchor
            let frame_section = Attr {
                id: carta_ast::Text::default(),
                ..(*section).clone()
            };
            let frame_title = FrameTitle {
                attr,
                section: &frame_section,
                inlines: title,
            };
            let frame = render_frame(Some(&frame_title), body, width, context);
            format!("{heading}\n\n{frame}")
        }
        Slide::Frame { title, body } => render_frame(title.as_ref(), body, width, context),
        Slide::Division { attr, slides, .. } => {
            let units: Vec<String> = carta_core::with_stack(|| {
                slides
                    .iter()
                    .map(|slide| render_slide(slide, width, context))
                    .collect()
            });
            let units = units.join("\n\n");
            if attr.id.is_empty() {
                units
            } else {
                format!("{}\n{units}", anchor(&attr.id))
            }
        }
    }
}

/// Render one frame: the `\begin{frame}` line with options and title, an anchor for the title's
/// identifier, the body with its headings as block environments, and `\end{frame}`.
fn render_frame(
    title: Option<&FrameTitle>,
    body: &[Block],
    width: usize,
    context: Context<'_>,
) -> String {
    let fragile = contains_code(body);
    let options = frame_options(title, fragile);
    let mut lines = Vec::new();
    match title {
        Some(title) => {
            lines.push(render_titled_open(
                &format!("\\begin{{frame}}{options}{{"),
                title.inlines,
                width,
                context,
            ));
            if !title.section.id.is_empty() {
                lines.push(anchor(&title.section.id));
            }
        }
        None => lines.push(format!("\\begin{{frame}}{options}")),
    }
    let run = render_slide_body(body, width, context);
    let blank_after = run.blank_after;
    let rendered = run.into_text();
    let rendered = rendered.trim_end_matches('\n');
    if !rendered.is_empty() {
        lines.push(rendered.to_owned());
        if blank_after {
            lines.push(String::new());
        }
    }
    lines.push("\\end{frame}".to_owned());
    lines.join("\n")
}

/// The bracketed option list for a frame: the title's recognized classes (preserving their order),
/// a `label=` from the title's attributes, and `fragile` when the frame holds code. Empty when
/// there are no options.
fn frame_options(title: Option<&FrameTitle>, fragile: bool) -> String {
    let mut options: Vec<String> = Vec::new();
    if let Some(title) = title {
        for class in &title.section.classes {
            if FRAME_CLASSES.contains(&class.as_str()) {
                options.push(class.to_string());
            }
        }
        if let Some((_, value)) = title
            .section
            .attributes
            .iter()
            .find(|(key, _)| key == "label")
        {
            options.push(format!("label={value}"));
        }
    }
    if fragile && !options.iter().any(|option| option == "fragile") {
        options.push("fragile".to_owned());
    }
    if options.is_empty() {
        String::new()
    } else {
        format!("[{}]", options.join(","))
    }
}

/// Whether a block run holds any code, marking its frame fragile. Code may be a code block or an
/// inline code span, nested arbitrarily deep within other blocks.
fn contains_code(blocks: &[Block]) -> bool {
    blocks.iter().any(block_contains_code)
}

fn block_contains_code(block: &Block) -> bool {
    match block {
        Block::CodeBlock(_, _) => true,
        Block::Plain(inlines) | Block::Para(inlines) | Block::Header(_, _, inlines) => {
            inlines.iter().any(inline_contains_code)
        }
        Block::LineBlock(lines) => lines
            .iter()
            .any(|line| line.iter().any(inline_contains_code)),
        Block::BlockQuote(blocks) | Block::Div(_, blocks) | Block::Figure(_, _, blocks) => {
            contains_code(blocks)
        }
        Block::BulletList(items) | Block::OrderedList(_, items) => {
            items.iter().any(|item| contains_code(item))
        }
        Block::DefinitionList(items) => items.iter().any(|(term, definitions)| {
            term.iter().any(inline_contains_code)
                || definitions.iter().any(|blocks| contains_code(blocks))
        }),
        Block::Table(table) => table_contains_code(table),
        Block::RawBlock(_, _) | Block::HorizontalRule => false,
    }
}

fn inline_contains_code(inline: &Inline) -> bool {
    match inline {
        Inline::Code(_, _) => true,
        Inline::Emph(inlines)
        | Inline::Underline(inlines)
        | Inline::Strong(inlines)
        | Inline::Strikeout(inlines)
        | Inline::Superscript(inlines)
        | Inline::Subscript(inlines)
        | Inline::SmallCaps(inlines)
        | Inline::Quoted(_, inlines)
        | Inline::Cite(_, inlines)
        | Inline::Link(_, inlines, _)
        | Inline::Image(_, inlines, _)
        | Inline::Span(_, inlines) => inlines.iter().any(inline_contains_code),
        Inline::Note(blocks) => contains_code(blocks),
        Inline::Str(_)
        | Inline::Space
        | Inline::SoftBreak
        | Inline::LineBreak
        | Inline::Math(_, _)
        | Inline::RawInline(_, _) => false,
    }
}

fn table_contains_code(table: &carta_ast::Table) -> bool {
    let body_rows = table
        .bodies
        .iter()
        .flat_map(|body| body.head.iter().chain(body.body.iter()));
    let rows = table
        .head
        .rows
        .iter()
        .chain(body_rows)
        .chain(table.foot.rows.iter());
    let cell_code = rows
        .flat_map(|row| row.cells.iter())
        .any(|cell| contains_code(&cell.content));
    let caption_code = contains_code(&table.caption.long)
        || table
            .caption
            .short
            .iter()
            .flatten()
            .any(inline_contains_code);
    cell_code || caption_code
}

#[cfg(test)]
mod tests {
    use super::*;
    use carta_ast::{Attr, Target};
    use carta_core::TopLevelDivision;
    use carta_core::WrapMode;

    fn render(blocks: Vec<Block>) -> String {
        BeamerWriter
            .write(
                &Document {
                    blocks,
                    ..Document::default()
                },
                &WriterOptions::default(),
            )
            .unwrap()
    }

    fn para(text: &str) -> Block {
        Block::Para(vec![Inline::Str(text.to_owned().into())])
    }

    #[test]
    fn requested_columns_wrap_slide_text() {
        let source = "alpha beta gamma delta epsilon zeta eta theta";
        let words = source
            .split_whitespace()
            .flat_map(|word| [Inline::Str(word.into()), Inline::Space])
            .collect();
        let document = Document {
            blocks: vec![Block::Para(words)],
            ..Document::default()
        };
        let mut options = WriterOptions::default();
        options.columns = Some(20);
        for (wrap, body) in [
            (
                WrapMode::Auto,
                "alpha beta gamma\ndelta epsilon zeta\neta theta",
            ),
            (WrapMode::None, source),
        ] {
            options.wrap = wrap;
            assert_eq!(
                BeamerWriter.write(&document, &options).unwrap(),
                format!("\\begin{{frame}}\n{body}\n\\end{{frame}}")
            );
        }
    }

    #[test]
    fn internal_links_use_slide_commands_in_body_titles_and_metadata() {
        let link = Inline::Link(
            Box::default(),
            vec![Inline::Str("go".into())],
            Box::new(Target {
                url: "#target".into(),
                title: "".into(),
            }),
        );
        let heading = |level, id: &str| {
            Block::Header(
                level,
                Box::new(Attr {
                    id: id.into(),
                    ..Attr::default()
                }),
                vec![link.clone()],
            )
        };
        assert_eq!(
            render(vec![
                heading(1, "section"),
                heading(2, "target"),
                Block::Para(vec![link.clone()])
            ]),
            "\\section{\\texorpdfstring{\\hyperlink{target}{go}}{go}}\\label{section}\n\n\\begin{frame}{\\hyperlink{target}{go}}\n\\protect\\phantomsection\\label{target}\n\\hyperlink{target}{go}\n\\end{frame}"
        );
        let options = WriterOptions::default();
        assert_eq!(
            BeamerWriter
                .render_meta_inlines(std::slice::from_ref(&link), &options)
                .unwrap(),
            "\\hyperlink{target}{go}"
        );
        assert_eq!(
            BeamerWriter
                .render_meta_blocks(&[Block::Para(vec![link])], &options)
                .unwrap(),
            "\\hyperlink{target}{go}"
        );
    }

    fn header(level: i64, id: &str, title: &str) -> Block {
        Block::Header(
            level,
            Box::new(Attr {
                id: id.to_owned().into(),
                ..Attr::default()
            }),
            vec![Inline::Str(title.to_owned().into())],
        )
    }

    #[test]
    fn bare_content_is_a_titleless_frame() {
        assert_eq!(render(vec![para("x")]), "\\begin{frame}\nx\n\\end{frame}");
    }

    #[test]
    fn extreme_header_level_does_not_overflow() {
        let out = render(vec![
            header(1, "", "Frame"),
            header(i64::MAX, "id", "Deep"),
            para("body"),
        ]);
        assert!(out.contains("\\begin{block}{Deep}"));
    }

    #[test]
    fn horizontal_rule_splits_frames() {
        let out = render(vec![para("a"), Block::HorizontalRule, para("b")]);
        assert_eq!(
            out,
            "\\begin{frame}\na\n\\end{frame}\n\n\\begin{frame}\nb\n\\end{frame}"
        );
    }

    #[test]
    fn slide_level_header_titles_a_frame() {
        let out = render(vec![header(6, "six", "T"), para("y")]);
        assert!(out.starts_with("\\begin{frame}{T}\n\\protect\\phantomsection\\label{six}\ny"));
    }

    #[test]
    fn shallow_header_is_a_section() {
        let out = render(vec![header(1, "a", "A"), header(2, "b", "B"), para("y")]);
        assert!(out.contains("\\section{A}\\label{a}"));
        assert!(out.contains("\\begin{frame}{B}"));
    }

    #[test]
    fn larger_divisions_open_parts_above_sections() {
        let blocks = vec![
            header(1, "a", "A"),
            header(2, "b", "B"),
            header(3, "c", "C"),
            para("y"),
        ];
        for division in [TopLevelDivision::Chapter, TopLevelDivision::Part] {
            let mut options = WriterOptions::default();
            options.top_level_division = division;
            let document = Document {
                blocks: blocks.clone(),
                ..Document::default()
            };
            let out = BeamerWriter.write(&document, &options).unwrap();
            assert!(
                out.starts_with("\\part{A}\\label{a}\n\n\\section{B}\\label{b}"),
                "{out}"
            );
        }
    }

    #[test]
    fn code_block_marks_frame_fragile() {
        let out = render(vec![Block::CodeBlock(
            Box::default(),
            "x\n".to_owned().into(),
        )]);
        assert!(out.starts_with("\\begin{frame}[fragile]"));
    }

    #[test]
    fn inline_code_marks_frame_fragile() {
        let out = render(vec![Block::Para(vec![Inline::Code(
            Box::default(),
            "x".to_owned().into(),
        )])]);
        assert!(out.starts_with("\\begin{frame}[fragile]"));
    }

    #[test]
    fn deep_header_becomes_block_environment() {
        let out = render(vec![
            header(1, "a", "A"),
            para("x"),
            header(2, "b", "B"),
            para("y"),
        ]);
        assert!(out.contains("\\begin{block}{B}"));
        assert!(out.contains("\\end{block}"));
    }

    #[test]
    fn block_environments_nest_by_heading_level() {
        let out = render(vec![
            header(1, "", "Frame"),
            para("a"),
            header(3, "", "Three"),
            para("b"),
            header(2, "", "Two"),
            Block::Div(Box::default(), vec![header(4, "", "Four"), para("c")]),
        ]);
        assert_eq!(
            out,
            "\\begin{frame}{Frame}\na\n\n\\begin{block}{Three}\nb\n\\end{block}\n\n\\begin{block}{Two}\n\\begin{block}{Four}\nc\n\\end{block}\n\\end{block}\n\\end{frame}"
        );
    }

    #[test]
    fn table_footnotes_follow_the_table_and_count_from_the_first_mark() {
        use carta_ast::{Alignment, Cell, ColSpec, ColWidth, Row, Table, TableBody};
        let cell = |text: &str| Cell {
            attr: Attr::default(),
            align: Alignment::AlignDefault,
            row_span: 1,
            col_span: 1,
            content: vec![Block::Plain(vec![
                Inline::Str(text.into()),
                Inline::Note(vec![para(&format!("note {text}"))]),
            ])],
        };
        let column = || ColSpec {
            align: Alignment::AlignDefault,
            width: ColWidth::ColWidthDefault,
        };
        let out = render(vec![Block::Table(Box::new(Table {
            col_specs: vec![column(), column()],
            bodies: vec![TableBody {
                body: vec![Row {
                    cells: vec![cell("a"), cell("b")],
                    ..Row::default()
                }],
                ..TableBody::default()
            }],
            ..Table::default()
        }))]);
        assert!(out.contains("a\\footnotemark{} & b\\footnotemark{} \\\\"));
        assert!(out.contains(
            "\\end{longtable}\n\\addtocounter{footnote}{-1}\n\\footnotetext{note a}\n\\addtocounter{footnote}{1}\n\\footnotetext{note b}\n}"
        ));
    }

    #[test]
    fn recognized_class_becomes_frame_option() {
        let mut attr = Attr {
            id: "six".to_owned().into(),
            ..Attr::default()
        };
        attr.classes = vec![
            "allowframebreaks".to_owned().into(),
            "unknown".to_owned().into(),
        ];
        let out = render(vec![
            Block::Header(6, Box::new(attr), vec![Inline::Str("T".to_owned().into())]),
            para("y"),
        ]);
        assert!(out.starts_with("\\begin{frame}[allowframebreaks]{T}"));
    }

    #[test]
    fn empty_document_is_an_empty_frame() {
        assert_eq!(render(vec![]), "\\begin{frame}\n\\end{frame}");
    }

    fn div(classes: &[&str], blocks: Vec<Block>) -> Block {
        Block::Div(
            Box::new(Attr {
                classes: classes.iter().map(|class| (*class).into()).collect(),
                ..Attr::default()
            }),
            blocks,
        )
    }

    fn bullet(items: Vec<&str>) -> Block {
        Block::BulletList(items.into_iter().map(|item| vec![para(item)]).collect())
    }

    fn section(id: &str, level: i64, body: Vec<Block>) -> Block {
        let mut blocks = vec![header(level, "", id)];
        blocks.extend(body);
        Block::Div(
            Box::new(Attr {
                id: id.into(),
                classes: vec!["section".into()],
                ..Attr::default()
            }),
            blocks,
        )
    }

    #[test]
    fn nested_sections_never_open_a_frame() {
        // Above the slide level a nested section keeps its sectioning command.
        let item = Block::BulletList(vec![vec![section("h", 1, Vec::new())]]);
        assert_eq!(
            render(vec![item]),
            "\\begin{frame}\n\\begin{itemize}\n\\item\n  \\section{h}\\label{h}\n\\end{itemize}\n\\end{frame}"
        );
        // At the slide level it becomes a block, labeled inside.
        let quoted = Block::BlockQuote(vec![section("b", 1, vec![para("y")])]);
        let out = render(vec![section("a", 1, vec![para("x"), quoted])]);
        assert!(out.contains(
            "\\begin{quote}\n\\begin{block}{b}\n\\protect\\phantomsection\\label{b}\ny\n\\end{block}\n\\end{quote}"
        ));
        assert_eq!(out.matches("\\begin{frame}").count(), 1);
    }

    #[test]
    fn incremental_div_adds_overlay_to_list() {
        let out = render(vec![div(&["incremental"], vec![bullet(vec!["a", "b"])])]);
        assert!(out.contains("\\begin{itemize}[<+->]"));
    }

    #[test]
    fn nonincremental_div_keeps_plain_list() {
        let out = render(vec![div(&["nonincremental"], vec![bullet(vec!["a", "b"])])]);
        assert!(out.contains("\\begin{itemize}"));
        assert!(!out.contains("[<+->]"));
    }

    #[test]
    fn columns_div_emits_columns_environment() {
        let column = div(&["column"], vec![para("left")]);
        let out = render(vec![div(&["columns"], vec![column])]);
        assert!(out.contains("\\begin{columns}"));
        assert!(out.contains("\\begin{column}"));
        assert!(out.contains("\\end{column}"));
        assert!(out.contains("\\end{columns}"));
    }

    #[test]
    fn block_quote_of_list_unwraps_to_overlaid_list() {
        let out = render(vec![Block::BlockQuote(vec![bullet(vec!["a", "b"])])]);
        assert!(out.contains("\\begin{itemize}[<+->]"));
        assert!(!out.contains("\\begin{quote}"));
    }

    #[test]
    fn long_frame_title_is_not_wrapped_mid_command() {
        let title = "Lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor";
        let out = render(vec![header(6, "id", title)]);
        assert!(out.starts_with(&format!("\\begin{{frame}}{{{title}}}")));
    }
}
