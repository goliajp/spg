//! A call's name in lower case. The parser folds an unquoted name, so a
//! check that runs for every row finds it lowercase and copies nothing.

use alloc::borrow::Cow;

pub(super) fn lowered(name: &str) -> Cow<'_, str> {
    if name.bytes().any(|b| b.is_ascii_uppercase()) {
        Cow::Owned(name.to_ascii_lowercase())
    } else {
        Cow::Borrowed(name)
    }
}
