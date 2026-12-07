//! A `$`-delimited template engine over [`Value`] contexts.
//!
//! Supports variables, conditionals, loops, pipes, and partials. The caller resolves partials.

mod node;
mod parse;
mod pipe;
mod render;
mod slot;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fmt;

pub use node::Template;

use crate::BodyOpening;

/// A value a template can interpolate. Maps are ordered, so iteration and `pairs` are deterministic
/// and key-sorted.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// A string, inserted as-is.
    Str(String),
    /// Rendered blocks, inserted as their text and laid out against the template text around them
    /// as `layout` says. The case-mapping pipes and those passing a value through keep the layout;
    /// every other pipe gives a plain string.
    Blocks {
        /// The rendered text.
        text: String,
        /// How the text meets the template text around it.
        layout: BodyOpening,
    },
    /// A sequence; iterated by `$for$`, concatenated (no separator) when interpolated directly,
    /// then ending as its last non-empty element does.
    List(Vec<Value>),
    /// A keyed record; fields reached with `$x.field$`, enumerated with the `pairs` pipe.
    Map(BTreeMap<String, Value>),
    /// A boolean; renders bare as `true`/`false`, and is the one non-empty value that is still falsy
    /// (when `false`) in a conditional.
    Bool(bool),
}

impl Value {
    /// Build a map value from string key/value pairs.
    #[must_use]
    pub fn map(entries: impl IntoIterator<Item = (String, Value)>) -> Value {
        Value::Map(entries.into_iter().collect())
    }

    /// Whether this value is true in a conditional. An empty string and a list with no truthy
    /// element are false; a map is true by mere presence; a `Bool` follows its flag.
    #[must_use]
    pub fn is_truthy(&self) -> bool {
        match self {
            Value::Str(s) | Value::Blocks { text: s, .. } => !s.is_empty(),
            Value::List(items) => items.iter().any(Value::is_truthy),
            Value::Map(_) => true,
            Value::Bool(b) => *b,
        }
    }
}

/// A template that could not be processed: either a parse failure (an unterminated directive, an
/// unmatched `$if$`/`$for$`, an unknown pipe, …) or a render failure (a referenced partial that
/// cannot be resolved).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateError {
    message: String,
}

impl TemplateError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for TemplateError {}
