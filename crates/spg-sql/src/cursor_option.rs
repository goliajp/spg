//! The options of `DECLARE … CURSOR`.

use core::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorOption {
    Binary,
    Asensitive,
    Insensitive,
    Scroll,
    NoScroll,
}

impl CursorOption {
    /// The option the word `w` is, `NO` aside.
    pub(crate) fn of_word(w: &str) -> Option<Self> {
        [
            Self::Binary,
            Self::Asensitive,
            Self::Insensitive,
            Self::Scroll,
        ]
        .into_iter()
        .find(|o| o.words().eq_ignore_ascii_case(w))
    }

    const fn words(self) -> &'static str {
        match self {
            Self::Binary => "BINARY",
            Self::Asensitive => "ASENSITIVE",
            Self::Insensitive => "INSENSITIVE",
            Self::Scroll => "SCROLL",
            Self::NoScroll => "NO SCROLL",
        }
    }
}

impl fmt::Display for CursorOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.words())
    }
}
