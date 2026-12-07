//! Opening new blocks: the block-opener dispatch, lists, definitions, and line placement.

use carta_ast::Attr;

use super::super::attr;
use super::{
    Cursor, DivInfo, Extension, ItemInfo, Kind, ListMarkerParse, ListNumberDelim, ListNumberStyle,
    Node, ParagraphFold, Parser, continues_ordered, demote_lone_roman, div_open_fence, grid,
    html_block, html_element, list_info, scan, strip_atx_closing, table, texttable,
};

impl Parser {
    /// Try to open a new block at the current cursor position inside `container`.
    #[allow(clippy::too_many_lines)]
    pub(super) fn try_open(
        &mut self,
        container: usize,
        cursor: &mut Cursor,
        following: &[&str],
        line_index: Option<usize>,
    ) -> Option<usize> {
        let indent = cursor.indent();
        let in_paragraph = matches!(self.last_open_leaf_kind(container), Some(Kind::Paragraph));
        let gates = self.greedy_gates(container, in_paragraph);

        if indent >= self.indent_width && !in_paragraph {
            cursor.advance_columns(self.indent_width);
            let parent = self.place(container, &Kind::IndentedCode);
            let index = self.append_child(parent, Node::new(Kind::IndentedCode));
            self.append_line(index, cursor);
            return Some(index);
        }

        if indent < self.indent_width {
            cursor.skip_indent();
            if let Some(block) = self.open_attribute_line(container, cursor) {
                return Some(block);
            }
            if indent == 0
                && !gates.blockquote
                && self.extensions.contains(Extension::LiterateHaskell)
                && cursor.peek() == Some(b'>')
            {
                let path = self.container_path(container);
                let later = following.iter().map_while(|line| {
                    let mut cursor = Cursor::new(line);
                    self.strip_container_path(&path, &mut cursor)
                        .then(|| cursor.rest())
                });
                if let Some((text, count)) =
                    crate::literate::bird_tracks(std::iter::once(cursor.rest()).chain(later))
                {
                    let kind = Kind::BirdTracks;
                    let parent = self.place(container, &kind);
                    let index = self.append_child(parent, Node::new(kind));
                    self.append_text(index, &text);
                    self.skip_lines = count - 1;
                    cursor.advance_chars(cursor.remaining().chars().count());
                    self.close(index);
                    return Some(index);
                }
            }
            if let Some(block) = self.open_raw_tex(container, cursor, following) {
                return Some(block);
            }
            if !gates.blockquote && cursor.peek() == Some(b'>') {
                cursor.advance_one();
                let allows_alert = cursor.indent() <= 1 && !cursor.is_blank();
                cursor.consume_optional_space();
                let kind = Kind::BlockQuote { allows_alert };
                let parent = self.place(container, &kind);
                return Some(self.append_child(parent, Node::new(kind)));
            }
            // Folds into a greedy paragraph unless it is an open definition's body, which it ends.
            if (!gates.foldable || self.footnote_def_open_below(container))
                && self.extensions.contains(Extension::Footnotes)
                && let Some(label) = cursor.footnote_def_marker()
            {
                let key = scan::normalize_label(&label);
                let parent = self.place(container, &Kind::FootnoteDef(key.clone()));
                return Some(self.append_child(parent, Node::new(Kind::FootnoteDef(key))));
            }
            if !gates.foldable && self.extensions.contains(Extension::FencedDivs) {
                let opener = div_open_fence(cursor.remaining());
                if let Some((count, attr)) = opener {
                    let width = cursor.remaining().chars().count();
                    cursor.advance_chars(width);
                    let kind = Kind::FencedDiv(DivInfo {
                        fence: count,
                        indent,
                        attr,
                    });
                    let parent = self.place(container, &kind);
                    return Some(self.append_child(parent, Node::new(kind)));
                }
            }
            // CommonMark needs a spaced hash run; Markdown may accept unspaced hashes at column zero.
            let require_space =
                !self.greedy_paragraphs || self.extensions.contains(Extension::SpaceInAtxHeader);
            let heading_marker = if self.extensions.contains(Extension::LiterateHaskell) {
                b'='
            } else {
                b'#'
            };
            if !gates.heading
                && (!self.greedy_paragraphs || indent == 0)
                && let Some(level) =
                    cursor.atx_heading(heading_marker, self.greedy_paragraphs, require_space)
            {
                let parent = self.place(container, &Kind::Heading(level));
                let index = self.append_child(parent, Node::new(Kind::Heading(level)));
                self.append_text(
                    index,
                    &strip_atx_closing(
                        cursor.remaining(),
                        char::from(heading_marker),
                        require_space,
                    ),
                );
                self.close(index);
                return Some(index);
            }
            let fence_checkpoint = cursor.checkpoint();
            if let Some(fence) = cursor.fenced_code_start() {
                // Markdown family: a tilde fence folds into the paragraph, a backtick interrupts.
                let folds_into_paragraph =
                    in_paragraph && self.greedy_paragraphs && fence.marker == b'~';
                if folds_into_paragraph {
                    cursor.reset_to(fence_checkpoint);
                } else if self.fence_opener_accepted(&fence)
                    && self.fence_reaches_close(container, &fence, following, line_index)
                {
                    let kind = Kind::FencedCode(fence);
                    let parent = self.place(container, &kind);
                    return Some(self.append_child(parent, Node::new(kind)));
                } else {
                    // No code block opens: the fence folds into a paragraph up to its close.
                    if self.greedy_paragraphs {
                        self.paragraph_fold = Some(ParagraphFold::Fence(fence));
                    }
                    cursor.reset_to(fence_checkpoint);
                }
            }
            // A parsed-content HTML element takes precedence over the raw HTML-block reading.
            if let Some(block) = self.open_html_element(container, indent, cursor) {
                return Some(block);
            }
            // Unparsed inner HTML: a block tag spans to its balanced close as one raw block.
            if let Some(block) = self.open_markdown_raw_html(
                container,
                indent,
                in_paragraph,
                cursor,
                following,
                line_index,
            ) {
                return Some(block);
            }
            if self.greedy_paragraphs
                && !in_paragraph
                && let Some(end) = html_element::parse_close_tag(cursor.remaining())
            {
                if indent > 0 {
                    return None;
                }
                let line = cursor.rest();
                cursor.advance_chars(line.len());
                return Some(self.emit_raw_html_leaf(container, &line, end));
            }
            if let Some(kind) = html_block::classify(cursor.remaining(), !in_paragraph)
                && !(self.markdown_raw_html() && matches!(kind, 6 | 7))
                && !(self.greedy_paragraphs && kind == 7)
            {
                let markdown_in_html = self.extensions.contains(Extension::MarkdownInHtmlBlocks);
                let inline_html = matches!(kind, 2..=5)
                    || kind == 1
                        && (!markdown_in_html
                            || html_block::raw_text_tag(cursor.remaining()) == Some("style"));
                let reaches_close = !self.greedy_paragraphs
                    || !matches!(kind, 1..=5)
                    || self.html_reaches_close(kind, cursor.remaining(), following, line_index);
                if self.greedy_paragraphs && (in_paragraph || indent > 0) && inline_html {
                    if reaches_close && !html_block::closes(kind, cursor.remaining()) {
                        self.paragraph_fold = match kind {
                            2 => Some(ParagraphFold::Comment),
                            3 => Some(ParagraphFold::ProcessingInstruction),
                            _ => None,
                        };
                    }
                    return None;
                }
                if self.greedy_paragraphs && markdown_in_html && kind == 1 {
                    self.tighten_interrupted_paragraph(container);
                }
                if !reaches_close {
                    if kind == 1
                        && let Some(end) = scan::scan_html_tag_end(cursor.remaining(), 0)
                    {
                        let line = cursor.rest();
                        cursor.advance_chars(line.len());
                        let parent = self.place(container, &Kind::HtmlBlock(kind));
                        if markdown_in_html && let Some(node) = self.nodes.get_mut(parent) {
                            node.html_indent_pending = true;
                        }
                        return Some(self.emit_raw_html_leaf(parent, &line, end));
                    }
                    return None;
                }
                let parent = self.place(container, &Kind::HtmlBlock(kind));
                let index = self.append_child(parent, Node::new(Kind::HtmlBlock(kind)));
                let line = if self.greedy_paragraphs {
                    cursor.rest()
                } else {
                    format!("{}{}", " ".repeat(indent), cursor.remaining())
                };
                self.append_text(index, &line);
                self.append_text(index, "\n");
                if html_block::closes(kind, &line) {
                    self.close(index);
                }
                return Some(index);
            }
            // Try dash-led tables before thematic breaks; restore the break if no table forms.
            if self.text_tables_enabled()
                && !in_paragraph
                && texttable::opens_dash_table(cursor.remaining())
            {
                let parent = self.place(container, &Kind::TextTable);
                let index = self.append_child(parent, Node::new(Kind::TextTable));
                // Columns are positional: the ruling keeps its indent to share the rows' margin.
                let line = format!("{}{}", " ".repeat(indent), cursor.remaining());
                self.append_text(index, &line);
                self.append_text(index, "\n");
                return Some(index);
            }
            if !gates.foldable && cursor.thematic_break() {
                let parent = self.place(container, &Kind::ThematicBreak);
                let index = self.append_child(parent, Node::new(Kind::ThematicBreak));
                self.close(index);
                return Some(index);
            }
            if let Some(block) = self.open_line_block(container, indent, in_paragraph, cursor) {
                return Some(block);
            }
            if self.extensions.contains(Extension::DefinitionLists)
                && let Some(body) = self.open_definition(container, indent, cursor)
            {
                return Some(body);
            }
            if !gates.list_start
                && let Some(list) = self.list_marker(container, indent, cursor)
            {
                return Some(list);
            }
            // Disabled list markers can end greedy paragraphs; `2)` stays prose.
            if in_paragraph
                && self
                    .extensions
                    .contains(Extension::ListsWithoutPrecedingBlankline)
            {
                let definition_shape = cursor.definition_marker_at().is_some();
                let example_shape = matches!(
                    cursor.list_marker_at(true, true, false),
                    Some(marker) if matches!(marker.style, ListNumberStyle::Example)
                );
                let enumerator_shape =
                    cursor
                        .list_marker_at(true, false, false)
                        .is_some_and(|marker| {
                            !(marker.blank_after
                                || matches!(marker.style, ListNumberStyle::Decimal)
                                    && matches!(marker.delim, ListNumberDelim::OneParen))
                        });
                if definition_shape || example_shape || enumerator_shape {
                    if let Some(paragraph) = self
                        .last_open_child(container)
                        .filter(|&child| matches!(self.kind(child), Some(Kind::Paragraph)))
                    {
                        self.close(paragraph);
                    }
                    let parent = self.place(container, &Kind::Paragraph);
                    return Some(self.append_child(parent, Node::new(Kind::Paragraph)));
                }
            }
        }
        None
    }

    /// Open an attribute line: one or more adjacent attribute blocks alone on a line. Such a line
    /// never interrupts a paragraph, and one directly after another adds to its attributes.
    fn open_attribute_line(&mut self, container: usize, cursor: &mut Cursor) -> Option<usize> {
        if !self.extensions.contains(Extension::Attributes)
            || cursor.peek() != Some(b'{')
            || self
                .last_open_child(container)
                .is_some_and(|child| matches!(self.kind(child), Some(Kind::Paragraph)))
        {
            return None;
        }
        let attr = attribute_line(cursor.remaining())?;
        cursor.advance_chars(cursor.remaining().chars().count());
        let parent = self.place(container, &Kind::Attributes);
        let index = self.append_child(parent, Node::new(Kind::Attributes));
        self.close(index);
        let continues = self
            .last_attribute_line
            .is_some_and(|line| line + 1 == self.source_line);
        match &mut self.pending_attr {
            Some(pending) if continues => attr::merge(pending, attr),
            slot => *slot = Some(attr),
        }
        self.last_attribute_line = Some(self.source_line);
        Some(index)
    }

    pub(super) fn last_open_leaf_kind(&self, container: usize) -> Option<&Kind> {
        let leaf = self.deepest_open(container);
        self.kind(leaf)
    }

    /// Open a definition body at a `:`/`~` marker, returning the new [`Kind::Definition`] container
    /// the enclosing loop then fills. The marker either starts a fresh definition of the open entry
    /// (when the cursor sits directly in a [`Kind::DefinitionItem`]) or, when the container's last
    /// child is a paragraph, turns that paragraph into a term, extending an immediately preceding
    /// definition list or beginning a new one. A marker in any other position is not consumed.
    pub(super) fn open_definition(
        &mut self,
        container: usize,
        marker_indent: usize,
        cursor: &mut Cursor,
    ) -> Option<usize> {
        let blank_after = cursor.definition_marker_at()?;
        let item = if matches!(self.kind(container), Some(Kind::DefinitionItem { .. })) {
            container
        } else {
            self.start_definition_item(container)?
        };
        let content_indent = self.consume_definition_marker(marker_indent, blank_after, cursor);
        let indent = if self.extensions.contains(Extension::FourSpaceRule) {
            marker_indent + self.indent_width
        } else {
            content_indent
        };
        Some(self.append_child(item, Node::new(Kind::Definition { indent })))
    }

    /// Turn the container's last child (which must be a non-empty paragraph) into a definition
    /// term, returning the [`Kind::DefinitionItem`] that now holds it. The term joins an immediately
    /// preceding definition list, else opens a new one. Returns `None` when there is no term
    /// paragraph to consume, leaving the marker as ordinary text.
    pub(super) fn start_definition_item(&mut self, container: usize) -> Option<usize> {
        let &term_index = self.nodes.get(container)?.children.last()?;
        let term_node = self.nodes.get(term_index)?;
        if !matches!(term_node.kind, Kind::Paragraph) || term_node.text.trim().is_empty() {
            return None;
        }
        // A grid/pipe-table paragraph is not a term; a following `:` line is its caption.
        if self.extensions.contains(Extension::GridTables)
            && grid::parse(term_node.text.trim()).is_some()
        {
            return None;
        }
        if self.extensions.contains(Extension::PipeTables)
            && table::try_parse(term_node.text.trim(), self.greedy_paragraphs).is_some()
        {
            return None;
        }
        let term_line = term_node.source_line;
        let term = term_node.text.trim().to_owned();
        let tight = !term_node.last_line_blank;
        let previous = self
            .nodes
            .get(container)
            .and_then(|node| node.children.iter().rev().nth(1).copied());
        let list = match previous {
            Some(prev) if matches!(self.kind(prev), Some(Kind::DefinitionList)) => {
                self.reopen_definition_list(prev);
                if let Some(node) = self.nodes.get_mut(container) {
                    node.children.pop();
                }
                prev
            }
            _ => {
                if let Some(node) = self.nodes.get_mut(container) {
                    node.children.pop();
                }
                self.append_child(container, Node::new(Kind::DefinitionList))
            }
        };
        let item = self.append_child(list, Node::new(Kind::DefinitionItem { term, tight }));
        if let Some(node) = self.nodes.get_mut(item) {
            node.source_line = term_line;
        }
        Some(item)
    }

    /// Reopen a definition list to accept a further term, closing the entry it last held so the new
    /// item descends as a sibling rather than nesting under the old one.
    pub(super) fn reopen_definition_list(&mut self, list: usize) {
        if let Some(node) = self.nodes.get_mut(list) {
            node.open = true;
        }
        if let Some(&last_item) = self.nodes.get(list).and_then(|node| node.children.last()) {
            self.close(last_item);
        }
    }

    /// Consume a definition marker (`:`/`~` plus its following spaces) and return the column its
    /// content begins at. Padding beyond the indent width collapses to a single column.
    /// An empty marker takes no content column at all, so
    /// its body begins one column past the marker: deferred indented lines join it as their own
    /// paragraph rather than continuing it.
    pub(super) fn consume_definition_marker(
        &self,
        marker_indent: usize,
        blank_after: bool,
        cursor: &mut Cursor,
    ) -> usize {
        cursor.advance_chars(1);
        let after_marker = cursor.indent();
        let content_offset = if blank_after {
            0
        } else if after_marker > self.indent_width {
            1
        } else {
            after_marker
        };
        if !blank_after {
            cursor.advance_columns(content_offset);
        }
        marker_indent + 1 + content_offset
    }

    /// Try to open a list item (and its containing list) at the cursor.
    pub(super) fn list_marker(
        &mut self,
        container: usize,
        marker_indent: usize,
        cursor: &mut Cursor,
    ) -> Option<usize> {
        let fancy = self.extensions.contains(Extension::FancyLists);
        let example = self.extensions.contains(Extension::ExampleLists);
        // Greedy dialect without fancy lists: `#.` works, `)`-delimited enumerators stay prose.
        let plain_ordered = self.greedy_paragraphs && !fancy;
        let parsed = cursor.list_marker_at(fancy, example, plain_ordered)?;
        if plain_ordered
            && !parsed.bullet
            && !matches!(
                parsed.delim,
                ListNumberDelim::DefaultDelim | ListNumberDelim::Period
            )
        {
            return None;
        }

        // Only non-empty decimal lists starting at 1 may interrupt a bare paragraph.
        let in_paragraph = self
            .last_open_child(container)
            .is_some_and(|child| matches!(self.kind(child), Some(Kind::Paragraph)));
        let inside_list = matches!(self.kind(container), Some(Kind::List(_)));
        if in_paragraph && !inside_list {
            if parsed.blank_after {
                return None;
            }
            // Greedy mode reaches this only for a sublist marker, opening regardless of enumerator.
            let decimal_one = matches!(parsed.style, ListNumberStyle::Decimal) && parsed.start == 1;
            if !self.greedy_paragraphs && !parsed.bullet && !decimal_one {
                return None;
            }
        }

        cursor.advance_chars(parsed.marker_width);
        let after_marker = cursor.indent();
        // Excess padding collapses to one column so the rest can become indented code.
        let content_offset = if parsed.blank_after || after_marker > self.indent_width {
            1
        } else {
            after_marker
        };
        if !parsed.blank_after {
            cursor.advance_columns(content_offset);
        }
        let item_indent = if self.extensions.contains(Extension::FourSpaceRule)
            || matches!(parsed.style, ListNumberStyle::Example)
        {
            marker_indent + self.indent_width
        } else {
            marker_indent + parsed.marker_width + content_offset
        };

        let list_index = self.ensure_list(container, &parsed);
        let item = Node::new(Kind::Item(ItemInfo {
            indent: item_indent,
            example_label: parsed.example_label.clone(),
        }));
        Some(self.append_child(list_index, item))
    }

    /// Reuse the matching open list for this marker, else start a new one. `container` may itself
    /// be the open list (a continuing item) or the list's parent (a fresh or restarted list).
    pub(super) fn ensure_list(&mut self, container: usize, parsed: &ListMarkerParse) -> usize {
        if self.list_matches(container, parsed) {
            return container;
        }
        let info = list_info(parsed);
        let parent = self.place(container, &Kind::List(info.clone()));
        if let Some(last) = self.last_open_child(parent) {
            if self.list_matches(last, parsed) {
                return last;
            }
            if matches!(self.kind(last), Some(Kind::List(_))) {
                self.close(last);
            }
        }
        // A lone `i`/`I` directly after another list reads as alphabetic, elsewhere as roman.
        let info = if self.preceding_is_list(parent) {
            demote_lone_roman(info)
        } else {
            info
        };
        self.append_child(parent, Node::new(Kind::List(info)))
    }

    /// Whether `parent`'s last child (open or closed) is a list, so a new sibling list abuts it.
    pub(super) fn preceding_is_list(&self, parent: usize) -> bool {
        self.nodes
            .get(parent)
            .and_then(|node| node.children.last().copied())
            .is_some_and(|child| matches!(self.kind(child), Some(Kind::List(_))))
    }

    pub(super) fn list_matches(&self, index: usize, parsed: &ListMarkerParse) -> bool {
        let Some(Kind::List(info)) = self.kind(index) else {
            return false;
        };
        if info.bullet != parsed.bullet {
            return false;
        }
        if info.bullet {
            // Bullet lists group by the marker character: switching `-`/`+`/`*` starts a new list.
            return info.marker == parsed.marker;
        }
        // A `#` placeholder continues any ordered list, adopting the list's own style and delimiter.
        if parsed.hash {
            return true;
        }
        info.delim == parsed.delim && continues_ordered(info.style, parsed)
    }

    pub(super) fn add_line(
        &mut self,
        container: usize,
        started_new: bool,
        blank: bool,
        cursor: &mut Cursor,
    ) {
        if blank {
            let deepest = self.deepest_open(container);
            if matches!(self.kind(deepest), Some(Kind::Paragraph)) {
                self.close(deepest);
            }
            return;
        }

        if started_new {
            // Only a fresh paragraph or a container with trailing content still needs this text.
            let leaf = self.deepest_open(container);
            match self.kind(leaf) {
                Some(Kind::Paragraph) => {
                    self.note_paragraph_indent(leaf, cursor);
                    self.append_line(leaf, cursor);
                }
                Some(
                    Kind::Heading(_)
                    | Kind::ThematicBreak
                    | Kind::LineBlock
                    | Kind::TextTable
                    | Kind::IndentedCode
                    | Kind::BirdTracks
                    | Kind::FencedCode(_)
                    | Kind::HtmlBlock(_)
                    | Kind::RawTex { .. }
                    | Kind::TexDefinition(_),
                ) => {}
                _ => {
                    // A bare marker leaves its container empty, not seeding an empty paragraph.
                    if !cursor.remaining().trim().is_empty() {
                        let index = self.append_child(leaf, Node::new(Kind::Paragraph));
                        self.note_paragraph_indent(index, cursor);
                        self.append_line(index, cursor);
                    }
                }
            }
            return;
        }

        let deepest = self.deepest_open(0);
        if matches!(self.kind(deepest), Some(Kind::Paragraph)) {
            self.append_line(deepest, cursor);
            return;
        }

        let parent = self.place(container, &Kind::Paragraph);
        let index = self.append_child(parent, Node::new(Kind::Paragraph));
        self.note_paragraph_indent(index, cursor);
        self.append_line(index, cursor);
    }

    /// Record the column a freshly opened paragraph's first line began at, so a dash ruling on the
    /// following line can read a headed table's alignment against the header's true position. Only an
    /// empty paragraph is its first line; a continuation must not overwrite the recorded column.
    pub(super) fn note_paragraph_indent(&mut self, index: usize, cursor: &Cursor) {
        let indent = cursor.noted_indent();
        if let Some(node) = self.nodes.get_mut(index)
            && node.text.is_empty()
        {
            node.indent = indent;
        }
    }
}

/// The merged attributes of a line made only of adjacent non-empty attribute blocks, optionally
/// followed by spaces or tabs; `None` for any other line.
fn attribute_line(line: &str) -> Option<Attr> {
    let line = line.trim_end_matches([' ', '\t', '\n', '\r']);
    let mut merged: Option<Attr> = None;
    let mut index = 0;
    while index < line.len() {
        let (attr, next) = attr::parse_attributes_bytes(line, index, false)?;
        if !attr::is_non_empty(&attr) {
            return None;
        }
        match &mut merged {
            Some(merged) => attr::merge(merged, attr),
            None => merged = Some(attr),
        }
        index = next;
    }
    merged
}
