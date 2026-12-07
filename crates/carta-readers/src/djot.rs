//! Read Djot markup into the document model.

mod attr;
mod block;
mod inline;
mod list;
mod meld;
mod resolve;
mod table;

use std::borrow::Cow;

use carta_ast::Document;
use carta_core::{Reader, ReaderOptions, Result};

/// Parses Djot markup into the document model.
#[derive(Debug, Default, Clone, Copy)]
pub struct DjotReader;

impl Reader for DjotReader {
    fn read(&self, input: &str, options: &ReaderOptions) -> Result<Document> {
        let input = input.strip_prefix('\u{feff}').unwrap_or(input);
        let mut text = if input.contains('\r') {
            Cow::Owned(input.replace('\r', ""))
        } else {
            Cow::Borrowed(input)
        };
        if options.tab_stop != 0 {
            if let Cow::Owned(expanded) = crate::tabs::expand_tabs(&text, options.tab_stop) {
                text = Cow::Owned(expanded);
            }
            // Tab expansion also ends the last line; kept tabs leave the text as given.
            if !text.ends_with('\n') {
                text.to_mut().push('\n');
            }
        }
        let blocks = block::parse(&text);
        Ok(Document {
            blocks: resolve::document(blocks),
            ..Document::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::DjotReader;
    use carta_ast::Block;
    use carta_core::{Reader, ReaderOptions};

    #[test]
    fn unclosed_code_takes_an_end_line_only_when_the_text_ends_its_last_line() {
        for (input, tab_stop, expected) in [
            ("```\nx", 0, "x\n"),
            ("```\nx\n", 0, "x\n\n"),
            ("```\nx", 4, "x\n\n"),
            ("```\n\tx", 4, "    x\n\n"),
        ] {
            let mut options = ReaderOptions::default();
            options.tab_stop = tab_stop;
            let document = DjotReader.read(input, &options).unwrap();
            let [Block::CodeBlock(_, text)] = document.blocks.as_slice() else {
                panic!("{input:?}: {:?}", document.blocks);
            };
            assert_eq!(text, expected, "{input:?} with tab stop {tab_stop}");
        }
    }
}
