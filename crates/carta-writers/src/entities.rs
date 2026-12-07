//! Decoding of HTML character references against the vendored WHATWG table.

/// The characters a named character reference (written without its `&` and `;`) stands for.
pub(crate) fn entity_value(name: &str) -> Option<&'static str> {
    let index = entity_names::ENTITIES
        .binary_search_by(|(entry, _)| entry.cmp(&name))
        .ok()?;
    entity_names::ENTITIES
        .get(index)
        .map(|(_, characters)| *characters)
}

/// Decode the character references in HTML text: numeric references, named ones, and the legacy
/// names that may drop their `;` where no letter or digit follows. An unknown reference stays as
/// written, a surrogate code point becomes U+FFFD, and one past the Unicode range becomes `?`.
pub(crate) fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(rest.get(..amp).unwrap_or_default());
        let after = rest.get(amp + 1..).unwrap_or_default();
        if let Some((characters, consumed)) = decode_reference(after) {
            out.push_str(&characters);
            rest = after.get(consumed..).unwrap_or_default();
        } else {
            out.push('&');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// The characters of the reference that `after` (the text following an `&`) opens, with the
/// length of the reference's source text.
fn decode_reference(after: &str) -> Option<(String, usize)> {
    let bytes = after.as_bytes();
    if bytes.first() == Some(&b'#') {
        let hex = matches!(bytes.get(1), Some(b'x' | b'X'));
        let start = if hex { 2 } else { 1 };
        let digits = bytes
            .iter()
            .skip(start)
            .take_while(|byte| {
                if hex {
                    byte.is_ascii_hexdigit()
                } else {
                    byte.is_ascii_digit()
                }
            })
            .count();
        if digits == 0 {
            return None;
        }
        let end = start + digits;
        let number = u32::from_str_radix(after.get(start..end)?, if hex { 16 } else { 10 }).ok();
        let character = match number {
            Some(code) if code <= u32::from(char::MAX) => {
                char::from_u32(code).unwrap_or('\u{FFFD}')
            }
            _ => '?',
        };
        let consumed = if bytes.get(end) == Some(&b';') {
            end + 1
        } else {
            end
        };
        return Some((character.to_string(), consumed));
    }
    let length = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_alphanumeric())
        .count();
    let name = after.get(..length)?;
    if bytes.get(length) == Some(&b';')
        && let Some(characters) = entity_value(name)
    {
        return Some((characters.to_owned(), length + 1));
    }
    if entity_names::LEGACY_ENTITIES.binary_search(&name).is_ok() {
        return entity_value(name).map(|characters| (characters.to_owned(), length));
    }
    None
}

mod entity_names {
    include!(concat!(env!("OUT_DIR"), "/entity_names.rs"));
}

#[cfg(test)]
mod tests {
    use super::decode_entities;

    #[test]
    fn decode_entities_reads_numeric_named_and_legacy_references() {
        assert_eq!(
            decode_entities("&#65;&#x42;&#xd800;&#x110000;"),
            "AB\u{FFFD}?"
        );
        assert_eq!(decode_entities("&notin; &copy x"), "\u{2209} \u{a9} x");
        assert_eq!(
            decode_entities("&copyx &noti &bogus; &#; a&b"),
            "&copyx &noti &bogus; &#; a&b"
        );
    }
}
