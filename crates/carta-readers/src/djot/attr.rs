//! Attribute syntax `{#id .class key=value %comment%}` shared by block and inline parsing.

use std::collections::BTreeSet;

use carta_ast::{Attr, Text};

/// Ordered attribute pairs as written, before conversion to an [`Attr`].
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Attributes(Vec<(String, String)>);

/// Result of scanning an attribute that starts at `{`.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Scan {
    /// A valid attribute ending after the returned byte length.
    Complete(Attributes, usize),
    /// The text ended before the closing brace without an error.
    Unterminated,
    /// The text is not an attribute.
    Invalid,
}

impl Attributes {
    /// Records one pair: `id` replaces, `class` appends, any other key moves to the end.
    pub(super) fn set(&mut self, key: &str, value: String) {
        if key == "class"
            && let Some((_, existing)) = self.0.iter_mut().find(|(name, _)| name == "class")
        {
            existing.push(' ');
            existing.push_str(&value);
            return;
        }
        self.0.retain(|(name, _)| name != key);
        self.0.push((key.to_owned(), value));
    }

    /// Appends every pair of `other` in order, as `set` would one by one.
    pub(super) fn extend(&mut self, other: Attributes) {
        // Keys are unique within each value, so one pass replaces them all.
        let replaced: BTreeSet<String> = other
            .0
            .iter()
            .filter(|(key, _)| key != "class")
            .map(|(key, _)| key.clone())
            .collect();
        self.0.retain(|(key, _)| !replaced.contains(key));
        for (key, value) in other.0 {
            if key == "class"
                && let Some((_, existing)) = self.0.iter_mut().find(|(name, _)| name == "class")
            {
                existing.push(' ');
                existing.push_str(&value);
            } else {
                self.0.push((key, value));
            }
        }
    }

    /// The identifier, if one was set; an explicitly empty one counts.
    pub(super) fn id(&self) -> Option<&str> {
        self.0
            .iter()
            .find(|(key, _)| key == "id")
            .map(|(_, value)| value.as_str())
    }

    /// Whether no pair was recorded.
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Converts to an [`Attr`]: the class string stays one entry, other keys keep their order.
    pub(super) fn to_attr(&self) -> Attr {
        let mut attr = Attr::default();
        for (key, value) in &self.0 {
            match key.as_str() {
                "id" => attr.id = Text::from(value.as_str()),
                "class" => attr.classes = vec![Text::from(value.as_str())],
                _ => attr
                    .attributes
                    .push((Text::from(key.as_str()), Text::from(value.as_str()))),
            }
        }
        attr
    }
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n')
}

fn is_key_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b':' | b'-')
}

/// Bytes that end or invalidate an id or class name; every non-ASCII character is a name character.
fn is_name_byte(byte: u8) -> bool {
    !is_space(byte)
        && !matches!(
            byte,
            b'!' | b'"'
                | b'&'
                | b'\''
                | b'('
                | b')'
                | b'*'
                | b','
                | b'/'
                | b';'
                | b'?'
                | b'@'
                | b'['
                | b'\\'
                | b']'
                | b'{'
                | b'}'
                | b'.'
                | b'#'
                | b'%'
        )
}

/// Whether a token may start right after a name or value.
fn ends_token(byte: Option<u8>) -> bool {
    byte.is_none_or(|byte| is_space(byte) || matches!(byte, b'}' | b'.' | b'#' | b'%'))
}

/// Scans an attribute; `text` must start with `{`.
pub(super) fn scan(text: &str) -> Scan {
    let bytes = text.as_bytes();
    let mut attributes = Attributes::default();
    let mut position = 1;
    loop {
        let Some(&byte) = bytes.get(position) else {
            return Scan::Unterminated;
        };
        match byte {
            b'}' => return Scan::Complete(attributes, position + 1),
            _ if is_space(byte) => position += 1,
            b'%' => {
                position += 1;
                loop {
                    match bytes.get(position) {
                        None => return Scan::Unterminated,
                        Some(b'%') => {
                            position += 1;
                            break;
                        }
                        Some(b'}') => return Scan::Complete(attributes, position + 1),
                        Some(_) => position += 1,
                    }
                }
            }
            b'#' | b'.' => {
                let start = position + 1;
                let length = bytes
                    .get(start..)
                    .unwrap_or_default()
                    .iter()
                    .take_while(|&&byte| is_name_byte(byte))
                    .count();
                let end = start + length;
                if length == 0 || !ends_token(bytes.get(end).copied()) {
                    return invalid_or_unterminated(bytes, end);
                }
                let Some(name) = text.get(start..end) else {
                    return Scan::Invalid;
                };
                let key = if byte == b'#' { "id" } else { "class" };
                attributes.set(key, name.to_owned());
                position = end;
            }
            _ if is_key_char(byte) => {
                let length = bytes
                    .get(position..)
                    .unwrap_or_default()
                    .iter()
                    .take_while(|&&byte| is_key_char(byte))
                    .count();
                let Some(key) = text.get(position..position + length) else {
                    return Scan::Invalid;
                };
                position += length;
                match bytes.get(position) {
                    None => return Scan::Unterminated,
                    Some(b'=') => position += 1,
                    Some(_) => return Scan::Invalid,
                }
                let (value, end) = match bytes.get(position) {
                    None => return Scan::Unterminated,
                    Some(b'"') => match quoted_value(text, position + 1) {
                        Some(found) => found,
                        None => return Scan::Unterminated,
                    },
                    Some(_) => {
                        let length = bytes
                            .get(position..)
                            .unwrap_or_default()
                            .iter()
                            .take_while(|&&byte| is_key_char(byte))
                            .count();
                        let end = position + length;
                        if length == 0 || !ends_token(bytes.get(end).copied()) {
                            return invalid_or_unterminated(bytes, end);
                        }
                        let Some(value) = text.get(position..end) else {
                            return Scan::Invalid;
                        };
                        (value.to_owned(), end)
                    }
                };
                attributes.set(key, value);
                position = end;
            }
            _ => return Scan::Invalid,
        }
    }
}

fn invalid_or_unterminated(bytes: &[u8], end: usize) -> Scan {
    if end >= bytes.len() {
        Scan::Unterminated
    } else {
        Scan::Invalid
    }
}

/// Reads a quoted value starting after its opening quote; returns the value and the end offset.
fn quoted_value(text: &str, start: usize) -> Option<(String, usize)> {
    let mut value = String::new();
    let mut characters = text.get(start..)?.char_indices().peekable();
    // The value is a source chunk of its own, so it drops one leading byte order mark.
    characters.next_if(|(_, character)| *character == '\u{feff}');
    let mut pending_space = false;
    while let Some((offset, character)) = characters.next() {
        match character {
            '"' => {
                if pending_space {
                    value.push(' ');
                }
                return Some((value, start + offset + 1));
            }
            ' ' | '\t' | '\n' => pending_space = true,
            _ => {
                if pending_space {
                    value.push(' ');
                    pending_space = false;
                }
                if character == '\\' {
                    value.push(characters.next()?.1);
                } else {
                    value.push(character);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{Scan, scan};

    fn attr_of(text: &str) -> Option<carta_ast::Attr> {
        match scan(text) {
            Scan::Complete(attributes, _) => Some(attributes.to_attr()),
            _ => None,
        }
    }

    #[test]
    fn classes_join_into_one_entry_and_keys_move_to_the_end() {
        let attr = attr_of("{.c a=1 class=\"x  y\" z=2 a=3}").unwrap();
        assert_eq!(attr.classes, ["c x y"]);
        assert_eq!(
            attr.attributes,
            [("z".into(), "2".into()), ("a".into(), "3".into())]
        );
    }

    #[test]
    fn extend_replaces_keys_and_appends_classes_in_place() {
        let Scan::Complete(mut attributes, _) = scan("{#i z=0 .a k=1 m=2}") else {
            panic!("valid attribute");
        };
        let Scan::Complete(other, _) = scan("{k=3 .b #j n=4}") else {
            panic!("valid attribute");
        };
        attributes.extend(other);
        let attr = attributes.to_attr();
        assert_eq!((attr.id.as_str(), attr.classes), ("j", vec!["a b".into()]));
        assert_eq!(
            attr.attributes,
            [
                ("z".into(), "0".into()),
                ("m".into(), "2".into()),
                ("k".into(), "3".into()),
                ("n".into(), "4".into())
            ]
        );
    }

    #[test]
    fn quoted_values_collapse_whitespace_and_unescape() {
        let attr = attr_of("{k=\"  a\n   b\\\"c \"}").unwrap();
        assert_eq!(attr.attributes, [("k".into(), " a b\"c ".into())]);
    }

    #[test]
    fn names_accept_non_ascii_and_values_need_a_delimiter() {
        let attr = attr_of("{.ö #a«}").unwrap();
        assert_eq!((attr.id.as_str(), attr.classes), ("a«", vec!["ö".into()]));
        assert_eq!(scan("{k=1/2}"), Scan::Invalid);
        assert_eq!(scan("{.c\n .d"), Scan::Unterminated);
        assert_eq!(attr_of("{k=a.b}").unwrap().classes, ["b"]);
        assert!(matches!(scan("{.d % c } %}"), Scan::Complete(_, 9)));
    }
}
