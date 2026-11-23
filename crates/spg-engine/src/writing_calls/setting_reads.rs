//! A setting a statement reads next to calls that change it, read in its
//! turn: PostgreSQL evaluates a row's expressions left to right, while
//! the calls that write run before the statement does.

use spg_sql::ast::{Expr, SelectItem};
use spg_storage::Value;

use crate::{CancelToken, Engine, EngineError, QueryResult};

impl Engine {
    /// `current_setting(…)` of constants, `e`, as the text it reads now.
    pub(super) fn setting_read_now(&mut self, e: &Expr) -> Result<Option<Expr>, EngineError> {
        let Expr::FunctionCall { args, .. } = e else {
            return Ok(None);
        };
        if !args.iter().all(|a| matches!(a, Expr::Literal(_))) {
            return Ok(None);
        }
        let probe = spg_sql::ast::SelectStatement {
            items: alloc::vec![SelectItem::Expr {
                expr: e.clone(),
                alias: None
            }],
            ..spg_sql::ast::SelectStatement::default()
        };
        let QueryResult::Rows { rows, .. } =
            self.exec_select_cancel(&probe, CancelToken::none())?
        else {
            return Ok(None);
        };
        let v = rows
            .into_iter()
            .next()
            .and_then(|r| r.values.into_iter().next());
        Ok(Some(Expr::Cast {
            expr: alloc::boxed::Box::new(super::value_expr(v.unwrap_or(Value::Null))?),
            target: spg_sql::ast::CastTarget::Text,
        }))
    }
}
