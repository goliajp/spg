//! The `WHERE CURRENT OF`s of a statement, put in place before it runs.

use alloc::format;
use alloc::string::String;

use spg_sql::ast::{Cte, CteBody, DeleteStatement, Expr, Literal, Statement, UpdateStatement};
use spg_storage::Value;

use super::declaration::refused;
use crate::{Engine, EngineError};

/// A `WHERE CURRENT OF` a variable, with the name it holds.
pub(crate) fn name_portal(
    stmt: &mut Statement,
    locals: &alloc::collections::BTreeMap<String, Value<'_>>,
) {
    let where_ = match stmt {
        Statement::Update(u) => &mut u.where_,
        Statement::Delete(d) => &mut d.where_,
        _ => return,
    };
    let Some(var) = spg_sql::parser::current_of(where_.as_ref()) else {
        return;
    };
    if let Some(Value::Text(name)) = locals.get(&var.to_ascii_lowercase()) {
        let name = Literal::String(String::from(&**name));
        if let Some(Expr::FunctionCall { args, .. }) = where_ {
            *args = alloc::vec![Expr::Literal(name)];
        }
    }
}

/// Each `CURRENT OF` in `e`, its subqueries included: `see` takes its
/// cursor, and `to` its place.
fn calls(e: &mut Expr, see: &mut dyn FnMut(&str), to: Option<&Expr>) {
    crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| {
        if let Some(cursor) = spg_sql::parser::current_of(Some(n)) {
            see(cursor);
            if let Some(to) = to {
                *n = to.clone();
            }
            return true;
        }
        let sub = match n {
            Expr::ScalarSubquery(s) => Some(&mut **s),
            Expr::Exists { subquery, .. } | Expr::InSubquery { subquery, .. } => {
                Some(&mut **subquery)
            }
            _ => None,
        };
        if let Some(sub) = sub {
            let _ = crate::substitute::walk_select_exprs_mut(sub, &mut |e| {
                calls(e, see, to);
                Ok(())
            });
        }
        false
    });
}

impl Engine {
    /// What to log the statement just run as, when not as its own text: a
    /// cursor it names a row by is not there when it is replayed.
    #[must_use]
    pub fn statement_logged_as(&self) -> Option<&str> {
        self.logged_as.as_deref()
    }

    /// Put the row the cursor is on in place of each `WHERE CURRENT OF` of
    /// `stmt`.
    pub(crate) fn place_current_of(&mut self, stmt: &mut Statement) -> Result<(), EngineError> {
        let placed = self.placed(stmt);
        if placed.is_err() {
            (self.current_tx.into_iter()).for_each(|tx| self.fail_transaction(tx));
        }
        placed
    }

    pub(crate) fn forget_logged_as(&mut self) {
        if self.sess().routine_depth == 0 {
            self.logged_as = None;
        }
    }

    fn placed(&mut self, stmt: &mut Statement) -> Result<(), EngineError> {
        // with no cursor open, only the statement's own can be refused
        let direct = match &*stmt {
            Statement::Update(u) => spg_sql::parser::current_of(u.where_.as_ref()).is_some(),
            Statement::Delete(d) => spg_sql::parser::current_of(d.where_.as_ref()).is_some(),
            _ => false,
        };
        if !direct && self.sess().cursors.is_empty() {
            return Ok(());
        }
        let found = match &mut *stmt {
            Statement::Update(u) => self.place_in_update(u)?,
            Statement::Delete(d) => self.place_in_delete(d)?,
            Statement::Select(s) => self.place_in_ctes(&mut s.ctes)?,
            Statement::Insert(s) => self.place_in_ctes(&mut s.ctes)?,
            _ => false,
        };
        if found && self.sess().routine_depth == 0 {
            self.logged_as = Some(format!("{stmt}"));
        }
        Ok(())
    }

    fn place_in_ctes(&self, ctes: &mut [Cte]) -> Result<bool, EngineError> {
        let mut found = false;
        for cte in ctes {
            found |= match &mut cte.body {
                CteBody::Update(u) => self.place_in_update(u)?,
                CteBody::Delete(d) => self.place_in_delete(d)?,
                _ => false,
            };
        }
        Ok(found)
    }

    fn place_in_update(&self, u: &mut UpdateStatement) -> Result<bool, EngineError> {
        let in_ctes = self.place_in_ctes(&mut u.ctes)?;
        let target = (u.table.clone(), u.table_qualified, u.alias.clone());
        let mut cursor = None;
        let mut find = |e: &mut Expr| {
            calls(e, &mut |c| cursor = Some(String::from(c)), None);
            Ok(())
        };
        crate::substitute::walk_update_exprs_mut(u, &mut find)?;
        let Some(cursor) = cursor else {
            return Ok(in_ctes);
        };
        let to = self.place(&cursor, &target)?;
        crate::substitute::walk_update_exprs_mut(u, &mut |e| {
            calls(e, &mut |_| {}, Some(&to));
            Ok(())
        })?;
        Ok(true)
    }

    fn place_in_delete(&self, d: &mut DeleteStatement) -> Result<bool, EngineError> {
        let in_ctes = self.place_in_ctes(&mut d.ctes)?;
        let target = (d.table.clone(), d.table_qualified, d.alias.clone());
        let mut cursor = None;
        let mut find = |e: &mut Expr| {
            calls(e, &mut |c| cursor = Some(String::from(c)), None);
            Ok(())
        };
        crate::substitute::walk_delete_exprs_mut(d, &mut find)?;
        let Some(cursor) = cursor else {
            return Ok(in_ctes);
        };
        let to = self.place(&cursor, &target)?;
        crate::substitute::walk_delete_exprs_mut(d, &mut |e| {
            calls(e, &mut |_| {}, Some(&to));
            Ok(())
        })?;
        Ok(true)
    }

    /// The row of the target `cursor` is on, as a condition.
    fn place(
        &self,
        cursor: &str,
        (table, qualified, alias): &(String, bool, Option<String>),
    ) -> Result<Expr, EngineError> {
        let shown = alias
            .clone()
            .unwrap_or_else(|| String::from(spg_sql::namespace::relname(table)));
        let cat = self.active_catalog();
        let Some(target) = cat.get_written(table, *qualified) else {
            let msg = String::from("WHERE CURRENT OF on a view is not implemented");
            return Err(refused("0A000", msg));
        };
        let key = target.schema().name.clone();
        self.row_of_cursor(cursor, &key, &shown)
    }
}
