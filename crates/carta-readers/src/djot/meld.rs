//! Inline list builder that merges each new node with the current last node only.

use carta_ast::{Inline, Text};

/// An inline list whose junctions are merged as nodes are appended.
#[derive(Debug, Default)]
pub(super) struct Inlines {
    nodes: Vec<Inline>,
}

impl Inlines {
    /// Appends `node`, merging it into the last node where the two combine.
    pub(super) fn push(&mut self, mut node: Inline) {
        let Some(last) = self.nodes.last_mut() else {
            self.nodes.push(node);
            return;
        };
        match (&mut *last, &mut node) {
            (Inline::Str(text), Inline::Str(more)) => text.push_str(more),
            (Inline::Emph(inner), Inline::Emph(more))
            | (Inline::Strong(inner), Inline::Strong(more))
            | (Inline::Superscript(inner), Inline::Superscript(more))
            | (Inline::Subscript(inner), Inline::Subscript(more)) => inner.append(more),
            (Inline::Space, Inline::Space)
            | (Inline::SoftBreak | Inline::LineBreak, Inline::Space | Inline::SoftBreak) => {}
            (Inline::Space, Inline::SoftBreak | Inline::LineBreak)
            | (Inline::SoftBreak, Inline::LineBreak) => *last = node,
            _ => self.nodes.push(node),
        }
    }

    /// Appends source text: space runs become one `Space`, newlines become `SoftBreak`.
    pub(super) fn push_text(&mut self, text: &str) {
        let mut word = String::new();
        for ch in text.chars() {
            let separator = match ch {
                ' ' | '\t' => Some(Inline::Space),
                '\n' => Some(Inline::SoftBreak),
                _ => None,
            };
            match separator {
                Some(node) => {
                    if !word.is_empty() {
                        self.push(Inline::Str(Text::from(std::mem::take(&mut word))));
                    }
                    self.push(node);
                }
                None => word.push(ch),
            }
        }
        if !word.is_empty() {
            self.push(Inline::Str(Text::from(word)));
        }
    }

    /// The finished list.
    pub(super) fn finish(self) -> Vec<Inline> {
        self.nodes
    }
}

#[cfg(test)]
mod tests {
    use carta_ast::{Inline, Text};

    use super::Inlines;

    fn text(value: &str) -> Inline {
        Inline::Str(Text::from(value))
    }

    #[test]
    fn breaks_absorb_neighbouring_spaces_and_line_breaks_win() {
        let mut inlines = Inlines::default();
        inlines.push_text("a \t\n b\t");
        inlines.push(Inline::LineBreak);
        inlines.push(Inline::Space);
        inlines.push(Inline::LineBreak);
        assert_eq!(
            inlines.finish(),
            vec![
                text("a"),
                Inline::SoftBreak,
                text("b"),
                Inline::LineBreak,
                Inline::LineBreak
            ]
        );
    }

    #[test]
    fn adjacent_emphasis_concatenates_without_merging_inside() {
        let mut inlines = Inlines::default();
        inlines.push(Inline::Emph(vec![text("a")]));
        inlines.push(Inline::Emph(vec![text("b")]));
        inlines.push(Inline::Span(Box::default(), vec![text("c")]));
        inlines.push(Inline::Span(Box::default(), vec![text("d")]));
        assert_eq!(
            inlines.finish(),
            vec![
                Inline::Emph(vec![text("a"), text("b")]),
                Inline::Span(Box::default(), vec![text("c")]),
                Inline::Span(Box::default(), vec![text("d")]),
            ]
        );
    }
}
