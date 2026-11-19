//! The key a foreign key references must be unique and not deferrable, as
//! PostgreSQL 18.6 requires: its columns, in any order, are a primary key,
//! a unique constraint or a unique index with no predicate or expression.

use alloc::vec::Vec;

use spg_storage::{Index, UniquenessConstraint};

use crate::EngineError;

/// Whether `columns` of the table `name` (its `keys` and `indexes`) may be referenced; `omitted`
/// when the statement named no columns, which is its primary key.
pub(crate) fn check(
    name: &str,
    keys: &[UniquenessConstraint],
    indexes: &[Index],
    columns: &[usize],
    omitted: bool,
) -> Result<(), EngineError> {
    let rel = spg_sql::namespace::relname(name);
    let raise = |message: alloc::string::String, code: &'static str| EngineError::Raised {
        sqlstate: code.into(),
        message,
    };
    if omitted {
        return match keys.iter().find(|k| k.is_primary_key) {
            Some(pk) if pk.deferrable => Err(raise(
                alloc::format!(
                    "cannot use a deferrable primary key for referenced table \"{rel}\""
                ),
                "55000",
            )),
            _ => Ok(()),
        };
    }
    let mut want = columns.to_vec();
    want.sort_unstable();
    let same = |cols: &[usize]| {
        let mut cols = cols.to_vec();
        cols.sort_unstable();
        cols == want
    };
    let index_cols = |ix: &Index| {
        let mut cols: Vec<usize> = alloc::vec![ix.column_position];
        cols.extend(&ix.extra_column_positions);
        cols
    };
    let immediate = keys.iter().any(|k| !k.deferrable && same(&k.columns))
        || (indexes.iter())
            .filter(|ix| ix.is_unique && ix.partial_predicate.is_none() && ix.expression.is_none())
            .any(|ix| same(&index_cols(ix)));
    if immediate {
        return Ok(());
    }
    Err(if keys.iter().any(|k| same(&k.columns)) {
        raise(
            alloc::format!(
                "cannot use a deferrable unique constraint for referenced table \"{rel}\""
            ),
            "55000",
        )
    } else {
        raise(
            alloc::format!(
                "there is no unique constraint matching given keys for referenced table \"{rel}\""
            ),
            "42830",
        )
    })
}
