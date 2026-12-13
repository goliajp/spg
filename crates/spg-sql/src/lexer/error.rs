use alloc::string::String;
use core::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LexErrorKind {
    /// An E-string's byte escapes (`\NNN`, `\xHH`, decoded as bytes) are not valid UTF-8.
    InvalidByteSequence(u8),
    UnknownChar(char),
    UnterminatedString,
    UnterminatedQuotedIdent,
    /// `""`: PostgreSQL has no empty name
    ZeroLengthDelimitedIdent,
    UnterminatedBlockComment,
    BadNumber(String),
    /// A numeric literal followed directly by a name character (`12__34`, `123abc`).
    TrailingJunkAfterNumber(String),
    /// A radix prefix with no digits (`0x`, `0o`, `0b`): (radix name, literal).
    InvalidRadixLiteral(&'static str, String),
    InvalidUnicodeEscape,
    MalformedUnicodeStringEscape,
    InvalidUnicodeEscapeCharacter(String),
    ExpectedUnicodeEscapeString(String),
    /// A Unicode escape whose value no text holds (`\u0000`), as an `E'…'`
    /// literal wrote it; a `U&'…'` literal's is not named.
    InvalidUnicodeEscapeValue(Option<String>),
    /// A PostgreSQL operator longer than the catalog name limit.
    OperatorTooLong(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LexError {
    pub kind: LexErrorKind,
    pub pos: usize,
}

impl fmt::Display for LexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            LexErrorKind::InvalidByteSequence(b) => {
                write!(f, "invalid byte sequence for encoding \"UTF8\": 0x{b:02x}")
            }
            LexErrorKind::UnknownChar(c) => write!(f, "unknown char {c:?} at byte {}", self.pos),
            LexErrorKind::UnterminatedString => {
                write!(f, "unterminated string literal at byte {}", self.pos)
            }
            LexErrorKind::UnterminatedQuotedIdent => {
                write!(f, "unterminated quoted identifier at byte {}", self.pos)
            }
            LexErrorKind::ZeroLengthDelimitedIdent => {
                f.write_str("zero-length delimited identifier at or near \"\"\"\"")
            }
            LexErrorKind::UnterminatedBlockComment => {
                write!(f, "unterminated /* */ comment at byte {}", self.pos)
            }
            LexErrorKind::BadNumber(s) => {
                write!(f, "invalid number literal {s:?} at byte {}", self.pos)
            }
            LexErrorKind::TrailingJunkAfterNumber(s) => {
                write!(f, "trailing junk after numeric literal at or near \"{s}\"")
            }
            LexErrorKind::InvalidRadixLiteral(radix, s) => {
                write!(f, "invalid {radix} integer at or near \"{s}\"")
            }
            LexErrorKind::InvalidUnicodeEscape => {
                write!(f, "invalid Unicode escape at byte {}", self.pos)
            }
            LexErrorKind::MalformedUnicodeStringEscape => f.write_str(
                "invalid Unicode escape\nHINT:  Unicode escapes must be \\XXXX or \\+XXXXXX.",
            ),
            LexErrorKind::InvalidUnicodeEscapeCharacter(found) => {
                write!(f, "invalid Unicode escape character at or near \"{found}\"")
            }
            LexErrorKind::ExpectedUnicodeEscapeString(found) => {
                let msg = "UESCAPE must be followed by a simple string literal";
                if found.is_empty() {
                    write!(f, "{msg} at end of input")
                } else {
                    write!(f, "{msg} at or near \"{found}\"")
                }
            }
            LexErrorKind::InvalidUnicodeEscapeValue(Some(w)) => {
                write!(f, "invalid Unicode escape value at or near \"{w}\"")
            }
            LexErrorKind::InvalidUnicodeEscapeValue(None) => {
                f.write_str("invalid Unicode escape value")
            }
            LexErrorKind::OperatorTooLong(op) => {
                write!(f, "operator too long at or near \"{op}\"")
            }
        }
    }
}
