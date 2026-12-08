//! A domain's literal DEFAULT, read as the base type when the domain is created.

use spg_sql::ast::{Expr, Literal};
use spg_storage::DataType;

use crate::{Engine, EngineError};

impl Engine {
    /// PostgreSQL 18.6 reads a quoted DEFAULT, or a cast of one, with the base type's input
    /// when `CREATE DOMAIN` runs, so `CREATE DOMAIN d AS date DEFAULT 'nope'` is refused there
    /// (22007, at the literal) rather than by the first row that takes the default. A domain
    /// over another domain, an enum or a composite type is left to its uses. A statement a log
    /// replays committed when it ran, so it is not refused here.
    pub(crate) fn read_domain_default(
        &self,
        default: Option<&Expr>,
        base: DataType,
        parent: Option<&str>,
    ) -> Result<(), EngineError> {
        if crate::replay_mode::active() {
            return Ok(());
        }
        let cat = self.active_catalog();
        let Some(e) = default.filter(|_| parent.is_none_or(|p| cat.domain_types().contains_key(p)))
        else {
            return Ok(());
        };
        fn quoted(e: &Expr) -> Option<&str> {
            match e {
                Expr::Literal(Literal::String(text)) => Some(text.as_str()),
                _ => None,
            }
        }
        let text = match e {
            Expr::Cast { expr, .. } => quoted(expr),
            e => quoted(e),
        };
        // a relative date word is read against the clock when the default is taken
        let relative = |t: &str| crate::eval::relative_dates::relative_word_target(t, base);
        if text.is_none_or(|t| relative(t).is_some()) {
            return Ok(());
        }
        let raw = crate::conversions::literal_expr_to_value_in(e.clone(), Some(cat))?;
        match crate::coerce_value(raw, base, "", 0) {
            Ok(_) => Ok(()),
            // the base type's input reads it, not its modifier: `varchar(2) DEFAULT 'abc'` and
            // `numeric(3) DEFAULT '12345'` are created
            Err(e) if beyond_modifier(&e) => Ok(()),
            Err(e) => Err(e),
        }
    }
}

/// A refusal of a value too long or too wide for the type's modifier.
fn beyond_modifier(e: &EngineError) -> bool {
    let (code, message) = crate::sqlstate::error_to_wire(e);
    code == "22001" || message.contains("numeric field overflow")
}
