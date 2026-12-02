//! What a correlated scalar subquery answers an outer row no inner row
//! matches. An aggregate answers over the empty set too: `count(*)` is 0,
//! `count(*) + 1` is 1 and `count(*) > 0` is false, where `max(x)` and a
//! subquery without an aggregate are NULL.

use spg_sql::ast::{Expr, Literal, SelectStatement};
use spg_storage::Value;

use crate::{CancelToken, Engine, EngineError, QueryResult};

impl Engine {
    /// `inner` run over no rows, its correlation gone with its WHERE.
    pub(super) fn answer_over_no_rows(
        &self,
        inner: &SelectStatement,
        cancel: CancelToken<'_>,
    ) -> Result<Value<'static>, EngineError> {
        if inner.group_by.is_some()
            || !crate::aggregate::uses_aggregate_in(inner, self.sess().speaks_mysql)
        {
            return Ok(Value::Null);
        }
        let mut over_none = inner.clone();
        over_none.where_ = Some(Expr::Literal(Literal::Bool(false)));
        let QueryResult::Rows { rows, .. } = self.exec_select_cancel(&over_none, cancel)? else {
            return Ok(Value::Null);
        };
        Ok(rows
            .first()
            .and_then(|r| r.values.first())
            .cloned()
            .map_or(Value::Null, Value::into_owned))
    }
}
