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
    let detail = super::array_text::elements(text, delim).err().map_or_else(
        || "Unexpected end of input.".into(),
        |why| why.detail(delim),
    );
    alloc::format!("malformed array literal: \"{text}\" DETAIL: {detail}")
}
