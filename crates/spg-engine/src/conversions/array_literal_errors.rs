//! PG's DETAIL for text that will not become an array.

/// PG's message for a literal that will not become an array, DETAIL and all:
///
/// | literal | DETAIL |
/// |---|---|
/// | `abc` | `Array value must start with "{" or dimension information.` |
/// | `{1,2` | `Unexpected end of input.` |
/// | `{1,2}}` · `{1,2}x` | `Junk after closing right brace.` |
/// | `{1,}` | `Unexpected "}" character.` |
///
/// An element that fails to convert reports its own type's input error.
#[must_use]
pub(crate) fn malformed_array_literal(text: &str) -> alloc::string::String {
    malformed_array_literal_with(text, b',')
}

/// The same for an array whose elements are apart by `delim`.
pub(crate) fn malformed_array_literal_with(text: &str, delim: u8) -> alloc::string::String {
    // as the reader found it; text it reads whole fails for no reason it can say
    let why = match super::array_text::elements(text, delim).err() {
        Some(super::array_text::Malformed::Nested) => Some(super::nested_text::why(text, delim)),
        why => why,
    };
    if matches!(why, Some(super::array_text::Malformed::Deep)) {
        return crate::array_shape::TOO_DEEP.into();
    }
    let detail = why.map_or_else(
        || "Unexpected end of input.".into(),
        |why| why.detail(delim),
    );
    alloc::format!("malformed array literal: \"{text}\" DETAIL: {detail}")
}
