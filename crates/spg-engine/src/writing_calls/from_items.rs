//! A function that writes, called in FROM and returning no set: run once
//! before the statement, as PostgreSQL 18.6 calls it once, and read as the
//! one row of its value.

use alloc::boxed::Box;
use alloc::string::String;

use spg_sql::ast::{CallSyntax, Expr, SelectItem, SelectStatement};

use crate::{Engine, EngineError};

impl Engine {
    /// Each such FROM item of `s` made the row of its value. A call whose
    /// arguments read an earlier item's columns is left as it is.
    pub(super) fn resolve_writing_from_items(
        &mut self,
        s: &mut SelectStatement,
    ) -> Result<(), EngineError> {
        let Some(from) = s.from.as_mut() else {
            return Ok(());
        };
        let items =
            core::iter::once(&mut from.primary).chain(from.joins.iter_mut().map(|j| &mut j.table));
        for t in items {
            let Some((name, args)) = t.table_fn_call.as_deref().cloned() else {
                continue;
            };
            let cat = self.active_catalog();
            let writes = cat
                .functions_on_path(&name)
                .iter()
                .any(|f| super::writes_in(cat, f));
            if !writes {
                continue;
            }
            let column = (t.alias.clone())
                .unwrap_or_else(|| String::from(spg_sql::namespace::bare_of(&name)));
            let call = Expr::FunctionCall {
                syntax: CallSyntax::Written,
                name,
                args,
            };
            let Some(value) = self.writing_call_value(&call, &[])? else {
                continue;
            };
            t.table_fn_call = None;
            t.lateral_subquery = Some(Box::new(SelectStatement {
                items: alloc::vec![SelectItem::Expr {
                    expr: value,
                    alias: Some(column),
                }],
                ..SelectStatement::default()
            }));
        }
        Ok(())
    }
}
