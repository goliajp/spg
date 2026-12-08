//! A view's output column names: renamed by `ALTER VIEW … RENAME COLUMN`
//! (or `ALTER TABLE`, which takes a view too), and written into
//! `pg_get_viewdef` as the aliases they are, as PostgreSQL writes them.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{SelectItem, Statement};

use crate::{Engine, EngineError};

pub(crate) mod defaults;

impl Engine {
    /// `ALTER TABLE … RENAME COLUMN` when it names a view; `None` otherwise.
    pub(crate) fn alter_view_columns(
        &mut self,
        s: &spg_sql::ast::AlterTableStatement,
    ) -> Result<Option<crate::QueryResult>, EngineError> {
        if let Some(done) = self.alter_view_defaults(s)? {
            return Ok(Some(done));
        }
        let [spg_sql::ast::AlterTableTarget::RenameColumn { old, new }] = s.targets.as_slice()
        else {
            return Ok(None);
        };
        let Some(key) = self.view_key_named(&s.name) else {
            return Ok(None);
        };
        self.rename_view_column(&key, old, new)?;
        Ok(Some(crate::QueryResult::CommandOk {
            affected: 0,
            modified_catalog: true,
        }))
    }

    /// The view a written name reaches, by its key; `None` for a table.
    pub(crate) fn view_key_named(&self, written: &str) -> Option<String> {
        let cat = self.active_catalog();
        if cat.get(written).is_some() {
            return None;
        }
        let key = self.relation_key(written);
        cat.view(&key).map(|v| v.name.clone())
    }

    /// `RENAME COLUMN old TO new` of the view `key`.
    pub(crate) fn rename_view_column(
        &mut self,
        key: &str,
        old: &str,
        new: &str,
    ) -> Result<(), EngineError> {
        let mut names: Vec<String> = self.view_column_names(key);
        let rel = spg_sql::namespace::bare_of(key);
        let Some(at) = names.iter().position(|n| n == old) else {
            return Err(EngineError::Unsupported(alloc::format!(
                "column \"{old}\" does not exist"
            )));
        };
        if names.iter().any(|n| n == new) {
            return Err(EngineError::Unsupported(alloc::format!(
                "column \"{new}\" of relation \"{rel}\" already exists"
            )));
        }
        names[at] = String::from(new);
        self.active_catalog_mut().set_view_columns(key, names);
        Ok(())
    }
}

/// A view's body with `columns`, its output names, as the select list's
/// aliases; the body as it is when there are none.
pub(crate) fn body_with_columns(body: &str, columns: &[String]) -> String {
    if columns.is_empty() {
        return String::from(body);
    }
    let Ok(Statement::Select(mut sel)) = spg_sql::parser::parse_stored_statement(body) else {
        return String::from(body);
    };
    if sel.items.len() != columns.len() {
        return String::from(body);
    }
    for (item, name) in sel.items.iter_mut().zip(columns) {
        let SelectItem::Expr { expr, alias } = item else {
            return String::from(body);
        };
        let own = match expr {
            spg_sql::ast::Expr::Column(c) => Some(c.name.as_str()),
            _ => None,
        };
        if alias.as_deref().or(own) != Some(name.as_str()) {
            *alias = Some(name.clone());
        }
    }
    alloc::format!("{}", Statement::Select(sel))
}
