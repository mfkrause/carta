//! Emoji shortcodes, generated from the vendored `data/emoji.json` and sorted for binary search.

include!(concat!(env!("OUT_DIR"), "/emoji_table.rs"));

/// The unicode string for `name`, or `None` when the name is not a known shortcode.
#[cfg(any(feature = "commonmark", feature = "djot"))]
pub(crate) fn lookup(name: &str) -> Option<&'static str> {
    EMOJI
        .binary_search_by(|(key, _)| (*key).cmp(name))
        .ok()
        .and_then(|index| EMOJI.get(index))
        .map(|(_, value)| *value)
}

/// The shortname for the emoji that begins `text`, with the number of bytes it spans, or `None`
/// when no emoji is a prefix of `text`. The longest emoji wins; an emoji with several shortnames
/// takes its last one.
#[cfg(any(
    feature = "commonmark",
    feature = "html",
    feature = "latex",
    feature = "mediawiki"
))]
pub(crate) fn alias_at(text: &str) -> Option<(&'static str, usize)> {
    // Every emoji has a non-ASCII byte among its first two (keycaps start with an ASCII digit).
    if text.bytes().take(2).all(|byte| byte.is_ascii()) {
        return None;
    }
    text.char_indices()
        .skip(1)
        .map(|(end, _)| end)
        .chain(std::iter::once(text.len()))
        .take_while(|&end| end <= LONGEST_EMOJI)
        .filter_map(|end| {
            let prefix = text.get(..end)?;
            let index = EMOJI_NAMES
                .binary_search_by(|(emoji, _)| (*emoji).cmp(prefix))
                .ok()?;
            EMOJI_NAMES.get(index).map(|(_, name)| (*name, end))
        })
        .last()
}

/// Replace recognized emoji sequences with their shortnames.
#[cfg(any(
    feature = "commonmark",
    feature = "html",
    feature = "latex",
    feature = "mediawiki"
))]
pub(crate) fn to_aliases(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        if let Some((alias, len)) = alias_at(rest) {
            out.push_str(alias);
            rest = rest.get(len..).unwrap_or("");
        } else if let Some(ch) = rest.chars().next() {
            out.push(ch);
            rest = rest.get(ch.len_utf8()..).unwrap_or("");
        } else {
            break;
        }
    }
    out
}

#[cfg(all(test, feature = "commonmark"))]
mod tests {
    use super::{alias_at, to_aliases};

    #[test]
    fn longest_emoji_and_last_name_win() {
        assert_eq!(
            alias_at("\u{1f469}\u{200d}\u{1f4bb}!"),
            Some(("woman_technologist", 11))
        );
        assert_eq!(alias_at("\u{1f469}!"), Some(("woman", 4)));
        assert_eq!(alias_at("\u{1f44d}"), Some(("thumbsup", 4)));
        assert_eq!(to_aliases("a1\u{fe0f}\u{20e3}b12"), "aoneb12");
    }
}
