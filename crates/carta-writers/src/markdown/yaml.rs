//! Serialization of document metadata to a YAML title block.

use std::borrow::Cow;

use carta_ast::{Document, MetaValue};
use carta_core::{Result, Writer, WriterOptions, meta_string_inlines};

/// Serialize document metadata as a sorted-key YAML block delimited by `---` lines, or `None` when
/// there is no metadata. Scalars render through `writer` so inline markup survives; block values
/// become literal block scalars; sequences and maps nest by indentation. Keys emit in the map's
/// sorted order, and a key whose text or list holds nothing is left out.
pub(super) fn yaml_metadata_block(
    writer: &dyn Writer,
    document: &Document,
    options: &WriterOptions,
) -> Result<Option<String>> {
    if document.meta.is_empty() {
        return Ok(None);
    }
    let mut out = String::from("---\n");
    for (key, value) in &document.meta {
        if !is_left_out(value) {
            out.push_str(&yaml_field(writer, key, value, options)?);
            out.push('\n');
        }
    }
    out.push_str("---");
    Ok(Some(out))
}

/// Whether a map leaves out a field holding `value`: text, blocks, or a list with nothing in it.
fn is_left_out(value: &MetaValue) -> bool {
    match value {
        MetaValue::MetaString(text) => text.is_empty(),
        MetaValue::MetaInlines(inlines) => inlines.is_empty(),
        MetaValue::MetaBlocks(blocks) => blocks.is_empty(),
        MetaValue::MetaList(items) => items.is_empty(),
        MetaValue::MetaBool(_) | MetaValue::MetaMap(_) => false,
    }
}

/// One `key: value` field, with any nested lines indented relative to the key.
fn yaml_field(
    writer: &dyn Writer,
    key: &str,
    value: &MetaValue,
    options: &WriterOptions,
) -> Result<String> {
    let text = yaml_value(writer, value, options)?;
    Ok(match value {
        MetaValue::MetaMap(map) if map.is_empty() => format!("{key}: {{}}"),
        MetaValue::MetaMap(_) if text.is_empty() => format!("{key}:"),
        MetaValue::MetaMap(_) => format!("{key}:\n{}", hang("  ", &text)),
        MetaValue::MetaList(_) => format!("{key}:\n{text}"),
        _ => format!("{key}: {text}"),
    })
}

/// A value as it reads after a `- ` or `key: ` lead, its continuation lines indented relative to
/// that lead. A value holding nothing reads as empty.
fn yaml_value(writer: &dyn Writer, value: &MetaValue, options: &WriterOptions) -> Result<String> {
    Ok(match value {
        MetaValue::MetaBool(flag) => flag.to_string(),
        MetaValue::MetaString(text) => {
            yaml_scalar(&writer.render_meta_inlines(&meta_string_inlines(text), options)?)
        }
        MetaValue::MetaInlines(inlines) => {
            yaml_scalar(&writer.render_meta_inlines(inlines, options)?)
        }
        MetaValue::MetaBlocks(blocks) if blocks.is_empty() => String::new(),
        MetaValue::MetaBlocks(blocks) => yaml_literal(&writer.render_meta_blocks(blocks, options)?),
        MetaValue::MetaList(items) => {
            let mut entries = Vec::with_capacity(items.len());
            for item in items {
                let text = yaml_value(writer, item, options)?;
                // A literal block scalar indents its lines from the dash, not from the `|`.
                entries.push(if text.starts_with('|') {
                    format!("- {text}")
                } else {
                    hang("- ", &text)
                });
            }
            entries.join("\n")
        }
        MetaValue::MetaMap(map) => {
            let mut fields = Vec::with_capacity(map.len());
            for (key, item) in map.iter().filter(|(_, item)| !is_left_out(item)) {
                fields.push(yaml_field(writer, key, item, options)?);
            }
            fields.join("\n")
        }
    })
}

/// Render a scalar: a literal block scalar when it spans lines, otherwise flow text.
fn yaml_scalar(scalar: &str) -> String {
    if scalar.contains('\n') {
        yaml_literal(scalar)
    } else if scalar.is_empty() {
        String::new()
    } else {
        yaml_inline_scalar(scalar).into_owned()
    }
}

/// A literal block scalar: the `|` indicator, then each line of `text` indented two spaces.
fn yaml_literal(text: &str) -> String {
    let mut literal = String::from("|");
    for line in text.lines() {
        literal.push('\n');
        if !line.is_empty() {
            literal.push_str("  ");
            literal.push_str(line);
        }
    }
    literal
}

/// `text` after `lead` on its first line, its other non-blank lines indented to the lead's width.
fn hang(lead: &str, text: &str) -> String {
    let indent = " ".repeat(lead.len());
    let mut lines = text.split('\n');
    let mut out = format!("{lead}{}", lines.next().unwrap_or_default());
    for line in lines {
        out.push('\n');
        if !line.is_empty() {
            out.push_str(&indent);
            out.push_str(line);
        }
    }
    out
}

/// Render a single-line scalar as YAML flow text: a double-quoted string when a plain scalar would be
/// reparsed as something other than its text, otherwise the text verbatim.
pub(super) fn yaml_inline_scalar(scalar: &str) -> Cow<'_, str> {
    if yaml_needs_quoting(scalar) {
        Cow::Owned(yaml_quote(scalar))
    } else {
        Cow::Borrowed(scalar)
    }
}

/// Whether a single-line scalar must be double-quoted to round-trip as itself. An empty string,
/// surrounding spaces, an embedded colon or ` #` comment opener, a leading YAML indicator character,
/// or a word YAML reads as a boolean or null all force quoting.
pub(super) fn yaml_needs_quoting(scalar: &str) -> bool {
    if scalar.is_empty() || scalar.starts_with(' ') || scalar.ends_with(' ') {
        return true;
    }
    if scalar.contains(':') || scalar.contains(" #") {
        return true;
    }
    if scalar
        .chars()
        .next()
        .is_some_and(|first| "-?,[]{}#&*!|>'\"%@`".contains(first))
    {
        return true;
    }
    matches!(
        scalar.to_ascii_lowercase().as_str(),
        "true" | "false" | "yes" | "no" | "on" | "off" | "null"
    )
}

/// Double-quote a scalar, escaping backslashes and quotes so it parses back to the same text.
fn yaml_quote(scalar: &str) -> String {
    let mut quoted = String::with_capacity(scalar.len() + 2);
    quoted.push('"');
    for ch in scalar.chars() {
        match ch {
            '\\' => quoted.push_str("\\\\"),
            '"' => quoted.push_str("\\\""),
            _ => quoted.push(ch),
        }
    }
    quoted.push('"');
    quoted
}
