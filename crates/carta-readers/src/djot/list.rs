//! Ordered list enumerators, including the roman/alpha ambiguity of letters like `i` or `v`.

/// Roman numeral groups in the order they may appear, with whether each may repeat.
const ROMAN_GROUPS: [(&str, i64, bool); 13] = [
    ("m", 1000, true),
    ("cm", 900, false),
    ("d", 500, false),
    ("cd", 400, false),
    ("c", 100, true),
    ("xc", 90, false),
    ("l", 50, false),
    ("xl", 40, false),
    ("x", 10, true),
    ("ix", 9, false),
    ("v", 5, false),
    ("iv", 4, false),
    ("i", 1, true),
];

/// Value of a lowercase roman numeral; groups are additive, so `iiii` and `viv` are valid.
pub(super) fn roman_value(text: &str) -> Option<i64> {
    if text.is_empty() {
        return None;
    }
    let mut rest = text;
    let mut value: i64 = 0;
    for (group, group_value, repeats) in ROMAN_GROUPS {
        while let Some(after) = rest.strip_prefix(group) {
            rest = after;
            value = value.wrapping_add(group_value);
            if !repeats {
                break;
            }
        }
    }
    rest.is_empty().then_some(value)
}

/// The letter whose alphabetic reading competes with a roman value, if any.
pub(super) fn ambiguous_letter(value: i64) -> Option<char> {
    match value {
        1 => Some('i'),
        5 => Some('v'),
        10 => Some('x'),
        50 => Some('l'),
        100 => Some('c'),
        500 => Some('d'),
        1000 => Some('m'),
        _ => None,
    }
}

/// How an ordered marker closes its enumerator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Delimiter {
    /// `1.`
    Period,
    /// `1)`
    OneParen,
    /// `(1)`
    TwoParens,
}

/// Enumerator style; indexes [`Enumerator::values`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Style {
    Decimal = 0,
    LowerRoman = 1,
    UpperRoman = 2,
    LowerAlpha = 3,
    UpperAlpha = 4,
}

const STYLES: [Style; 5] = [
    Style::Decimal,
    Style::LowerRoman,
    Style::UpperRoman,
    Style::LowerAlpha,
    Style::UpperAlpha,
];

/// The readings an ordered marker still admits, with the value under each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Enumerator {
    pub(super) delimiter: Delimiter,
    values: [Option<i64>; 5],
}

impl Enumerator {
    /// Narrows to the readings shared with `next`; `None` when nothing is shared.
    pub(super) fn narrowed(self, next: &Enumerator) -> Option<Enumerator> {
        if self.delimiter != next.delimiter {
            return None;
        }
        let mut values = [None; 5];
        for ((slot, mine), theirs) in values.iter_mut().zip(self.values).zip(next.values) {
            if theirs.is_some() {
                *slot = mine;
            }
        }
        values.iter().any(Option::is_some).then_some(Enumerator {
            delimiter: self.delimiter,
            values,
        })
    }

    /// The final style and start number: an unresolved roman/alpha choice is roman only for one.
    pub(super) fn resolve(&self) -> (Style, i64) {
        let value = |style: Style| self.values.get(style as usize).copied().flatten();
        for (roman, alpha) in [
            (Style::LowerRoman, Style::LowerAlpha),
            (Style::UpperRoman, Style::UpperAlpha),
        ] {
            if let (Some(numeral), Some(letter)) = (value(roman), value(alpha)) {
                return if numeral == 1 {
                    (roman, numeral)
                } else {
                    (alpha, letter)
                };
            }
        }
        STYLES
            .into_iter()
            .find_map(|style| value(style).map(|start| (style, start)))
            .unwrap_or((Style::Decimal, 1))
    }
}

/// A list item marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Marker {
    /// `-`, `+` or `*`.
    Bullet(u8),
    /// Any bullet followed by `[ ]` or `[x]`; the flag tells whether it is checked.
    Task(bool),
    /// An enumerator such as `1.`, `a)` or `(iv)`.
    Ordered(Enumerator),
    /// `:` of a definition list item.
    Definition,
}

impl Marker {
    /// Whether an item with `next` may join a list whose items so far used `self`.
    pub(super) fn joins(&self, next: &Marker) -> Option<Marker> {
        match (self, next) {
            (Marker::Bullet(a), Marker::Bullet(b)) if a == b => Some(*self),
            (Marker::Task(_), Marker::Task(_)) | (Marker::Definition, Marker::Definition) => {
                Some(*self)
            }
            (Marker::Ordered(list), Marker::Ordered(item)) => {
                list.narrowed(item).map(Marker::Ordered)
            }
            _ => None,
        }
    }
}

fn space_or_end(rest: &[u8]) -> Option<usize> {
    match rest.first() {
        None => Some(0),
        Some(b' ' | b'\t') => Some(1),
        Some(_) => None,
    }
}

/// Parses a marker at the start of `text`, returning it and the bytes it covers
/// (including one following space or tab).
pub(super) fn parse_marker(text: &str) -> Option<(Marker, usize)> {
    let bytes = text.as_bytes();
    let first = *bytes.first()?;
    let after = bytes.get(1..)?;
    if matches!(first, b'-' | b'+' | b'*') {
        let gap = space_or_end(after)?;
        if gap == 1 {
            let spaces = after
                .iter()
                .take_while(|byte| matches!(byte, b' ' | b'\t'))
                .count();
            let task = after.get(spaces..spaces + 3).and_then(|body| match body {
                b"[ ]" => Some(false),
                b"[x]" | b"[X]" => Some(true),
                _ => None,
            });
            if let Some(checked) = task
                && let Some(tail) = space_or_end(after.get(spaces + 3..).unwrap_or_default())
            {
                return Some((Marker::Task(checked), spaces + 4 + tail));
            }
        }
        return Some((Marker::Bullet(first), 1 + gap));
    }
    if first == b':' {
        return Some((Marker::Definition, 1 + space_or_end(after)?));
    }
    let (open, body_start) = if first == b'(' { (true, 1) } else { (false, 0) };
    let body_length = bytes
        .get(body_start..)?
        .iter()
        .take_while(|byte| byte.is_ascii_alphanumeric())
        .count();
    let body = text.get(body_start..body_start + body_length)?;
    let close = *bytes.get(body_start + body_length)?;
    let delimiter = match (open, close) {
        (true, b')') => Delimiter::TwoParens,
        (false, b')') => Delimiter::OneParen,
        (false, b'.') => Delimiter::Period,
        _ => return None,
    };
    let end = body_start + body_length + 1;
    let gap = space_or_end(bytes.get(end..)?)?;
    let values = enumerator_values(body)?;
    Some((Marker::Ordered(Enumerator { delimiter, values }), end + gap))
}

fn enumerator_values(body: &str) -> Option<[Option<i64>; 5]> {
    let mut values = [None; 5];
    if !body.is_empty() && body.bytes().all(|byte| byte.is_ascii_digit()) {
        let number = body.bytes().fold(0_i64, |total, digit| {
            total.wrapping_mul(10).wrapping_add(i64::from(digit - b'0'))
        });
        return Some([Some(number), None, None, None, None]);
    }
    let upper = body.bytes().all(|byte| byte.is_ascii_uppercase());
    if !upper && !body.bytes().all(|byte| byte.is_ascii_lowercase()) {
        return None;
    }
    let (roman_slot, alpha_slot) = if upper {
        (Style::UpperRoman as usize, Style::UpperAlpha as usize)
    } else {
        (Style::LowerRoman as usize, Style::LowerAlpha as usize)
    };
    let lower = body.to_ascii_lowercase();
    let roman = roman_value(&lower);
    let mut letter = None;
    if let Some(numeral) = roman {
        *values.get_mut(roman_slot)? = Some(numeral);
        letter = ambiguous_letter(numeral);
    }
    if let [single] = lower.as_bytes() {
        letter = Some(char::from(*single));
    }
    if let Some(letter) = letter {
        *values.get_mut(alpha_slot)? = Some(i64::from(u32::from(letter) - u32::from('a') + 1));
    }
    values.iter().any(Option::is_some).then_some(values)
}

#[cfg(test)]
mod tests {
    use super::roman_value;

    #[test]
    fn roman_groups_are_additive_and_ordered() {
        let valid = [
            ("iiii", 4),
            ("iiiii", 5),
            ("viv", 9),
            ("ivi", 5),
            ("mcmc", 2000),
            ("dcd", 900),
            ("cdxliv", 444),
            ("lxxxxx", 100),
        ];
        for (text, value) in valid {
            assert_eq!(roman_value(text), Some(value), "{text}");
        }
        for text in [
            "il", "xm", "vx", "iix", "vv", "lc", "dm", "iiv", "ic", "cmcm", "",
        ] {
            assert_eq!(roman_value(text), None, "{text}");
        }
    }
}
