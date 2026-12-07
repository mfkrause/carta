#!/usr/bin/env python3
"""Check controls: cases where pandoc's output is wrong and carta's is correct.

A control accepts a difference from pandoc only when carta's output still matches its reviewed
snapshot. Each entry states what pandoc does wrong. A control never hides a parity gap in carta:
fix such a gap, or let its case fail.
"""

import json
from pathlib import Path
import sys


# (source format, case) -> reason. Covers the reader surface and every e2e target of the case.
# The tree of each `corpus/text` case here is also in `corpus/ast/reader-trees`.
READER = {
    ("commonmark+attributes", "block-lines-indent-text"): (
        "Pandoc stops with a parse error when an attribute line comes right before an indented"
        " line or before an attribute with text after it, so the whole document is lost."
    ),
    ("djot", "attributes-non-ascii"): (
        "Pandoc judges attributes by UTF-8 bytes: it rejects ids such as ж and accepts unquoted"
        " keys and values such as ü."
    ),
    ("djot", "attributes-quoted-brace"): (
        "Pandoc ends an inline attribute at a } inside a quoted value, even an escaped \\}, and"
        " keeps the attribute as text, so its own djot output does not read back."
    ),
    ("djot", "heading-id-bom"): (
        "Pandoc keeps a leading byte order mark of a heading in the id check and the reference key"
        " but drops it from the id, so ids repeat or go empty and links to them break."
    ),
    ("djot", "heading-id-held-attributes"): (
        "Pandoc registers the automatic id of a heading that takes a held id from an earlier list"
        " item, so a later equal heading gets a needless -1 suffix and links to the heading point"
        " at an id no element has."
    ),
    ("djot", "heading-id-lazy-quote"): (
        "Pandoc counts a quoted heading twice when a lazy line continues the quote, so its id gets"
        " a needless -1 suffix and later equal headings shift."
    ),
    ("djot", "links-heading-nbsp"): (
        "Pandoc writes the replacement character U+FFFD into the id of a heading with an escaped"
        " space, and into the links to it."
    ),
    ("djot", "table-caption-ends"): (
        "Pandoc joins rows after a caption and a blank line to that table and drops its caption."
    ),
    ("djot", "table-caption-replace-blank"): (
        "Pandoc stops with a parse failure when a replaced caption is followed by a blank line and"
        " text, so the whole document is lost."
    ),
    ("djot", "table-separator-short"): (
        "Pandoc drops head cells past a short separator line, erases the row before a lone |, and"
        " reads a lone | as an empty table, which loses the |."
    ),
    ("djot", "verbatim-backslash"): (
        "Pandoc lets a backslash escape a backtick inside verbatim, so `C:\\` does not close and"
        " an unclosed `C:\\ at the end of a paragraph turns to plain text."
    ),
    ("docbook", "metadata"): "Pandoc joins author name parts without a space.",
    ("docbook", "nested-documents"): "Pandoc joins author name parts without a space.",
    ("docbook+east_asian_line_breaks", "east-asian-metadata"): (
        "Pandoc joins author name parts without a separator."
    ),
    ("latex+raw_tex", "raw-commands"): "Pandoc drops the star of a raw \\ref*.",
    ("latex", "multirow"): "Pandoc ignores the upward span of \\multirow{-2}.",
    ("latex", "raised-boxes"): (
        "Pandoc drops the text of \\raisebox and keeps its size arguments as text."
    ),
    ("latex", "references"): (
        "Pandoc skips anonymous figures when it numbers figures, and gives \\part no number."
    ),
    ("man", "manual-references"): "Pandoc drops .MR references and .SM/.SB text.",
    ("man", "tables"): "Pandoc replaces tables with spanned cells by the word TABLE.",
    ("org", "internal-links"): (
        "Pandoc gives two targets the same identifier, and its links to them point nowhere."
    ),
    ("rtf", "control-word-delimiter"): "Pandoc drops a hyphen that ends a control word.",
    ("rtf", "unicode-fallback-punctuation"): (
        "Pandoc skips one character too many after a \\u fallback character."
    ),
}

DATA_IMAGE = "Pandoc drops images given as data URIs; carta extracts them to media/."
DROPPED_TARGET = "Pandoc's RST output drops the inline target, so links to it break."
BROKEN_KEY_SPAN = (
    "Pandoc writes the key span after '{plus}' with single marks, which AsciiDoc reads as text."
)
MARKS_AFTER_WORD = (
    "Pandoc writes single marks right after a word character that ends other markup or an"
    " earlier piece of the word, so AsciiDoc reads the marks as text and the formatting is lost."
)
DROPPED_ANCHOR = "Pandoc drops the anchor of a figure without content, so the link to it breaks."
DROPPED_CAPTION = "Pandoc drops the caption of a figure whose image is in a paragraph."
HTML4_FOOT = "Pandoc puts tfoot after tbody, which HTML 4 forbids."
HTML4_MEDIA = "Pandoc uses the video and audio elements, which HTML 4 does not have."
CELL_PARAGRAPH = "Pandoc's paragraph macro in the cell adds a large indent and widens the table."
ORG_CELL_NOTE_TWICE = (
    "Pandoc writes the footnote of a table body cell twice and never refers to the first copy."
)
ORG_TERM_LINE_LIST = (
    "Pandoc starts a nested list on the term line, where Org reads its markers as text."
)
ORG_ORPHAN_CAPTION = (
    "Pandoc writes the caption of a table without rows or columns as a lone #+caption: line,"
    " which labels nothing, so Org drops the caption text."
)
BROKEN_TERM = (
    "Pandoc wraps a long definition-list term across lines, so Org reads a plain list item and"
    " AsciiDoc a paragraph instead of a definition."
)
RTF_CELL_NOTE = (
    "Pandoc marks the footnote's paragraphs as table content, though no table row holds them."
)
BACKSLASH_DROP = (
    "Pandoc drops the character after a backslash, so \\* is written as \\\\ and the asterisk is"
    " lost."
)
TEX_BACKSLASH_DROP = (
    "Pandoc drops the character after a backslash, so the TeX row break \\\\ reads back as one"
    " backslash."
)
RAW_DIV_ATTR = (
    "Pandoc writes the id and class of a raw HTML div unescaped, so id=\"\"\" ends at the second"
    " quote and the id is lost."
)
RAW_SPAN_ATTR = (
    "Pandoc writes the id of a raw HTML span unescaped, so id=\"a&b\"\" ends at the second quote"
    " and the id loses its quote."
)
ROMAN_PAST_LIMIT = (
    "Pandoc writes a roman list number of 4000 or more as ?, which loses the start number and,"
    " where the marker must be a number, the list."
)
NESTED_NOTE = "Pandoc drops the text of a note that sits in another note."
BRACKET_DROP = (
    "Pandoc drops the bracket or parenthesis after a backslash, so \\[ is written as \\\\ and the"
    " bracket is lost."
)
COLON_RUN = (
    "Pandoc adds colons when it escapes a run of four or more, so the text reads back longer."
)
RAW_HTML_DECLARATION = (
    "Pandoc writes markdown=\"1\" into the processing instruction or declaration that ends a raw"
    " HTML block, and drops the delimiters of a CDATA section, which changes the raw HTML."
)
LIST_SEPARATOR = (
    "Pandoc leaves out the comment between two lists in a definition or around a raw block it"
    " drops, so the lists merge and a code block after them joins the last item."
)
CELL_CODE_PIPE = (
    "Pandoc leaves a | inside code in a pipe-table cell bare; GFM splits the row there, so the"
    " table falls apart."
)
RST_SPLIT_CAPTION = (
    "Pandoc breaks a caption over two lines, which ends the table directive early."
)
NO_COLUMNS = "Pandoc writes a table without columns as '|  |', a broken RST substitution."
MARK_BOUNDARIES = (
    "Pandoc's RST output puts a mark role right next to a word or keeps edge spaces inside it,"
    " so docutils reads the role as text."
)
ZERO_WIDTH_CELL = "Pandoc drops a zero-width character that is the only content of a table cell."
JIRA_MARKS_AFTER_WORD = (
    "Pandoc writes unbraced marks right after a letter that follows other markup, so Jira reads"
    " the marks as text and the formatting is lost."
)
NESTED_LIST_ON_MARKER = (
    "Pandoc writes a nested list on its item's marker line ('* ** a'), where MediaWiki reads the"
    " markers as text, so the nested list is lost."
)
DEFINITION_ON_MARKER = (
    "Pandoc writes a definition list on its item's marker line ('* *; term'), where MediaWiki"
    " reads the markers as text, so the term is lost."
)
RST_EDGE_LINE_BREAK = (
    "Pandoc's RST output keeps a line break at the edge of inline markup inside the delimiters,"
    " so docutils reads them as text."
)
EDGE_SOFT_BREAK = (
    "Pandoc writes plain delimiters around content that opens with a soft break, so the formatting"
    " reads back as literal text."
)
CAPTION_NOTE_TWICE = (
    "Pandoc writes a caption note of a raw HTML table twice, in the table's own notes and again in"
    " the document's note list, where no mark refers to it and the later notes shift."
)

# (target, feature, case) -> reason. A `reader-trees` case is the tree that carta reads from the
# `corpus/text` case of that name, so its entry also covers that e2e conversion.
# A `corpus/ast-ext/<spec>` case takes the feature `ast-ext` and its spec as the target.
WRITER = {
    ("asciidoc", "common", "definition-term-long"): BROKEN_TERM,
    ("asciidoc", "common", "markup-after-inline-pair"): MARKS_AFTER_WORD,
    ("asciidoc", "common", "markup-after-inline-word"): MARKS_AFTER_WORD,
    ("asciidoc", "common", "wrapper-span-glued-text"): MARKS_AFTER_WORD,
    ("asciidoc", "reader-trees", "asciidoc-heading-macro-text"): BROKEN_KEY_SPAN,
    ("asciidoc", "reader-trees", "asciidoc-inline-macros"): BROKEN_KEY_SPAN,
    ("asciidoc", "reader-trees", "latex-references"): DROPPED_ANCHOR,
    ("asciidoc", "reader-trees", "typst-content-spacing"): DROPPED_CAPTION,
    ("asciidoc", "reader-trees", "typst-labels-references"): DROPPED_CAPTION,
    ("asciidoc_legacy", "common", "definition-term-long"): BROKEN_TERM,
    ("asciidoc_legacy", "common", "markup-after-inline-pair"): MARKS_AFTER_WORD,
    ("asciidoc_legacy", "common", "markup-after-inline-word"): MARKS_AFTER_WORD,
    ("asciidoc_legacy", "common", "wrapper-span-glued-text"): MARKS_AFTER_WORD,
    ("asciidoc_legacy", "reader-trees", "asciidoc-heading-macro-text"): BROKEN_KEY_SPAN,
    ("asciidoc_legacy", "reader-trees", "asciidoc-inline-macros"): BROKEN_KEY_SPAN,
    ("asciidoc_legacy", "reader-trees", "latex-references"): DROPPED_ANCHOR,
    ("asciidoc_legacy", "reader-trees", "typst-content-spacing"): DROPPED_CAPTION,
    ("asciidoc_legacy", "reader-trees", "typst-labels-references"): DROPPED_CAPTION,
    ("beamer", "ast-ext", "notes-nested-deferred"): (
        "Pandoc numbers a slide-table cell mark and the texts of notes nested in caption or cell"
        " notes as if no nested mark came before them, so notes get the wrong numbers."
        f" {NESTED_NOTE}"
    ),
    ("beamer", "common", "section-div-nested"): (
        "Pandoc nests a frame in a quote and in a list item inside the frame, which beamer rejects."
    ),
    ("beamer", "common", "section-div-nested-blocks"): (
        "Pandoc nests a frame in a list item, a quote and a definition inside the frame, which"
        " beamer rejects."
    ),
    ("beamer", "common", "section-div-nested-frames"): (
        "Pandoc nests frames in a quote and a division inside the frame, puts one in a column"
        " outside every frame, and leaves the closing text outside any frame, where its template's"
        " ignorenonframetext option drops it."
    ),
    ("beamer", "image-dimensions", "image-embedded-jpeg"): DATA_IMAGE,
    ("beamer", "image-dimensions", "image-embedded-png"): DATA_IMAGE,
    ("beamer", "reader-trees", "djot-heading-id-held-attributes"): (
        "Pandoc nests frames in lists inside a frame, which beamer rejects."
    ),
    ("beamer", "reader-trees", "djot-heading-id-lazy-quote"): (
        "Pandoc nests a frame in a quote inside the frame, which beamer rejects."
    ),
    ("beamer", "reader-trees", "ipynb-version-three"): (
        "Pandoc leaves the cells outside any frame, where its template's ignorenonframetext"
        " option drops them."
    ),
    ("beamer", "reader-trees", "latex-nested-tables"): (
        "Pandoc nests a longtable in a cell, which LaTeX rejects."
    ),
    ("commonmark", "common", "escape-backslash-punctuation"): BACKSLASH_DROP,
    ("commonmark", "common", "heading-level-deep"): (
        "Pandoc writes a level-7 heading, which CommonMark reads as text."
    ),
    ("commonmark", "common", "section-div-id-quote"): RAW_DIV_ATTR,
    ("commonmark", "common", "span-id-quote"): RAW_SPAN_ATTR,
    ("commonmark", "math", "aligned"): TEX_BACKSLASH_DROP,
    ("commonmark", "math", "matrix-array"): TEX_BACKSLASH_DROP,
    ("commonmark", "reader-trees", "ipynb-version-three"): (
        "Pandoc writes a level-9 heading, which CommonMark reads as text."
    ),
    ("commonmark", "table", "table-caption-note-html"): CAPTION_NOTE_TWICE,
    ("commonmark_x", "common", "escape-backslash-punctuation"): BACKSLASH_DROP,
    ("commonmark_x", "common", "heading-level-deep"): (
        "Pandoc writes a level-7 heading, which CommonMark reads as text."
    ),
    ("commonmark_x", "common", "ordered-roman-large"): ROMAN_PAST_LIMIT,
    ("commonmark_x", "reader-trees", "ipynb-version-three"): (
        "Pandoc writes a level-9 heading, which CommonMark reads as text."
    ),
    ("commonmark_x", "table", "table-caption-note-html"): CAPTION_NOTE_TWICE,
    ("commonmark_x", "table", "table-cell-pipes"): CELL_CODE_PIPE,
    ("djot", "common", "blockquote-nested-empty-adjacent"): (
        "Pandoc drops the line between a quote that ends in an empty quote and the next quote, so"
        " the two read back as one quote."
    ),
    ("djot", "common", "code-block-fence-run"): (
        "Pandoc's fence is no longer than a line of backticks in the code, which ends it early."
    ),
    ("djot", "common", "code-block-lang-attribute"): (
        "Pandoc writes a lang value with whitespace, a backtick or a leading '=' after the fence,"
        " so the block reads back as inline code or a raw block, and it breaks a long fence line,"
        " which moves the language into the code."
    ),
    ("djot", "common", "emph-edge-spaces"): EDGE_SOFT_BREAK,
    ("djot", "common", "emphasis-edge-soft-break"): EDGE_SOFT_BREAK,
    ("djot", "common", "markup-edge-breaks"): EDGE_SOFT_BREAK,
    ("djot", "common", "wrapper-span-spaced-text"): (
        "Pandoc drops the attributes of a wrapper span that follows text holding a space or tab."
    ),
    ("djot", "table", "table-cell-zero-width"): ZERO_WIDTH_CELL,
    ("gfm", "common", "escape-backslash-punctuation"): BACKSLASH_DROP,
    ("gfm", "common", "heading-level-deep"): (
        "Pandoc writes a level-7 heading, which GFM reads as text."
    ),
    ("gfm", "common", "section-div-id-quote"): RAW_DIV_ATTR,
    ("gfm", "common", "span-id-quote"): RAW_SPAN_ATTR,
    ("gfm", "reader-trees", "ipynb-version-three"): (
        "Pandoc writes a level-9 heading, which GFM reads as text."
    ),
    ("gfm", "table", "table-caption-note-html"): CAPTION_NOTE_TWICE,
    ("gfm", "table", "table-cell-pipes"): CELL_CODE_PIPE,
    ("html4", "links", "link-url-encoding"): HTML4_MEDIA,
    ("html4", "reader-trees", "asciidoc-definition-macro-bodies"): HTML4_MEDIA,
    ("html4", "reader-trees", "asciidoc-table-block-anchors"): HTML4_FOOT,
    ("html4", "reader-trees", "asciidoc-table-in-definition-continuation"): HTML4_FOOT,
    ("html4", "reader-trees", "asciidoc-table-monospace-nested"): HTML4_FOOT,
    ("html4", "table", "table-foot"): HTML4_FOOT,
    ("html4", "table", "table-row-heads"): HTML4_FOOT,
    ("html4", "table", "table-row-overflow"): HTML4_FOOT,
    ("ipynb", "common", "escape-backslash-punctuation"): BACKSLASH_DROP,
    ("ipynb", "common", "span-id-quote"): RAW_SPAN_ATTR,
    ("ipynb", "table", "table-caption-note-html"): CAPTION_NOTE_TWICE,
    ("ipynb", "table", "table-cell-pipes"): (
        "Pandoc leaves a | inside code in a pipe-table cell bare; notebook renderers split the row"
        " there as GFM does, so the table falls apart."
    ),
    ("jira", "common", "markup-after-inline-pair"): JIRA_MARKS_AFTER_WORD,
    ("latex", "ast-ext", "heading-level-negative"): (
        "Pandoc writes a heading above the top sectioning level as '\\{text}', a command without"
        " a name, so LaTeX stops with an error."
    ),
    ("latex", "ast-ext", "notes-nested-deferred"): (
        "Pandoc sets the texts of notes nested in caption or table-cell notes with counter steps"
        f" that ignore the other marks, so notes get the wrong numbers. {NESTED_NOTE}"
    ),
    ("latex", "image-dimensions", "image-embedded-jpeg"): DATA_IMAGE,
    ("latex", "image-dimensions", "image-embedded-png"): DATA_IMAGE,
    ("latex", "reader-trees", "latex-nested-tables"): (
        "Pandoc nests a longtable in a cell, which LaTeX rejects."
    ),
    ("man", "common", "line-marker-content-heads"): CELL_PARAGRAPH,
    ("man", "common", "line-marker-spaced-lone-heads"): CELL_PARAGRAPH,
    ("man", "common", "list-bullet-in-definition"): (
        "Pandoc does not indent the list under its term."
    ),
    ("man", "common", "list-empty-items"): (
        "Pandoc drops the empty list items, so a bullet goes missing and the numbering skips 2."
    ),
    ("man", "common", "list-item-list-first"): "Pandoc prints a literal '.RS 2' in the page.",
    ("man", "common", "list-nested-first-block"): "Pandoc prints a literal '.RS 2' in the page.",
    ("man", "common", "ordered-roman-large"): ROMAN_PAST_LIMIT,
    ("man", "common", "quoted-closing-line-break"): (
        "Pandoc starts a line with the bare closing ' of a quotation after a line break, so groff"
        " reads the line as a control line and drops it."
    ),
    ("man", "common", "section-div-nested"): "Pandoc prints a literal '.RS 2' in the page.",
    ("man", "common", "section-div-nested-blocks"): (
        "Pandoc prints a literal '.RS 2' in the page and does not indent the definition under its"
        " term."
    ),
    ("man", "reader-trees", "asciidoc-block-hardbreak-context"): CELL_PARAGRAPH,
    ("man", "reader-trees", "asciidoc-definition-macro-bodies"): (
        "Pandoc prints a literal '.RS 2' in the page."
    ),
    ("man", "reader-trees", "asciidoc-definitions-nested"): (
        "Pandoc does not indent the lists under their terms."
    ),
    ("man", "reader-trees", "asciidoc-list-adjacent-definition"): (
        "Pandoc prints a literal '.RS 2' in the page."
    ),
    ("man", "reader-trees", "asciidoc-list-block-indentation"): (
        "Pandoc drops the empty list item and does not indent the code block under its term."
    ),
    ("man", "reader-trees", "asciidoc-table-block-anchors"): CELL_PARAGRAPH,
    ("man", "reader-trees", "asciidoc-table-cell-contexts"): CELL_PARAGRAPH,
    ("man", "reader-trees", "asciidoc-table-in-definition-continuation"): CELL_PARAGRAPH,
    ("man", "reader-trees", "asciidoc-table-monospace-nested"): CELL_PARAGRAPH,
    ("man", "reader-trees", "asciidoc-table-nested-heading"): (
        "Pandoc's paragraph macro sets the code block after the list as part of the last item."
    ),
    ("man", "reader-trees", "asciidoc-table-title-counters"): CELL_PARAGRAPH,
    ("man", "reader-trees", "djot-heading-id-held-attributes"): (
        "Pandoc drops the empty list items and prints a literal '.RS 2' in the page."
    ),
    ("man", "reader-trees", "djot-list-attribute-blocks"): (
        "Pandoc prints a literal '.RS 2' in the page."
    ),
    ("man", "reader-trees", "djot-table-caption-ends"): CELL_PARAGRAPH,
    ("man", "reader-trees", "djot-table-caption-replace-blank"): (
        "Pandoc's paragraph macro in a cell adds a large indent, and it prints a literal '.RS 2'."
    ),
    ("man", "reader-trees", "djot-table-caption-replace"): (
        "Pandoc's paragraph macro in a cell adds a large indent, and it prints a literal '.RS 2'."
    ),
    ("man", "reader-trees", "djot-table-separator-short"): CELL_PARAGRAPH,
    ("man", "reader-trees", "djot-verbatim-backslash"): CELL_PARAGRAPH,
    ("man", "reader-trees", "jira-indentation"): "Pandoc prints a literal '.RS 2' in the page.",
    ("man", "reader-trees", "jira-table-cell-blocks"): CELL_PARAGRAPH,
    ("man", "table", "table-caption-note-html"): CELL_PARAGRAPH,
    ("man", "table", "table-cell-blocks"): (
        "Pandoc's paragraph macro in the cell adds a large indent and widens the table."
    ),
    ("man", "table", "table-cell-empty-para"): CELL_PARAGRAPH,
    ("man", "table", "table-cell-notes"): CELL_PARAGRAPH,
    ("man", "table", "table-first-cell-blank-paragraph"): CELL_PARAGRAPH,
    ("man", "table", "table-cell-linebreak"): (
        "Pandoc's paragraph macro for the line break indents the rest of the cell."
    ),
    ("man", "table", "table-empty-cell"): "Pandoc drops a list of empty items from the cell.",
    ("man", "table", "table-empty-head-in-containers"): (
        "Pandoc prints a literal '.RS 2' in the page."
    ),
    ("man", "table", "table-grid-spans"): (
        "Pandoc's table overflows the line, and groff cannot break its lines."
    ),
    ("markdown", "common", "ordered-roman-large"): ROMAN_PAST_LIMIT,
    ("markdown_github", "common", "escape-backslash-punctuation"): BACKSLASH_DROP,
    ("markdown_github", "common", "span-id-quote"): RAW_SPAN_ATTR,
    ("markdown_github", "math", "aligned"): TEX_BACKSLASH_DROP,
    ("markdown_github", "math", "matrix-array"): TEX_BACKSLASH_DROP,
    ("markdown_github", "table", "table-caption-note-html"): CAPTION_NOTE_TWICE,
    ("markdown_mmd", "common", "escape-backslash-punctuation"): BACKSLASH_DROP,
    ("markdown_mmd", "common", "section-div-id-quote"): RAW_DIV_ATTR,
    ("markdown_mmd", "common", "span-id-quote"): RAW_SPAN_ATTR,
    ("markdown_mmd", "reader-trees", "docbook-nested-documents"): (
        "Pandoc drops the caption of a figure whose image has its own description."
    ),
    ("markdown_mmd", "table", "table-caption-note-html"): CAPTION_NOTE_TWICE,
    ("markdown_phpextra", "common", "escape-backslash-punctuation"): BACKSLASH_DROP,
    ("markdown_phpextra", "common", "section-div-id-quote"): RAW_DIV_ATTR,
    ("markdown_phpextra", "common", "span-id-quote"): RAW_SPAN_ATTR,
    ("markdown_phpextra", "math", "aligned"): TEX_BACKSLASH_DROP,
    ("markdown_phpextra", "math", "matrix-array"): TEX_BACKSLASH_DROP,
    ("markdown_phpextra", "table", "table-caption-note-html"): CAPTION_NOTE_TWICE,
    ("markdown_strict", "common", "escape-backslash-punctuation"): BACKSLASH_DROP,
    ("markdown_strict", "common", "span-id-quote"): RAW_SPAN_ATTR,
    ("markdown_strict", "math", "aligned"): TEX_BACKSLASH_DROP,
    ("markdown_strict", "math", "matrix-array"): TEX_BACKSLASH_DROP,
    ("markdown_strict", "table", "table-caption-note-html"): CAPTION_NOTE_TWICE,
    ("mediawiki", "common", "heading-level-deep"): (
        "Pandoc writes a level-7 heading, which MediaWiki does not have."
    ),
    ("mediawiki", "common", "list-item-empty-first-block"): NESTED_LIST_ON_MARKER,
    ("mediawiki", "common", "list-item-list-first"): NESTED_LIST_ON_MARKER,
    ("mediawiki", "common", "list-nested-first-block"): NESTED_LIST_ON_MARKER,
    ("mediawiki", "common", "section-div-id-quote"): RAW_DIV_ATTR,
    ("mediawiki", "common", "span-id-quote"): RAW_SPAN_ATTR,
    ("mediawiki", "reader-trees", "asciidoc-definitions-ordered"): DEFINITION_ON_MARKER,
    ("mediawiki", "reader-trees", "asciidoc-list-adjacent-definition"): DEFINITION_ON_MARKER,
    ("mediawiki", "reader-trees", "djot-list-attribute-blocks"): NESTED_LIST_ON_MARKER,
    ("mediawiki", "reader-trees", "jira-indentation"): NESTED_LIST_ON_MARKER,
    ("mediawiki", "reader-trees", "ipynb-version-three"): (
        "Pandoc writes a level-9 heading, which MediaWiki does not have."
    ),
    ("org", "ast-ext", "list-item-opening-shapes"): ORG_TERM_LINE_LIST,
    ("org", "common", "definition-term-long"): BROKEN_TERM,
    ("org", "common", "list-bullet-in-definition"): ORG_TERM_LINE_LIST,
    ("org", "reader-trees", "asciidoc-definitions-nested"): ORG_TERM_LINE_LIST,
    ("org", "reader-trees", "asciidoc-list-block-indentation"): (
        "Pandoc starts an example block on the term line, where Org reads it as text."
    ),
    ("org", "reader-trees", "asciidoc-table-in-definition-continuation"): (
        "Pandoc starts a table on the term line and indents its rows unevenly."
    ),
    ("org", "reader-trees", "asciidoc-table-monospace-nested"): ORG_CELL_NOTE_TWICE,
    ("org", "table", "table-cell-notes"): ORG_CELL_NOTE_TWICE,
    ("org", "table", "table-cell-zero-width"): ZERO_WIDTH_CELL,
    ("org", "table", "table-no-columns"): ORG_ORPHAN_CAPTION,
    ("org", "table", "table-no-rows-caption"): ORG_ORPHAN_CAPTION,
    ("plain", "common", "ordered-roman-large"): ROMAN_PAST_LIMIT,
    ("revealjs", "common", "section-div-nested"): (
        "Pandoc opens slides inside a quote and a list item, which cuts them out of the slide."
    ),
    ("revealjs", "common", "section-div-nested-blocks"): (
        "Pandoc opens slides inside a list item, a quote, a definition and a note, which cuts them"
        " out of the slide."
    ),
    ("revealjs", "common", "section-div-nested-caption"): (
        "Pandoc opens slides inside a table caption and a list item, which cuts them out of the"
        " slide."
    ),
    ("revealjs", "common", "section-div-nested-frames"): (
        "Pandoc opens slides inside a quote, a division and a column, which cuts them out of the"
        " slide, and leaves the closing text outside every slide."
    ),
    ("revealjs", "reader-trees", "djot-heading-id-held-attributes"): (
        "Pandoc opens slides inside list items, which cuts them out of the slide."
    ),
    ("revealjs", "reader-trees", "djot-heading-id-lazy-quote"): (
        "Pandoc opens a slide inside a quote, which cuts it out of the slide."
    ),
    ("revealjs", "reader-trees", "djot-list-attribute-blocks"): (
        "Pandoc opens a slide inside a list item, which cuts it out of the slide."
    ),
    ("revealjs", "reader-trees", "djot-table-caption-replace"): (
        "Pandoc opens a slide inside a list item, which cuts it out of the slide."
    ),
    ("revealjs", "reader-trees", "ipynb-version-three"): (
        "Pandoc leaves the cells after a level-9 heading outside every slide."
    ),
    ("rst", "common", "blockquote-after-empty-block"): (
        "Pandoc leaves out the comment before a quote that follows an empty paragraph, so the quote"
        " joins the list or the code block before it, or turns into the paragraph of a list item."
    ),
    ("rst", "common", "container-classes-long"): (
        "Pandoc wraps a long class list of a container onto an unindented line, which docutils"
        " reads as text after a container without content."
    ),
    ("rst", "common", "container-name-long-argument"): (
        "Pandoc wraps the class argument of a container with a name option onto an unindented"
        " line, which docutils reads as text after a container without content."
    ),
    ("rst", "common", "djot-inline-classes"): "Pandoc's RST output drops the span's identifier.",
    ("rst", "common", "escape-fullwidth-brackets"): (
        "Pandoc's RST output leaves * bare after an opening bracket such as （ and before a closing"
        " one such as ）, so docutils reads emphasis there."
    ),
    ("rst", "common", "heading-script-line-break"): (
        "Pandoc's RST output splits a title at a line break inside a sub- or superscript, so"
        " docutils reads a paragraph instead of a section."
    ),
    ("rst", "common", "heading-title-edges"): (
        "Pandoc's RST output splits a title at a line break and indents a title that opens with a"
        " space, so docutils reads a paragraph or a block quote instead of a section."
    ),
    ("rst", "common", "markup-after-inline-word"): (
        "Pandoc's RST output puts a mark role right next to a word, so docutils reads the role as"
        " text."
    ),
    ("rst", "common", "markup-closing-line-break"): RST_EDGE_LINE_BREAK,
    ("rst", "common", "markup-edge-breaks"): (
        "Pandoc's RST output drops a soft break at the edge of inline markup, so the words beside"
        f" it join. {RST_EDGE_LINE_BREAK}"
    ),
    ("rst", "common", "markup-whitespace-edges"): (
        "Pandoc's RST output keeps delimiters around markup that holds only spaces or line breaks,"
        " and keeps spaces inside them when the spaces sit in a span or other nested markup, so"
        " docutils reads the delimiters as text or as list markers."
    ),
    ("rst", "common", "ordered-roman-large"): ROMAN_PAST_LIMIT,
    ("rst", "common", "quote-closing-blank-lines"): NO_COLUMNS,
    ("rst", "common", "quoted-empty"): "Pandoc's RST output drops the marks of an empty quotation.",
    ("rst", "common", "raw-latex-word-boundary"): (
        "Pandoc's RST output puts a raw-latex role right next to text, so docutils reads the role"
        " as text and the raw content as a title reference."
    ),
    ("rst", "common", "span"): "Pandoc's RST output drops the span's identifier.",
    ("rst", "common", "span-attribute-markup"): (
        "Pandoc's RST output drops the emphasis, strong, super- and subscript markup and the"
        " images inside a span with attributes."
    ),
    ("rst", "common", "span-classes-leading-label"): (
        "Pandoc's RST output drops the span's identifier."
    ),
    ("rst", "common", "span-id-quote"): "Pandoc's RST output drops the span's identifier.",
    ("rst", "common", "span-mark-attributes"): (
        "Pandoc's RST output drops the highlight of a marked span with attributes."
    ),
    ("rst", "common", "span-mark-boundaries"): MARK_BOUNDARIES,
    ("rst", "common", "span-semantic"): "Pandoc's RST output drops the span's identifier.",
    ("rst", "reader-trees", "asciidoc-anchor-labels"): DROPPED_TARGET,
    ("rst", "reader-trees", "asciidoc-anchor-macro-id"): DROPPED_TARGET,
    ("rst", "reader-trees", "asciidoc-cross-references"): DROPPED_TARGET,
    ("rst", "reader-trees", "asciidoc-definition-terms"): DROPPED_TARGET,
    ("rst", "reader-trees", "asciidoc-discrete-cross-references"): DROPPED_TARGET,
    ("rst", "reader-trees", "asciidoc-formatted-shorthand"): (
        "Pandoc's RST output drops inline targets and strong emphasis."
    ),
    ("rst", "reader-trees", "asciidoc-heading-macro-text"): (
        "Pandoc's RST output drops an inline target and keeps a trailing space in a title."
    ),
    ("rst", "reader-trees", "asciidoc-inline-macros"): DROPPED_TARGET,
    ("rst", "reader-trees", "asciidoc-inline-roles"): "Pandoc's RST output drops strong emphasis.",
    ("rst", "reader-trees", "asciidoc-macro-attributes"): (
        "Pandoc's RST output drops strong emphasis."
    ),
    ("rst", "reader-trees", "asciidoc-malformed-inline-delimiters"): (
        "Pandoc's RST output drops emphasis."
    ),
    ("rst", "reader-trees", "asciidoc-table-block-anchors"): (
        "Pandoc's RST output drops targets in cells."
    ),
    ("rst", "reader-trees", "asciidoc-unclosed-inline-markers"): DROPPED_TARGET,
    ("rst", "reader-trees", "asciidoc-user-attribute-names"): DROPPED_TARGET,
    ("rst", "reader-trees", "asciidoc-zero-table-span"): NO_COLUMNS,
    ("rst", "reader-trees", "djot-attributes-non-ascii"): DROPPED_TARGET,
    ("rst", "reader-trees", "djot-hard-break-spans"): (
        "Pandoc's RST output keeps role delimiters around markup that holds only a line break, so"
        " docutils reads the delimiters as text."
    ),
    ("rst", "reader-trees", "djot-mark-edge-spaces"): MARK_BOUNDARIES,
    ("rst", "reader-trees", "djot-table-caption-replace"): RST_SPLIT_CAPTION,
    ("rst", "reader-trees", "djot-table-no-columns"): NO_COLUMNS,
    ("rst", "reader-trees", "docbook-cross-reference-labels"): DROPPED_TARGET,
    ("rst", "reader-trees", "docbook-inline"): DROPPED_TARGET,
    ("rst", "reader-trees", "docbook-media"): (
        "Pandoc writes the figure option without colons, which corrupts the image path."
    ),
    ("rst", "reader-trees", "jira-anchor-whitespace"): DROPPED_TARGET,
    ("rst", "reader-trees", "jira-spans"): DROPPED_TARGET,
    ("rst", "reader-trees", "latex-figures"): (
        "Pandoc writes the figure option without colons, which corrupts the image path."
    ),
    ("rst", "reader-trees", "latex-longtable-captions"): RST_SPLIT_CAPTION,
    ("rst", "reader-trees", "latex-references"): (
        "Pandoc drops the figure captions and writes containers without content, which"
        " docutils rejects."
    ),
    ("rst", "reader-trees", "man-tables"): (
        "Pandoc writes a malformed simple table for a span over a column without cells of its own."
    ),
    ("rst", "reader-trees", "org-internal-links"): (
        "Pandoc's RST output drops inline targets and emphasis."
    ),
    ("rst", "reader-trees", "rst-inline-targets"): DROPPED_TARGET,
    ("rst", "reader-trees", "rst-internal-targets-multiple"): DROPPED_TARGET,
    ("rst", "reader-trees", "rtf-bookmark"): DROPPED_TARGET,
    ("rst", "reader-trees", "rtf-bookmark-empty"): DROPPED_TARGET,
    ("rst", "reader-trees", "typst-labels-references"): DROPPED_TARGET,
    ("rtf", "common", "image-destination-braces"): (
        "Pandoc writes an image placeholder's URL without escaping, so a brace in it unbalances"
        " the RTF groups and the URL does not read back."
    ),
    ("rst", "table", "table-caption-blocks"): RST_SPLIT_CAPTION,
    ("rst", "table", "table-caption-flattened"): RST_SPLIT_CAPTION,
    ("rst", "table", "table-cell-zero-width"): ZERO_WIDTH_CELL,
    ("rst", "table", "table-first-cell-blank-paragraph"): (
        "Pandoc writes a first cell after a rule that is a blank paragraph or a space as blank,"
        " so docutils drops that row or reads no table at all."
    ),
    ("rst", "table", "table-no-columns-head-row"): NO_COLUMNS,
    ("rtf", "common", "ordered-roman-large"): ROMAN_PAST_LIMIT,
    ("rtf", "reader-trees", "asciidoc-table-monospace-nested"): RTF_CELL_NOTE,
    ("rtf", "reader-trees", "latex-nested-tables"): (
        "Pandoc writes the rows of a nested table as rows of the outer table, which splits the"
        " outer row."
    ),
    ("rtf", "table", "table-cell-notes"): RTF_CELL_NOTE,
    ("typst", "common", "line-marker-content-heads"): (
        "Pandoc opens a list item, note, link or cell with a bare '+ ', which Typst reads as a"
        " list item, so the marker text is lost."
    ),
    ("typst", "common", "line-marker-spaced-lone-heads"): (
        "Pandoc leaves a marker bare after a space that opens markup and alone in a cell"
        " paragraph, so Typst reads a list item or heading, and a lone '/' fails to compile."
    ),
    ("typst", "reader-trees", "asciidoc-table-cell-contexts"): (
        "Pandoc opens a cell with a bare '==', which Typst reads as a heading."
    ),
    **{
        (target, "common", "footnote-nested"): NESTED_NOTE
        for target in (
            "beamer",
            "commonmark",
            "commonmark_x",
            "djot",
            "gfm",
            "html",
            "html4",
            "ipynb",
            "jira",
            "latex",
            "man",
            "markdown",
            "markdown_github",
            "markdown_mmd",
            "markdown_phpextra",
            "markdown_strict",
            "org",
            "plain",
            "revealjs",
            "rst",
        )
    },
    **{
        (target, "common", "escape-colon-run-long"): COLON_RUN
        for target in ("commonmark_x", "markdown")
    },
    **{
        (target, "common", "escape-backslash-bracket"): BRACKET_DROP
        for target in (
            "commonmark",
            "commonmark_x",
            "gfm",
            "ipynb",
            "markdown_github",
            "markdown_mmd",
            "markdown_phpextra",
            "markdown_strict",
        )
    },
    **{
        (target, "common", "raw-html-open-declarations"): RAW_HTML_DECLARATION
        for target in ("markdown_mmd", "markdown_phpextra")
    },
    **{
        (target, "common", "list-separator-contexts"): LIST_SEPARATOR
        for target in (
            "commonmark",
            "commonmark_x",
            "gfm",
            "ipynb",
            "markdown",
            "markdown_github",
            "markdown_mmd",
            "markdown_phpextra",
            "markdown_strict",
        )
    },
    **{
        (target, "reader-trees", case): BACKSLASH_DROP
        for target in (
            "commonmark",
            "commonmark_x",
            "gfm",
            "ipynb",
            "markdown_github",
            "markdown_mmd",
            "markdown_phpextra",
            "markdown_strict",
        )
        for case in ("asciidoc-escaped-table-marker", "jira-backslash-runs")
    },
    **{
        (target, "reader-trees", case): reason
        for target in ("commonmark", "markdown_github", "markdown_phpextra", "markdown_strict")
        for case, reason in (
            ("docbook-math-structures", TEX_BACKSLASH_DROP),
            ("org-math", BACKSLASH_DROP),
            ("typst-math", TEX_BACKSLASH_DROP),
            ("typst-math-matrix-arguments", TEX_BACKSLASH_DROP),
            ("typst-math-row-continuation", TEX_BACKSLASH_DROP),
        )
    },
}

XHTML11 = "which XHTML 1.1 does not allow"
FAILED_FETCH = "Pandoc writes the broken path '../https://…' when the fetch fails."
CONTROL_CHARS = "Pandoc keeps characters that XML forbids, so the page is not well-formed."
MISSING_FILE = (
    "Pandoc keeps the path of a file that it could not read, so the page refers to a file that"
    " is not in the package."
)
MARK_ELEMENT = f"Pandoc uses the mark element, {XHTML11}."
U_ELEMENT = f"Pandoc uses the u element, {XHTML11}."
SPAN_NAME = f"Pandoc puts a name attribute on a span, {XHTML11}."
FOOT_AFTER_BODY = f"Pandoc puts tfoot after tbody, {XHTML11}."
START_ATTRIBUTE = f"Pandoc uses the start attribute, {XHTML11}."
NO_ROWS = f"Pandoc writes a table without rows, {XHTML11}."
BLOCK_CAPTION = f"Pandoc puts block elements in a caption, {XHTML11}."
DUPLICATE_SECTION_ID = (
    "Pandoc gives a section division and the section of its heading the same id, so the page"
    " repeats an id, which XHTML does not allow."
)

# (dialect, feature, case) -> reason. A later entry for the same key replaces an earlier one.
EPUB = {
    **{
        (dialect, "common", case): reason
        for dialect in ("epub2", "epub3")
        for case, reason in (
            ("heading-id-control-chars", CONTROL_CHARS),
            ("image-destination-braces", MISSING_FILE),
            ("image-external", FAILED_FETCH),
            ("literal-control-chars", CONTROL_CHARS),
        )
    },
    **{
        (dialect, "reader-trees", case): MISSING_FILE
        for dialect in ("epub2", "epub3")
        for case in (
            "asciidoc-definition-macro-bodies",
            "asciidoc-heading-unresolved-attributes",
            "asciidoc-images",
            "asciidoc-inline-macros",
            "asciidoc-table-monospace-nested",
            "asciidoc-user-attribute-names",
            "djot-links-heading-nbsp",
            "docbook-media",
            "docbook-nested-documents",
            "latex-figures",
            "latex-raised-boxes",
            "typst-content-spacing",
            "typst-labels-references",
        )
    },
    **{
        (dialect, "links", "link-url-encoding"): MISSING_FILE
        for dialect in ("epub2", "epub3")
    },
    **{
        (dialect, "reader-trees", "asciidoc-cross-references"): (
            "Pandoc gives the text before the first heading the identifier of a later heading, so"
            " links to that heading open the wrong page."
        )
        for dialect in ("epub2", "epub3")
    },
    **{
        (dialect, feature, case): reason
        for dialect in ("epub2", "epub3")
        for feature, case, reason in (
            ("common", "footnote-nested", NESTED_NOTE),
            ("common", "image-alt-edge-spaces", MISSING_FILE),
            ("common", "image-alt-markup", MISSING_FILE),
            ("common", "section-div-container", DUPLICATE_SECTION_ID),
            ("common", "section-div-lifted", DUPLICATE_SECTION_ID),
            ("common", "section-div-nested-frames", DUPLICATE_SECTION_ID),
            ("common", "section-div-shallower", DUPLICATE_SECTION_ID),
            ("links", "anchor-wrap", FAILED_FETCH),
            ("links", "label-plain-text", MISSING_FILE),
            ("links", "link-empty-class", MISSING_FILE),
        )
    },
    ("epub2", "common", "delimiter-edge-unicode-space"): MARK_ELEMENT,
    ("epub2", "common", "djot-inline-classes"): MARK_ELEMENT,
    ("epub2", "common", "heading-implied-ids"): (
        "Pandoc writes two id attributes on one element, so the page is not well-formed XML."
    ),
    ("epub2", "common", "markup-after-inline-word"): MARK_ELEMENT,
    ("epub2", "common", "markup-span-neighbours"): MARK_ELEMENT,
    ("epub2", "common", "markup-whitespace-edges"): MARK_ELEMENT,
    ("epub2", "common", "ordered-alpha-cycle"): START_ATTRIBUTE,
    ("epub2", "common", "ordered-marker-width"): START_ATTRIBUTE,
    ("epub2", "common", "ordered-roman-large"): START_ATTRIBUTE,
    ("epub2", "common", "ordered-start"): START_ATTRIBUTE,
    ("epub2", "common", "quote-closing-blank-lines"): NO_ROWS,
    ("epub2", "common", "section-div-nested-caption"): BLOCK_CAPTION,
    ("epub2", "common", "span-attribute-markup"): MARK_ELEMENT,
    ("epub2", "common", "span-mark-attributes"): MARK_ELEMENT,
    ("epub2", "common", "span-mark-boundaries"): MARK_ELEMENT,
    ("epub2", "common", "span-semantic"): MARK_ELEMENT,
    ("epub2", "common", "underline-smallcaps"): U_ELEMENT,
    ("epub2", "links", "link-url-encoding"): (
        f"{MISSING_FILE} It also uses the audio and video elements, {XHTML11}."
    ),
    ("epub2", "reader-trees", "asciidoc-definition-terms"): SPAN_NAME,
    ("epub2", "reader-trees", "asciidoc-formatted-shorthand"): MARK_ELEMENT,
    ("epub2", "reader-trees", "asciidoc-heading-macro-text"): SPAN_NAME,
    ("epub2", "reader-trees", "asciidoc-images"): (
        f"{MISSING_FILE} It also puts an alt attribute on a division, {XHTML11}."
    ),
    ("epub2", "reader-trees", "asciidoc-table-block-anchors"): (
        f"Pandoc puts tfoot after tbody and a name attribute on a span, {XHTML11}."
    ),
    ("epub2", "reader-trees", "asciidoc-table-in-definition-continuation"): FOOT_AFTER_BODY,
    ("epub2", "reader-trees", "asciidoc-table-monospace-nested"): (
        f"{MISSING_FILE} It also puts tfoot after tbody, {XHTML11}."
    ),
    ("epub2", "reader-trees", "asciidoc-table-title-counters"): SPAN_NAME,
    ("epub2", "reader-trees", "asciidoc-zero-table-span"): NO_ROWS,
    ("epub2", "reader-trees", "djot-hard-break-spans"): MARK_ELEMENT,
    ("epub2", "reader-trees", "djot-mark-edge-spaces"): MARK_ELEMENT,
    ("epub2", "reader-trees", "djot-table-caption-ends"): BLOCK_CAPTION,
    ("epub2", "reader-trees", "djot-table-caption-replace"): BLOCK_CAPTION,
    ("epub2", "reader-trees", "djot-table-caption-replace-blank"): BLOCK_CAPTION,
    ("epub2", "reader-trees", "djot-table-no-columns"): NO_ROWS,
    ("epub2", "reader-trees", "docbook-inline"): U_ELEMENT,
    ("epub2", "reader-trees", "ipynb-version-three"): (
        f"Pandoc puts a language attribute on a division, {XHTML11}."
    ),
    ("epub2", "reader-trees", "jira-color-inline-multiline"): (
        f"Pandoc puts a color attribute on a span, {XHTML11}."
    ),
    ("epub2", "reader-trees", "latex-emphasis"): U_ELEMENT,
    ("epub2", "reader-trees", "org-internal-links"): (
        f"Pandoc puts a target attribute on a span, {XHTML11}."
    ),
    ("epub2", "reader-trees", "rst-math-directive-label"): (
        f"Pandoc puts a label attribute on a span, {XHTML11}."
    ),
    ("epub2", "reader-trees", "rtf-hyperlink-formatted"): U_ELEMENT,
    ("epub2", "reader-trees", "typst-content-spacing"): (
        f"{MISSING_FILE} It also uses the u element, {XHTML11}."
    ),
    ("epub2", "table", "table-caption-blocks"): f"Pandoc puts paragraphs in a caption, {XHTML11}.",
    ("epub2", "table", "table-caption-div"): f"Pandoc puts a division in a caption, {XHTML11}.",
    ("epub2", "table", "table-caption-flattened"): BLOCK_CAPTION,
    ("epub2", "table", "table-caption-note-html"): BLOCK_CAPTION,
    ("epub2", "table", "table-caption-renders-empty"): BLOCK_CAPTION,
    ("epub2", "table", "table-empty"): NO_ROWS,
    ("epub2", "table", "table-foot"): FOOT_AFTER_BODY,
    ("epub2", "table", "table-no-columns"): NO_ROWS,
    ("epub2", "table", "table-no-columns-head-row"): NO_ROWS,
    ("epub2", "table", "table-no-rows-caption"): (
        f"Pandoc puts paragraphs in a caption and writes a table without rows, {XHTML11}."
    ),
    ("epub2", "table", "table-row-heads"): FOOT_AFTER_BODY,
    ("epub2", "table", "table-row-overflow"): FOOT_AFTER_BODY,
    ("epub2", "task-list", "checkboxes"): "Pandoc uses form controls, which EPUB 2 forbids.",
}

# (case, part) -> reason.
DOCX = {
    (case, part): reason
    for case, reason in (
        ("language", "Pandoc drops the scoped language from some runs."),
        (
            "direction",
            "Pandoc drops the scoped direction from some runs, and paragraph styles where it"
            " adds bidi.",
        ),
    )
    for part in ("document", "footnotes", "comments")
}


# Mirrors DIALECT_FAMILIES in crates/carta/tests/golden_writer.rs. A writer has no snapshot for a
# case when an earlier writer of its family gives the same output.
DIALECT_FAMILIES = (
    ("html", "html4"),
    ("asciidoc", "asciidoc_legacy"),
    (
        "commonmark",
        "markdown",
        "gfm",
        "commonmark_x",
        "markdown_github",
        "markdown_mmd",
        "markdown_phpextra",
        "markdown_strict",
    ),
)


# Target names that select the same writer as another name; only that name has snapshots.
ALIASES = {"asciidoctor": "asciidoc", "docbook5": "docbook"}


def reviewed_snapshots(directory, name):
    """The snapshot of a control, or those of the earlier writers in its dialect family."""
    snapshot = directory / f"{name}.snap"
    if snapshot.exists() or not name.startswith("golden_writer__"):
        return [snapshot]
    target, _, case = name.removeprefix("golden_writer__").partition("__")
    family = next((family for family in DIALECT_FAMILIES if target in family), ())
    earlier = family[: family.index(target)] if family else ()
    return [directory / f"golden_writer__{dialect}__{case}.snap" for dialect in earlier]


# (feature, case, part) -> reason, for a part of a `corpus/ast` or `corpus/ast-ext/docx` case. Each
# case is also in CONTROL_CASES of crates/carta/tests/docx.rs, which makes its snapshot.
DOCX_CORPUS = {
    ("reader-trees", "latex-nested-tables", "document"): (
        "Pandoc writes two alignment elements in one paragraph, which the schema does not allow."
    ),
    ("common", "footnote-nested", "footnotes"): (
        f"{NESTED_NOTE} Its footnote reference then refers to a footnote that does not exist."
    ),
    ("docx", "note-comment-image", "footnotes"): (
        "Pandoc drops the text of a note that sits in a comment. Its footnote reference then"
        " refers to a footnote that does not exist."
    ),
    ("docx", "note-comment-image", "footnotes.xml.rels"): (
        "Pandoc gives the footnotes part no relationship for an image in a note, so the image"
        " reference cannot resolve and the image is lost."
    ),
    ("common", "escape-text-neighbors", "document"): (
        "Pandoc indents the text after a newline character inside a run, so the run's text gains"
        " four spaces."
    ),
    **{
        ("common", case, "numbering"): (
            "Pandoc builds numbering ids from the list start, so a negative or large start gives"
            " an abstractNumId that is not a number or an nsid that is not eight hex digits, which"
            " the schema does not allow."
        )
        for case in ("ordered-alpha-cycle", "ordered-marker-width", "ordered-roman-large")
    },
}


def epub_content(package):
    """The text that an EPUB control covers: the body of every page and the NCX table of contents."""
    content = b""
    entries = [entry for entry in package.rglob("*") if entry.suffix in (".xhtml", ".ncx")]
    for entry in sorted(entries, key=lambda entry: entry.relative_to(package).as_posix()):
        part = entry.read_bytes()
        if entry.suffix == ".xhtml":
            part = part.split(b"<body", 1)[1].split(b">\n", 1)[1].split(b"</body>", 1)[0]
        content += b"<!-- " + entry.relative_to(package).as_posix().encode() + b" -->\n" + part
    return content


def expectation(label):
    """The reviewed snapshot and the reason for a control label, or None."""
    parts = label.split("/")
    if len(parts) == 3 and parts[0] in {"reader", "reader-ext", "e2e"}:
        surface, formats, filename = parts
        stem = Path(filename).stem
        source, _, target = formats.partition("->")
        reason = READER.get((source, stem))
        if surface == "e2e" and target != "json":
            tree = f"{source}-{stem}"
            reason = WRITER.get((target, "reader-trees", tree), reason)
            return (f"golden_writer__{target}__reader-trees__{tree}", reason) if reason else None
        return (f"golden_reader__{source}__{stem}", reason) if reason else None
    if len(parts) == 4 and parts[0] == "writer":
        _, target, feature, filename = parts
        target = ALIASES.get(target, target)
        stem = Path(filename).stem
        reason = WRITER.get((target, feature, stem))
        return (f"golden_writer__{target}__{feature}__{stem}", reason) if reason else None
    if len(parts) == 3 and parts[0] == "writer-ext":
        _, spec, filename = parts
        stem = Path(filename).stem
        reason = WRITER.get((spec, "ast-ext", stem))
        return (f"golden_writer__ast-ext__{spec}__{stem}", reason) if reason else None
    if len(parts) == 4 and parts[0] == "epub":
        _, dialect, feature, stem = parts
        reason = EPUB.get((dialect, feature, stem))
        return (f"epub__{dialect}_body__{feature}__{stem}", reason) if reason else None
    if len(parts) == 4 and parts[:2] == ["docx", "docx"]:
        case, part = parts[2:]
        reason = DOCX.get((case, part))
        if reason:
            name = f"docx__docx__{case}" if part == "document" else f"docx__{case}__{part}"
            return name, reason
    if len(parts) == 4 and parts[0] == "docx":
        _, feature, case, part = parts
        reason = DOCX_CORPUS.get((feature, case, part))
        suffix = "" if part == "document" else f"__{part}"
        return (f"docx__corpus__{feature}__{case}{suffix}", reason) if reason else None
    return None


def main():
    mode, label, actual_path = sys.argv[1:]
    expected = expectation(label)
    if expected is None:
        return 2
    name, reason = expected
    root = Path(__file__).resolve().parents[2]
    actual = epub_content(Path(actual_path)) if mode == "epub" else Path(actual_path).read_bytes()
    if mode == "docx":
        actual = actual.replace(b"><", b">\n<")
    for snapshot in reviewed_snapshots(root / "crates/carta/tests/snapshots", name):
        if not snapshot.exists():
            continue
        body = snapshot.read_bytes().split(b"\n---\n", 1)[1]
        if mode == "json":
            matches = json.loads(body) == json.loads(actual)
        else:
            # Snapshots drop trailing whitespace, such as the blank line after Jira notes.
            matches = body.rstrip() == actual.rstrip()
        if matches:
            print(f"{label}: {reason} Checked {snapshot.name}.")
            return 0
    print(f"Output also differs from the reviewed snapshot: {name}.snap")
    return 1


if __name__ == "__main__":
    sys.exit(main())
