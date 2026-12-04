//! MySQL's `sql_select_limit`, and the variable references a MySQL `SET`
//! takes as its value.
//!
//! Measured on MySQL 9.7.4: `sql_select_limit` is the most rows a
//! top-level SELECT (or TABLE / VALUES, or a UNION as a whole) sends to
//! the client when it has no LIMIT of its own. An explicit LIMIT wins,
//! even a larger one; subqueries, derived tables, `INSERT … SELECT` and
//! `CREATE TABLE … SELECT` are not limited. `DEFAULT` sets it back to
//! 18446744073709551615. It takes an integer only: a string, a decimal,
//! `ON` or NULL is error 1232; a negative number is stored as 0 with
//! warning 1292; a number past 2^64-1 is 1232. Connector/J sends
//! `SET sql_select_limit = n` for `setMaxRows(n)` and `= DEFAULT` after.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CallSyntax, Expr, Literal, SelectStatement, SetValue, Statement};
use spg_storage::{ColumnSchema, Row, Value};

use crate::{Engine, EngineError};

const NAME: &str = "sql_select_limit";

/// The value no limit is, which `@@sql_select_limit` reads when unset.
pub(crate) const UNLIMITED: &str = "18446744073709551615";

fn refused() -> EngineError {
    EngineError::Unsupported(alloc::format!(
        "Incorrect argument type to variable '{NAME}'"
    ))
}

/// Is a SET of `name` one of this variable, in any scope spelling?
fn names_it(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let bare = lower.trim_start_matches("@@");
    let bare = ["session.", "local.", "global."]
        .iter()
        .find_map(|p| bare.strip_prefix(p))
        .unwrap_or(bare);
    bare == NAME
}

/// The value a SET of `sql_select_limit` stores.
fn select_limit_value(value: &SetValue) -> Result<SetValue, EngineError> {
    let SetValue::Number(n) = value else {
        return match value {
            SetValue::Default => Ok(SetValue::Default),
            _ => Err(refused()),
        };
    };
    let (negative, digits) = match n.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, n.as_str()),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(refused());
    }
    let limit: u64 = digits.parse().map_err(|_| refused())?;
    if negative && limit != 0 {
        crate::mysql_truncation::note_warning_before_dispatch(
            1292,
            alloc::format!("Truncated incorrect {NAME} value: '{n}'"),
        );
        return Ok(SetValue::Number(String::from("0")));
    }
    Ok(SetValue::Number(alloc::format!("{limit}")))
}

/// Does the outermost query carry a LIMIT? A parenthesized query
/// `(SELECT … LIMIT 4)` is parsed as `SELECT * FROM (…)` under no alias, and
/// its LIMIT is the statement's: measured, MySQL answers it 4 rows.
fn has_own_limit(s: &SelectStatement) -> bool {
    if s.limit.is_some() {
        return true;
    }
    match &s.from {
        Some(f)
            if f.joins.is_empty()
                && s.unions.is_empty()
                && s.where_.is_none()
                && f.primary.alias.is_none()
                && f.primary.name == "subquery" =>
        {
            f.primary
                .lateral_subquery
                .as_deref()
                .is_some_and(has_own_limit)
        }
        _ => false,
    }
}

impl Engine {
    /// The session's limit, `None` when it limits nothing.
    fn mysql_select_limit(&self) -> Option<usize> {
        let limit: u64 = self.session_param(NAME)?.parse().ok()?;
        (limit != u64::MAX).then(|| usize::try_from(limit).unwrap_or(usize::MAX))
    }

    /// Cut the rows `sql` answered to the session's `sql_select_limit`,
    /// when `sql` is a top-level SELECT with no LIMIT of its own.
    pub(crate) fn apply_mysql_select_limit(&self, rows: &mut Vec<Row<'static>>, sql: &str) {
        if !self.sess().speaks_mysql {
            return;
        }
        let Some(limit) = self.mysql_select_limit() else {
            return;
        };
        let unlimited_select = matches!(
            spg_sql::parser::parse_statement_with(sql, self.sql_dialect()),
            Ok(Statement::Select(s)) if !has_own_limit(&s)
        );
        if unlimited_select {
            rows.truncate(limit);
        }
    }

    /// A MySQL SET's values, before it runs: one that names a variable
    /// (`= @@autocommit`, `= @old_sql_mode`) is the variable's value, read
    /// before the SET, and one for `sql_select_limit` is checked and
    /// stored as the number it is.
    pub(crate) fn settle_mysql_set_values(
        &mut self,
        stmt: &mut Statement,
    ) -> Result<(), EngineError> {
        if !self.sess().speaks_mysql {
            return Ok(());
        }
        let pairs: Vec<(&str, &mut SetValue)> = match stmt {
            Statement::SetParameter { name, value, .. } => alloc::vec![(name.as_str(), value)],
            Statement::SetParameterList(pairs) => {
                pairs.iter_mut().map(|(n, v)| (n.as_str(), v)).collect()
            }
            // `SET @x = 1, sql_select_limit = 4`: the settings of this form are run again as
            // quoted text, which would make the number a string, so this one is stored here
            Statement::SetUserVars(_, settings) => {
                let Some(at) = settings.iter().position(|(n, _)| names_it(n)) else {
                    return Ok(());
                };
                let (_, expr) = settings.remove(at);
                let value = self.set_value_of(&expr, false)?;
                let value = select_limit_value(&value)?;
                self.set_param_in_session(String::from(NAME), value);
                return Ok(());
            }
            _ => return Ok(()),
        };
        for (name, value) in pairs {
            if let SetValue::Ident(raw) = value
                && raw.starts_with('@')
            {
                *value = self.read_variable(raw)?;
            }
            if names_it(name) {
                *value = select_limit_value(value)?;
            }
        }
        Ok(())
    }

    fn read_variable(&self, raw: &str) -> Result<SetValue, EngineError> {
        let system = raw.starts_with("@@");
        let call = Expr::FunctionCall {
            syntax: CallSyntax::Written,
            name: String::from(if system {
                "__spg_session_var"
            } else {
                "__spg_user_var"
            }),
            args: alloc::vec![Expr::Literal(Literal::String(
                raw.trim_start_matches('@').to_ascii_lowercase()
            ))],
        };
        self.set_value_of(&call, system)
    }

    /// What `expr` is as a SET's value. A system variable reads as text, so
    /// one that is an integer is taken as the number it is.
    fn set_value_of(&self, expr: &Expr, system: bool) -> Result<SetValue, EngineError> {
        let cols: Vec<ColumnSchema> = Vec::new();
        let ctx = self.ev_ctx(&cols, None);
        let read =
            crate::eval::eval_expr(expr, &Row::new(Vec::new()), &ctx).map_err(EngineError::Eval)?;
        Ok(match read {
            Value::Null => SetValue::Null,
            Value::Text(t) if system && t.parse::<i128>().is_ok() => {
                SetValue::Number(t.into_owned())
            }
            Value::Text(t) => SetValue::String(t.into_owned()),
            Value::Bool(b) => SetValue::Number(String::from(if b { "1" } else { "0" })),
            v @ (Value::Float(_) | Value::Real(_)) => {
                SetValue::Ident(crate::eval::value_to_text(&v))
            }
            v => SetValue::Number(crate::eval::value_to_text(&v)),
        })
    }
}
