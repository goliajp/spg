//! What `CREATE INDEX` accepts as a key part's `COLLATE`.
//!
//! PostgreSQL 18.6 takes any collation it has on a key of a collatable
//! type, `(a COLLATE "en_US")` and `(b COLLATE "en-x-icu")` included, and
//! the index then orders its entries by that collation. A name it does not
//! have, and a key of a type with no collation, are refused with the same
//! wording a column declaration gets.

use spg_sql::ast::CreateIndexStatement;

use super::collations::Found;
use crate::{Engine, EngineError};

/// Record the leading key's own `COLLATE` on the index just added, before its
/// tree is filled: the collation decides which keys the tree holds.
pub(super) fn set(table: &mut spg_storage::Table, stmt: &CreateIndexStatement) {
    if let Some(idx) = table.indices_mut().iter_mut().find(|i| i.name == stmt.name) {
        idx.collation.clone_from(&stmt.key_collation);
    }
}

impl Engine {
    pub(crate) fn refuse_index_key_collations(
        &self,
        stmt: &CreateIndexStatement,
    ) -> Result<(), EngineError> {
        // a release before 9.2.0 took any name here, and a log replays what it took
        if crate::replay_mode::older_release() {
            return Ok(());
        }
        let Some(t) = self
            .active_catalog()
            .get_written(&stmt.table, stmt.table_qualified)
        else {
            return Ok(());
        };
        let columns = &t.schema().columns;
        let parts = core::iter::once((&stmt.column, &stmt.expression, &stmt.key_collation)).chain(
            (stmt.extra_columns.iter())
                .zip(&stmt.extra_expressions)
                .zip(&stmt.extra_collations)
                .map(|((c, e), k)| (c, e, k)),
        );
        for (column, expression, collation) in parts {
            let Some(name) = collation else {
                continue;
            };
            if self.sess().speaks_mysql {
                if !crate::collate::is_known(name) {
                    return Err(crate::collate::unknown_collation_error(name, true));
                }
                continue;
            }
            let ty = match expression {
                Some(e) => crate::describe::describe_expr_type(e, columns),
                None => (columns.iter())
                    .find(|c| c.name.eq_ignore_ascii_case(column))
                    .map(|c| c.ty),
            };
            if let Some(ty) = ty
                && !crate::collate::is_collatable(&ty)
            {
                return Err(crate::collate::not_collatable_error(
                    &crate::conversions::pg_type_name_for_error(ty),
                ));
            }
            match self
                .find_collation(name)
                .map_err(EngineError::Unsupported)?
            {
                Some(Found::Builtin(..)) => {}
                // the key would be built from the name the statement resolves, and an index is
                // rebuilt at open, where no statement resolves it
                Some(Found::User(_)) => {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "COLLATE \"{name}\" on an index key: a collation made by CREATE \
                         COLLATION is not supported there; declare it on the column instead"
                    )));
                }
                None => return Err(crate::collate::unknown_collation_error(name, false)),
            }
        }
        Ok(())
    }
}
