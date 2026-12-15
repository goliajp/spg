use alloc::borrow::Cow;

use spg_sql::ast::{ExplainStatement, Statement};

use crate::{CancelToken, Engine, EngineError, QueryResult};

impl Engine {
    pub(crate) fn mysql_explain_display<'s>(
        &self,
        explain: &'s ExplainStatement,
    ) -> Cow<'s, ExplainStatement> {
        if self.sess().speaks_mysql {
            let mut shown = explain.clone();
            super::hex_truths::unmark_for_display(&mut shown.inner);
            Cow::Owned(shown)
        } else {
            Cow::Borrowed(explain)
        }
    }

    pub(crate) fn explain_shown(
        &self,
        explain: &ExplainStatement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let shown = self.mysql_explain_display(explain);
        let run = match explain.inner.as_ref() {
            Statement::Select(select) if explain.analyze => Some(select),
            _ => None,
        };
        self.exec_explain(&shown, run, cancel)
    }
}
