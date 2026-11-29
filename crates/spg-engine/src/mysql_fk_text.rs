//! A MySQL foreign key as MySQL 9.7 writes it, in SHOW CREATE TABLE and in
//! the error a violation answers with:
//!
//! ```text
//! FOREIGN KEY (`a`, `b`) REFERENCES `pa` (`Id`, `k`) ON DELETE RESTRICT
//! Cannot add or update a child row: a foreign key constraint fails
//!   (`db`.`c`, CONSTRAINT `c_ibfk_1` FOREIGN KEY (`a`) REFERENCES `pa` (`Id`))
//! ```
//!
//! An action is written when it is not NO ACTION, MySQL's default.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, FkAction, ForeignKeyConstraint, Table};

use crate::{Engine, EngineError};

fn action(a: FkAction) -> Option<&'static str> {
    Some(match a {
        FkAction::NoAction => return None,
        FkAction::Restrict => "RESTRICT",
        FkAction::Cascade => "CASCADE",
        FkAction::SetNull => "SET NULL",
        FkAction::SetDefault => "SET DEFAULT",
    })
}

fn names(t: Option<&Table>, positions: &[usize]) -> String {
    (positions.iter())
        .map(|&p| match t.and_then(|t| t.schema().columns.get(p)) {
            Some(c) => alloc::format!("`{}`", c.name),
            None => alloc::format!("`col{p}`"),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// `FOREIGN KEY (…) REFERENCES `parent` (…)` and its actions.
pub(crate) fn fk_clause(cat: &Catalog, child: &Table, fk: &ForeignKeyConstraint) -> String {
    let parent_table = cat.get_written(&fk.parent_table, true);
    let parent = (cat.listed_name(&fk.parent_table))
        .unwrap_or_else(|| spg_sql::namespace::bare_of(&fk.parent_table));
    let mut out = alloc::format!(
        "FOREIGN KEY ({}) REFERENCES `{parent}` ({})",
        names(Some(child), &fk.local_columns),
        names(parent_table, &fk.parent_columns)
    );
    for (word, a) in [("DELETE", fk.on_delete), ("UPDATE", fk.on_update)] {
        if let Some(t) = action(a) {
            out.push_str(&alloc::format!(" ON {word} {t}"));
        }
    }
    out
}

/// MySQL's name for foreign key `i` of a table, given one or not.
pub(crate) fn fk_name(fk: &ForeignKeyConstraint, table: &str, i: usize) -> String {
    fk.name
        .clone()
        .unwrap_or_else(|| alloc::format!("{table}_ibfk_{}", i + 1))
}

/// The quoted name after `marker` in `msg`.
fn quoted_after<'m>(msg: &'m str, marker: &str) -> Option<&'m str> {
    let rest = msg.split_once(marker)?.1;
    Some(rest.split_once('"')?.0)
}

impl Engine {
    /// A foreign key violation answered in MySQL's words, in a MySQL session.
    pub(crate) fn mysql_fk_error(&self, e: EngineError) -> EngineError {
        // the table a PostgreSQL client reads off the error is no part of MySQL's
        let msg = match &e {
            EngineError::Unsupported(m) => m,
            EngineError::OnTable { inner, .. } => match inner.as_ref() {
                EngineError::Unsupported(m) => m,
                _ => return e,
            },
            _ => return e,
        };
        let (child, head) = if msg.starts_with("insert or update on table \"") {
            (
                quoted_after(msg, "insert or update on table \""),
                "Cannot add or update a child row",
            )
        } else if msg.starts_with("update or delete on table \"") {
            (
                quoted_after(msg, "\" on table \""),
                "Cannot delete or update a parent row",
            )
        } else {
            return e;
        };
        let Some(conname) = quoted_after(msg, "foreign key constraint \"") else {
            return e;
        };
        let cat = self.active_catalog();
        let Some(t) = child.and_then(|c| cat.get(c)) else {
            return e;
        };
        let shown = String::from(spg_storage::shown_relname(&t.schema().name));
        let found = (t.schema().foreign_keys.iter().enumerate()).find(|(i, fk)| {
            let pg = crate::system_catalog::pg_fk_conname(t, fk, &t.schema().name);
            fk_name(fk, &shown, *i) == conname || pg == conname
        });
        let Some((i, fk)) = found else {
            return e;
        };
        EngineError::Unsupported(alloc::format!(
            "{head}: a foreign key constraint fails (`{}`.`{shown}`, CONSTRAINT `{}` {})",
            self.mysql_schema_name(),
            fk_name(fk, &shown, i),
            fk_clause(cat, t, fk)
        ))
    }
}
