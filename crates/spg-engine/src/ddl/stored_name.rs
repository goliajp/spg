//! MySQL names an index or a constraint without regard to case and keeps
//! the case it was written in, so `DROP INDEX KA` drops the index `Ka`.

use alloc::string::String;

use spg_sql::ast::TableConstraint;

use crate::{Engine, EngineError, QueryResult};

fn duplicate(name: &str) -> EngineError {
    EngineError::Unsupported(alloc::format!("Duplicate key name '{name}'"))
}

/// The name a key of a CREATE TABLE declares, when it declares one.
fn declared_key_name(tc: &TableConstraint) -> Option<&str> {
    match tc {
        TableConstraint::Unique { name, .. } | TableConstraint::Index { name, .. } => {
            name.as_deref()
        }
        _ => None,
    }
}

/// A MySQL CREATE TABLE that names two of its keys alike (MySQL 9.7 refuses
/// it with 1061, whatever the case).
pub(super) fn refuse_repeated_key_names(
    constraints: &[TableConstraint],
) -> Result<(), EngineError> {
    let names: alloc::vec::Vec<&str> = constraints.iter().filter_map(declared_key_name).collect();
    for (i, n) in names.iter().enumerate() {
        if names[..i].iter().any(|m| m.eq_ignore_ascii_case(n)) {
            return Err(duplicate(n));
        }
    }
    Ok(())
}

impl Engine {
    /// Whether a key's name is what SHOW INDEX lists: in a MySQL session, but
    /// for a statement 9.1.0 logged, which compared the names it stored.
    pub(super) fn keys_go_by_shown_name(&self) -> bool {
        self.sess().speaks_mysql && !crate::replay_mode::older_release()
    }

    /// The name table `tbl` stores for the index or constraint `written`
    /// names, in a MySQL session; `written` itself otherwise.
    pub(super) fn stored_key_name(&self, tbl: &str, written: String) -> String {
        if !self.sess().speaks_mysql {
            return written;
        }
        let Some(t) = self.active_catalog().get(tbl) else {
            return written;
        };
        let schema = t.schema();
        let names = (t.indices().iter().map(|i| i.name.as_str()))
            .chain(
                schema
                    .uniqueness_constraints
                    .iter()
                    .filter_map(|u| u.name.as_deref()),
            )
            .chain(schema.foreign_keys.iter().filter_map(|f| f.name.as_deref()))
            .chain(schema.checks.iter().filter_map(|c| c.name.as_deref()));
        let found = names
            .map(spg_sql::namespace::bare_of)
            .find(|n| *n != written && n.eq_ignore_ascii_case(&written));
        found.map_or(written, String::from)
    }

    /// A MySQL key named `name` on table `tbl` where one of that name, in
    /// any case, is there already (1061).
    pub(super) fn refuse_taken_key_name(&self, tbl: &str, name: &str) -> Result<(), EngineError> {
        if !self.sess().speaks_mysql || name.is_empty() {
            return Ok(());
        }
        let Some(t) = self.active_catalog().get(tbl) else {
            return Ok(());
        };
        let taken = (t.indices().iter().map(|i| i.name.as_str()))
            .chain(
                t.schema()
                    .uniqueness_constraints
                    .iter()
                    .filter_map(|u| u.name.as_deref()),
            )
            .any(|n| spg_sql::namespace::bare_of(n).eq_ignore_ascii_case(name));
        if taken {
            return Err(duplicate(name));
        }
        Ok(())
    }

    /// The answer of a MySQL session's `CREATE INDEX IF NOT EXISTS` when SHOW
    /// INDEX lists `name`, in any ASCII case, for the table keyed `key`.
    pub(super) fn skip_shown_key(
        &mut self,
        key: &str,
        name: &str,
        if_not_exists: bool,
    ) -> Option<QueryResult> {
        let shown = if_not_exists
            && self.keys_go_by_shown_name()
            && crate::system_catalog::table_indexes(self.active_catalog(), key)
                .iter()
                .any(|i| crate::system_catalog::mysql_index_name(i).eq_ignore_ascii_case(name));
        shown.then(|| self.index_already_there(name))
    }

    /// What `CREATE INDEX IF NOT EXISTS` answers for an index that is there:
    /// nothing done, and MariaDB's note, or PostgreSQL's NOTICE, which calls an
    /// index a relation.
    pub(super) fn index_already_there(&mut self, name: &str) -> QueryResult {
        if self.sess().speaks_mysql {
            self.mysql_note(1061, alloc::format!("Duplicate key name '{name}'"));
        } else {
            let name = spg_sql::namespace::relname(name);
            self.notice(alloc::format!(
                "relation \"{name}\" already exists, skipping"
            ));
        }
        QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        }
    }

    /// MySQL's `RENAME {INDEX|KEY} old TO new`, of any key but the primary
    /// one: a UNIQUE a constraint keeps is renamed with the constraint. The
    /// old name is found in any case and the new one is kept as written; a
    /// name another key has, in any case, is 1061.
    pub(super) fn rename_mysql_key(
        &mut self,
        tbl: &str,
        old: &str,
        new: &str,
    ) -> Result<(), EngineError> {
        if !self.sess().speaks_mysql {
            return self.alter_rename_index(tbl, old, new);
        }
        let Some(t) = self.active_catalog().get(tbl) else {
            return self.alter_rename_index(tbl, old, new);
        };
        let keys = crate::system_catalog::table_indexes(self.active_catalog(), &t.schema().name);
        let shown =
            |i: &crate::system_catalog::CatalogIndex| crate::system_catalog::mysql_index_name(i);
        let Some(at) = keys
            .iter()
            .position(|i| !i.is_primary && shown(i).eq_ignore_ascii_case(old))
        else {
            return self.alter_rename_index(tbl, old, new);
        };
        if (keys.iter().enumerate()).any(|(k, i)| k != at && shown(i).eq_ignore_ascii_case(new)) {
            return Err(duplicate(new));
        }
        let key = &keys[at];
        let Some(_) = key.backs_constraint else {
            return self.alter_rename_index(tbl, &key.name, new);
        };
        self.alter_rename_constraint(tbl, &shown(key), new.into())
    }
}
