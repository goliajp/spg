//! `REPLICA IDENTITY`: what names a row of a table to a logical decoder.

use core::fmt;

/// `pg_class.relreplident`: the primary key, every column, nothing, or the
/// columns of a unique index.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum ReplicaIdentity {
    #[default]
    Default,
    Full,
    Nothing,
    Index(alloc::string::String),
}

impl ReplicaIdentity {
    /// The `relreplident` letter.
    #[must_use]
    pub fn letter(&self) -> &'static str {
        match self {
            Self::Default => "d",
            Self::Full => "f",
            Self::Nothing => "n",
            Self::Index(_) => "i",
        }
    }
}

impl fmt::Display for ReplicaIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Default => f.write_str("DEFAULT"),
            Self::Full => f.write_str("FULL"),
            Self::Nothing => f.write_str("NOTHING"),
            Self::Index(i) => write!(f, "USING INDEX {i}"),
        }
    }
}
