//! `CREATE CAST` and `DROP CAST`.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

/// `CREATE CAST (source AS target) …`: `function` is the name and the
/// written argument types; `method` is PG's `f` / `i` / `b`, `context` its
/// `e` / `a` / `i`.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateCastStatement {
    pub source: String,
    pub target: String,
    pub function: Option<(String, Option<Vec<String>>)>,
    pub method: u8,
    pub context: u8,
}

/// `DROP CAST [IF EXISTS] (source AS target) [CASCADE]`.
#[derive(Debug, Clone, PartialEq)]
pub struct DropCastStatement {
    pub source: String,
    pub target: String,
    pub if_exists: bool,
    pub cascade: bool,
}

impl fmt::Display for CreateCastStatement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CREATE CAST ({} AS {}) ", self.source, self.target)?;
        match (self.method, &self.function) {
            (b'f', Some((name, args))) => {
                write!(f, "WITH FUNCTION {name}")?;
                if let Some(a) = args {
                    write!(f, "({})", a.join(", "))?;
                }
            }
            (b'i', _) => f.write_str("WITH INOUT")?,
            _ => f.write_str("WITHOUT FUNCTION")?,
        }
        match self.context {
            b'a' => f.write_str(" AS ASSIGNMENT"),
            b'i' => f.write_str(" AS IMPLICIT"),
            _ => Ok(()),
        }
    }
}

impl fmt::Display for DropCastStatement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "DROP CAST {}({} AS {}){}",
            if self.if_exists { "IF EXISTS " } else { "" },
            self.source,
            self.target,
            if self.cascade { " CASCADE" } else { "" }
        )
    }
}
