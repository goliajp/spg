//! Physical members of the partition tree a foreign key references.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::snapshot::Snapshot;
use spg_storage::{Catalog, ForeignKeyConstraint, PartitionRole, Row, Table, Value};

use super::{InFlight, KeyThere, iter_cold_rows_of_parent, parent_key_stands};

/// The written partition and every partitioned relation that contains it.
pub(crate) fn referenced_tables<'a>(cat: &'a Catalog, key: &'a str) -> Vec<&'a str> {
    let mut keys = alloc::vec![key];
    let mut current = key;
    while let Some(
        PartitionRole::Range { parent_name, .. }
        | PartitionRole::List { parent_name, .. }
        | PartitionRole::Hash { parent_name, .. }
        | PartitionRole::Default { parent_name },
    ) = cat
        .get_by_key(current)
        .and_then(|t| t.schema().partition_role.as_ref())
    {
        keys.push(parent_name);
        current = parent_name;
    }
    keys
}

/// A partition attached after creation can store the columns in a different order.
pub(super) fn physical_columns<'a>(
    root: &Table,
    leaf: &Table,
    columns: &'a [usize],
) -> Option<Cow<'a, [usize]>> {
    if root.schema().name == leaf.schema().name {
        return Some(Cow::Borrowed(columns));
    }
    columns
        .iter()
        .map(|&pos| {
            let name = &root.schema().columns.get(pos)?.name;
            leaf.schema().column_position(name)
        })
        .collect::<Option<Vec<_>>>()
        .map(Cow::Owned)
}

pub(crate) fn referenced_columns<'a>(
    cat: &Catalog,
    keys: &[&str],
    fk: &'a ForeignKeyConstraint,
) -> Option<Cow<'a, [usize]>> {
    if keys[0] == fk.parent_table {
        return Some(Cow::Borrowed(&fk.parent_columns));
    }
    if !keys.contains(&fk.parent_table.as_str()) {
        return None;
    }
    physical_columns(
        cat.get_by_key(&fk.parent_table)?,
        cat.get_by_key(keys[0])?,
        &fk.parent_columns,
    )
}

pub(super) struct Leaf<'a> {
    table: &'a Table,
    columns: Cow<'a, [usize]>,
    cold_rows: Vec<Row<'static>>,
}

fn leaves_under<'a>(
    cat: &'a Catalog,
    subtree: &str,
    referenced: &Table,
    columns: &'a [usize],
) -> Vec<Leaf<'a>> {
    crate::partition_prune::kept_leaves(cat, subtree, None)
        .unwrap_or_else(|| alloc::vec![String::from(subtree)])
        .into_iter()
        .filter_map(|name| {
            let table = cat.get_by_key(&name)?;
            Some(Leaf {
                table,
                columns: physical_columns(referenced, table, columns)?,
                cold_rows: iter_cold_rows_of_parent(cat, table),
            })
        })
        .collect()
}

pub(super) fn leaves<'a>(cat: &'a Catalog, root: &Table, columns: &'a [usize]) -> Vec<Leaf<'a>> {
    leaves_under(cat, &root.schema().name, root, columns)
}

/// A partition cannot leave while a foreign key points into its subtree.
pub(crate) fn refuse_referenced_detach(
    cat: &Catalog,
    detached: &str,
    live: &Snapshot,
) -> Result<(), crate::EngineError> {
    let targets = referenced_tables(cat, detached);
    for child in cat.iter_tables() {
        for fk in &child.schema().foreign_keys {
            if fk.parent_table == detached || !targets.contains(&fk.parent_table.as_str()) {
                continue;
            }
            let Some(parent) = cat.get_by_key(&fk.parent_table) else {
                continue;
            };
            let leaves = leaves_under(cat, detached, parent, &fk.parent_columns);
            let cold = iter_cold_rows_of_parent(cat, child);
            let visible = child.scan_visible(live).map(|(_, row)| row);
            for row in visible.chain(cold.iter()) {
                let key: Vec<&Value<'_>> =
                    fk.local_columns.iter().map(|&p| &row.values[p]).collect();
                if key.iter().any(|v| v.is_null()) {
                    continue;
                }
                let (presence, _) = find(&leaves, &key, live, &mut InFlight::default());
                if matches!(presence, KeyThere::Yes(_)) {
                    return Err(detach_error(cat, detached, child, fk, parent, &key));
                }
            }
        }
    }
    Ok(())
}

fn detach_error(
    cat: &Catalog,
    detached: &str,
    child: &Table,
    fk: &ForeignKeyConstraint,
    parent: &Table,
    key: &[&Value<'_>],
) -> crate::EngineError {
    let con = action_name(cat, child, fk, detached);
    let columns: Vec<&str> = fk
        .parent_columns
        .iter()
        .map(|&p| parent.schema().columns[p].name.as_str())
        .collect();
    let values: Vec<String> = key.iter().map(|v| super::key_text(v)).collect();
    let partition = spg_storage::shown_relname(detached);
    let child_name = spg_storage::shown_relname(&child.schema().name);
    crate::EngineError::Raised {
        sqlstate: "23503".into(),
        message: alloc::format!(
            "removing partition {partition:?} violates foreign key constraint {con:?} \
             DETAIL: Key ({})=({}) is still referenced from table {child_name:?}.",
            columns.join(", "),
            values.join(", "),
        ),
    }
    .on_table(&child.schema().name)
}

/// A reference claims the key in the physical relation where parent writes check it.
pub(super) fn find(
    leaves: &[Leaf<'_>],
    key: &[&Value<'_>],
    live: &Snapshot,
    pending: &mut InFlight,
) -> (KeyThere, Option<crate::fk_claims::RefKey>) {
    let mut result = KeyThere::No;
    for leaf in leaves {
        let matches = |row: &Row<'_>| {
            leaf.columns
                .iter()
                .zip(key)
                .all(|(&pos, value)| row.values.get(pos) == Some(*value))
        };
        let hot: Vec<usize> = leaf
            .table
            .rows()
            .iter()
            .enumerate()
            .filter_map(|(pos, row)| matches(row).then_some(pos))
            .collect();
        let there = if leaf.cold_rows.iter().any(matches) {
            KeyThere::Yes(None)
        } else {
            parent_key_stands(leaf.table, &hot, live, pending)
        };
        match there {
            KeyThere::Yes(pos) => {
                let claim = pos
                    .and_then(|p| leaf.table.rows().get(p))
                    .map(|row| crate::fk_claims::ref_key(leaf.table, &leaf.columns, &row.values));
                return (there, claim);
            }
            KeyThere::Undecided => result = there,
            KeyThere::No => {}
        }
    }
    (result, None)
}

/// The referencing table's constraint for actions fired by this partition.
pub(super) fn action_name(
    cat: &Catalog,
    child: &Table,
    fk: &ForeignKeyConstraint,
    on: &str,
) -> String {
    let name = crate::system_catalog::pg_fk_conname(child, fk, &child.schema().name);
    if on == fk.parent_table {
        return name;
    }
    let mut pending = crate::partition::children_of_parent(cat, &fk.parent_table);
    pending.reverse();
    let mut position = 0;
    while let Some(partition) = pending.pop() {
        position += 1;
        if partition == on {
            return alloc::format!("{name}_{position}");
        }
        let children = crate::partition::children_of_parent(cat, &partition);
        pending.extend(children.into_iter().rev());
    }
    name
}
