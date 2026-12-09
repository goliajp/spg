//! What `CREATE INDEX` accepts as a key part's `COLLATE`.
//!
//! PostgreSQL 18.6 takes any collation it has on a key of a collatable
//! type, `(a COLLATE "en_US")`, `(b COLLATE "en-x-icu")` and one `CREATE
//! COLLATION` made included, and the index then orders its entries by that
//! collation. A name it does not have, and a key of a type with no
//! collation, are refused with the same wording a column declaration gets.

use alloc::vec::Vec;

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
    /// Refuse a key's `COLLATE` PostgreSQL refuses. A collation `CREATE
    /// COLLATION` made is kept as its identity: the keys are ordered by the
    /// name it is performed as, and it is named by its OID, so the index
    /// follows a rename and holds a DROP back as a column declaring it does.
    pub(crate) fn refuse_index_key_collations(
        &self,
        stmt: &mut CreateIndexStatement,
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
        let types: Vec<_> = core::iter::once((&stmt.column, &stmt.expression))
            .chain(stmt.extra_columns.iter().zip(&stmt.extra_expressions))
            .map(|(column, expression)| match expression {
                Some(e) => crate::describe::describe_expr_type(e, columns),
                None => (columns.iter())
                    .find(|c| c.name.eq_ignore_ascii_case(column))
                    .map(|c| c.ty),
            })
            .collect();
        let collations =
            core::iter::once(&mut stmt.key_collation).chain(stmt.extra_collations.iter_mut());
        for (collation, ty) in collations.zip(types) {
            let Some(name) = collation else {
                continue;
            };
            if self.sess().speaks_mysql {
                if !crate::collate::is_known(name) {
                    return Err(crate::collate::unknown_collation_error(name, true));
                }
                continue;
            }
            if let Some(ty) = ty
                && !crate::collate::is_collatable(&ty)
            {
                return Err(crate::collate::not_collatable_error(
                    &crate::conversions::pg_type_name_for_error(ty),
                ));
            }
            // a key copied from an index (`LIKE … INCLUDING INDEXES`, a
            // partition's) already holds the identity
            if crate::collate_identity::made_oid(name).is_some() {
                continue;
            }
            match self
                .find_collation(name)
                .map_err(EngineError::Unsupported)?
            {
                // `pg_catalog."C"` is the key `"C"` is
                Some(Found::Builtin(_, bare)) => *name = alloc::string::String::from(bare),
                Some(Found::User(key)) => *name = self.made_identity(key),
                None => return Err(crate::collate::unknown_collation_error(name, false)),
            }
        }
        Ok(())
    }
}

/// Why a constraint cannot adopt `idx`, written as `name`; a key ordered by
/// a collation other than its column's is refused as PostgreSQL 18.6
/// refuses it.
pub(super) fn refused(
    cat: &spg_storage::Catalog,
    table: &spg_storage::Table,
    idx: &spg_storage::Index,
    name: &str,
) -> Option<alloc::string::String> {
    if !idx.is_unique {
        return Some(alloc::format!("{name:?} is not a unique index"));
    }
    if idx.partial_predicate.is_some() {
        return Some(alloc::format!("{name:?} is a partial index"));
    }
    if idx.expression.is_some() || idx.extra_expressions.iter().any(Option::is_some) {
        return Some(alloc::format!("index {name:?} contains expressions"));
    }
    let columns = &table.schema().columns;
    let keys = core::iter::once((idx.column_position, &idx.collation)).chain(
        idx.extra_column_positions
            .iter()
            .copied()
            .zip(&idx.extra_collations),
    );
    let at = keys.enumerate().find_map(|(at, (pos, named))| {
        let col = columns.get(pos)?;
        let named = named.as_deref()?;
        let oid = match crate::collate_identity::made_oid(named) {
            Some(oid) => i64::from(oid),
            None => crate::system_catalog::pg_attr_collation_named(col.ty, Some(named)),
        };
        (oid != crate::system_catalog::attr_collation(cat, col)).then_some(at + 1)
    })?;
    Some(alloc::format!(
        "index {name:?} column number {at} does not have default sorting behavior"
    ))
}
