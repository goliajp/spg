//! Keys held by rows of the cold tier. Such a row is in the index it was
//! frozen through and in no other, and no scan of the hot rows meets it.

use alloc::vec::Vec;

use spg_storage::{Catalog, ForeignKeyConstraint, IndexKey, RowLocator, Table, Value};

use super::{fk_restrict_message, pk_btree_index, unique_violation};
use crate::EngineError;

/// The cold row with the primary key of `row`: the index that has it and its
/// key there. A table without cold rows is not asked for a key.
pub(crate) fn cold_row_with_key(
    table: &Table,
    row: &[Value<'static>],
) -> Option<(alloc::string::String, IndexKey)> {
    if !table.has_cold_rows_fast() {
        return None;
    }
    let (_, name) = pk_btree_index(table)?;
    let index = table.indices().iter().find(|i| i.name == name)?;
    let key = IndexKey::from_value(row.get(index.column_position)?)?;
    let cold = |loc: &RowLocator| matches!(loc, RowLocator::Cold { .. });
    index
        .lookup_eq(&key)
        .iter()
        .any(cold)
        .then_some((name, key))
}

/// Refuses the first of `rows` whose primary key a cold row has. Releases
/// before 9.2.0 accepted it, and so does replaying their logs.
pub(super) fn refuse_cold_keys<'r>(
    cat: &Catalog,
    key: &str,
    rows: impl Iterator<Item = &'r Vec<Value<'static>>>,
    mysql: bool,
) -> Result<(), EngineError> {
    let Some(table) = cat.get_by_key(key).filter(|t| t.has_cold_rows_fast()) else {
        return Ok(());
    };
    if crate::replay_mode::older_release() {
        return Ok(());
    }
    let schema = table.schema();
    let Some(uc) = (schema.uniqueness_constraints.iter()).find(|u| u.is_primary_key) else {
        return Ok(());
    };
    for row in rows {
        if cold_row_with_key(table, row).is_some() {
            let name = crate::system_catalog::pg_unique_conname(table, uc, key);
            let column = |&i: &usize| schema.columns[i].name.clone();
            let names: Vec<_> = uc.columns.iter().map(column).collect();
            let shown: Vec<_> = uc.columns.iter().map(|&i| row[i].clone()).collect();
            return Err(unique_violation(&name, key, &names, &shown, true, mysql));
        }
    }
    Ok(())
}

/// The refusal of a parent key's removal that a cold row of `child`
/// references. The planners write no cold rows, so an action that would is
/// refused as well, rather than leaving the child orphaned.
pub(super) fn cold_child_refusal(
    cat: &Catalog,
    parent: &str,
    (child, child_name): (&Table, &str),
    fk: &ForeignKeyConstraint,
    parent_key: &[&Value<'_>],
    (action, statement): (spg_storage::FkAction, &str),
) -> EngineError {
    use spg_storage::FkAction::{NoAction, Restrict};
    if matches!(action, NoAction | Restrict) {
        let message = fk_restrict_message(cat, parent, child, child_name, fk, parent_key, action);
        return EngineError::Unsupported(message).on_table(child_name);
    }
    EngineError::Unsupported(alloc::format!(
        "{statement} on {parent:?}: cold-tier child row in {child_name:?} references the parent \
         key; cold-tier mutation by this FK action is not supported. Run COMPACT or move the \
         cold rows back to the hot tier and retry."
    ))
}
