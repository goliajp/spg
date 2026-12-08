//! A PostgreSQL timestamp column type written with more fractional digits
//! than the type keeps.

use alloc::string::String;

/// The warning such a column declaration raises, and where its type name
/// is written. PostgreSQL 18.6 keeps precision 6 and warns
/// `TIMESTAMP(7) precision reduced to maximum allowed, 6` (22023) when the
/// statement runs, not when it is parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrecisionWarning {
    pub message: String,
    /// The token the type name starts at, in the statement text it was parsed from.
    pub token: usize,
    /// The 1-based character position of that token, once the parser that read the whole
    /// statement text has placed it.
    pub position: Option<usize>,
}
