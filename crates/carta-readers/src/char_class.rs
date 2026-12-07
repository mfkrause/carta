//! Unicode character classes shared by the readers.

use unicode_general_category::GeneralCategory::{DecimalNumber, LetterNumber, OtherNumber};
use unicode_general_category::get_general_category;

/// Whether `character` separates words: ASCII whitespace or a Unicode space separator, but not
/// NEL or a line or paragraph separator.
pub(crate) fn is_space(character: char) -> bool {
    matches!(
        character,
        '\t'..='\r'
            | ' '
            | '\u{00a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
    )
}

/// Whether `character` is a Unicode letter or number by general category.
pub(crate) fn is_letter_or_number(character: char) -> bool {
    carta_ast::is_letter(character)
        || matches!(
            get_general_category(character),
            DecimalNumber | LetterNumber | OtherNumber
        )
}
