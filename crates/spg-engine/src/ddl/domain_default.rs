//! A domain's literal DEFAULT, read as the base type when the domain is created.

use spg_sql::ast::{CastTarget, Expr, Literal};
use spg_storage::DataType;

use crate::{Engine, EngineError};

impl Engine {
    /// A domain's DEFAULT as it is kept, as a column's default is, which is how PG shows it.
    pub(crate) fn domain_default_text(
        &self,
        default: Option<&Expr>,
        base: DataType,
        parent: &Option<alloc::string::String>,
    ) -> Result<Option<alloc::string::String>, EngineError> {
        // a log replays the statement in the session it ran in, under that session's DateStyle,
        // so a value it read then reads the same now; one this build would refuse committed
        // when it ran, and 9.1.0 kept every default as written
        let read = if !crate::replay_mode::active() {
            self.read_domain_default(default, base, parent.as_deref())?
        } else if crate::replay_mode::older_release() {
            None
        } else {
            self.read_domain_default(default, base, parent.as_deref())
                .ok()
                .flatten()
        };
        let kept = read.as_ref().or(default);
        Ok(kept.and_then(|e| crate::default_text::deparse_default(e, base)))
    }

    /// PostgreSQL 18.6 reads a quoted DEFAULT, or a cast of one, with the base type's input
    /// when `CREATE DOMAIN` runs, so `CREATE DOMAIN d AS date DEFAULT 'nope'` is refused there
    /// (22007, at the literal) rather than by the first row that takes the default. A domain
    /// over another domain, an enum or a composite type is left to its uses. A date or
    /// timestamp comes back as the value it names, written in ISO order, which any later
    /// DateStyle reads the same.
    fn read_domain_default(
        &self,
        default: Option<&Expr>,
        base: DataType,
        parent: Option<&str>,
    ) -> Result<Option<Expr>, EngineError> {
        let cat = self.active_catalog();
        let Some(e) = default.filter(|_| parent.is_none_or(|p| cat.domain_types().contains_key(p)))
        else {
            return Ok(None);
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
            return Ok(None);
        }
        // a date is read in the session's DateStyle order, as the cast reads it
        let dated = match base {
            DataType::Date => Some(CastTarget::Date),
            DataType::Timestamp => Some(CastTarget::Timestamp),
            DataType::Timestamptz => Some(CastTarget::Timestamptz),
            _ => None,
        };
        if let Some(target) = dated {
            let cast = Expr::Cast {
                expr: alloc::boxed::Box::new(e.clone()),
                target: target.clone(),
            };
            let ctx = self.ev_ctx(&[], None);
            let row = spg_storage::Row::new(alloc::vec::Vec::new());
            let v = crate::eval::eval_expr(&cast, &row, &ctx).map_err(EngineError::Eval)?;
            let iso = match v {
                spg_storage::Value::Date(d) => crate::eval::format_date(d),
                spg_storage::Value::Timestamp(t) => crate::eval::format_timestamp(t),
                spg_storage::Value::Timestamptz(t) => crate::eval::format_timestamptz(t),
                _ => return Ok(None),
            };
            let expr = alloc::boxed::Box::new(Expr::Literal(Literal::String(iso)));
            return Ok(Some(Expr::Cast { expr, target }));
        }
        let raw = crate::conversions::literal_expr_to_value_in(e.clone(), Some(cat))?;
        match crate::coerce_value(raw, base, "", 0) {
            Ok(_) => Ok(None),
            // the base type's input reads it, not its modifier: `varchar(2) DEFAULT 'abc'` and
            // `numeric(3) DEFAULT '12345'` are created
            Err(e) if beyond_modifier(&e) => Ok(None),
            Err(e) => Err(e),
        }
    }
}

/// A refusal of a value too long or too wide for the type's modifier.
fn beyond_modifier(e: &EngineError) -> bool {
    let (code, message) = crate::sqlstate::error_to_wire(e);
    code == "22001" || message.contains("numeric field overflow")
}
