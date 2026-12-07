use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use super::{SrcToken, quote_ident};

/// A written column key of `CREATE STATISTICS`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatisticsKey {
    Name(String),
    Parenthesized {
        qualifier: Vec<String>,
        name: String,
        token: SrcToken,
    },
}

impl StatisticsKey {
    #[must_use]
    pub fn column_name(&self) -> &str {
        match self {
            Self::Name(name) | Self::Parenthesized { name, .. } => name,
        }
    }

    #[must_use]
    pub fn name_component(&self) -> &str {
        match self {
            Self::Name(name) => name,
            Self::Parenthesized { .. } => "expr",
        }
    }
}

impl fmt::Display for StatisticsKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name(name) => f.write_str(&quote_ident(name)),
            Self::Parenthesized {
                qualifier, name, ..
            } => {
                f.write_str("(")?;
                for part in qualifier {
                    write!(f, "{}.", quote_ident(part))?;
                }
                write!(f, "{})", quote_ident(name))
            }
        }
    }
}
