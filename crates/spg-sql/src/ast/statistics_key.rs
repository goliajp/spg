use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use super::{CastTarget, SrcToken, quote_ident};

/// A written column key of `CREATE STATISTICS`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatisticsKey {
    Name(String),
    Parenthesized {
        qualifier: Vec<String>,
        name: String,
        token: SrcToken,
    },
    Cast {
        qualifier: Vec<String>,
        name: String,
        targets: Vec<StatisticsCast>,
        precision_warnings: Vec<String>,
        column_token: SrcToken,
        token: SrcToken,
    },
}

/// A PostgreSQL scalar cast written around a statistics column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatisticsCast {
    pub target: CastTarget,
    pub spelling: String,
    /// Unqualified type identifiers can resolve through the search path.
    pub unqualified_name: Option<String>,
}

impl StatisticsKey {
    #[must_use]
    pub fn column_name(&self) -> &str {
        match self {
            Self::Name(name) | Self::Parenthesized { name, .. } | Self::Cast { name, .. } => name,
        }
    }

    #[must_use]
    pub fn name_component(&self) -> &str {
        match self {
            Self::Name(name) => name,
            Self::Parenthesized { .. } | Self::Cast { .. } => "expr",
        }
    }
}

impl fmt::Display for StatisticsKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name(name) => f.write_str(&quote_ident(name)),
            Self::Cast {
                qualifier,
                name,
                targets,
                ..
            } => {
                f.write_str("(")?;
                write_column(f, qualifier, name)?;
                for target in targets {
                    write!(f, "::{}", target.spelling)?;
                }
                f.write_str(")")
            }
            Self::Parenthesized {
                qualifier, name, ..
            } => {
                f.write_str("(")?;
                write_column(f, qualifier, name)?;
                f.write_str(")")
            }
        }
    }
}

fn write_column(f: &mut fmt::Formatter<'_>, qualifier: &[String], name: &str) -> fmt::Result {
    for part in qualifier {
        write!(f, "{}.", quote_ident(part))?;
    }
    f.write_str(&quote_ident(name))
}
