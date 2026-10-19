//! A trigger's `REFERENCING { OLD | NEW } TABLE [AS] name` items.

use alloc::string::String;
use core::fmt;

use super::quote_ident;

/// One `REFERENCING` item, as written; which are allowed is the
/// engine's to say (PostgreSQL refuses `ROW` and most combinations there).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriggerTransition {
    /// `OLD` rather than `NEW`.
    pub old: bool,
    /// `TABLE` rather than `ROW`.
    pub table: bool,
    pub name: String,
}

/// ` REFERENCING …` for a list of items, nothing for none.
pub(crate) struct Referencing<'a>(pub &'a [TriggerTransition]);

impl fmt::Display for Referencing<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.0.is_empty() {
            f.write_str(" REFERENCING")?;
        }
        for t in self.0 {
            let side = if t.old { "OLD" } else { "NEW" };
            let kind = if t.table { "TABLE" } else { "ROW" };
            write!(f, " {side} {kind} AS {}", quote_ident(&t.name))?;
        }
        Ok(())
    }
}
