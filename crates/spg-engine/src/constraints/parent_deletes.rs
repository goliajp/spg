//! Foreign key actions for deleted parent rows.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_storage::{Catalog, Value};

use super::{
    ChildPlan, FkChildAction, FkChildStep, InFlight, ParentKeyView, RowFate, SetNullPlan,
    SetValuePlan, fk_restrict_message, iter_cold_rows_of_parent, partition_fks,
    replacement_key_is_visible, row_fate, set_null_steps, set_value_steps, stored_key,
};
use crate::EngineError;

/// The FK fallout of a DELETE on a parent: RESTRICT / NO ACTION refuse, CASCADE
/// deletes the children (recursively), SET NULL / SET DEFAULT rewrite them.
pub(crate) fn plan_fk_parent_deletions(
    catalog: &Catalog,
    parent_table_name: &str,
    to_delete_positions: &[usize],
    to_delete_rows: &[Vec<Value<'static>>],
    (live, keys): (&spg_storage::snapshot::Snapshot, ParentKeyView),
    fires: &dyn Fn(u8) -> bool,
) -> Result<ChildPlan, EngineError> {
    if to_delete_rows.is_empty() {
        return Ok(ChildPlan::Steps(Vec::new(), Vec::new()));
    }
    let parent_table_name = stored_key(catalog, parent_table_name);
    let parent_table_name = parent_table_name.as_str();
    let mut waits = InFlight::default();
    let mut removes = Vec::new();
    let mut delete_plan: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    // setnull / setdefault keyed by child_table → (row_idx, col_idx) → optional default
    let mut setnull_plan: BTreeMap<String, BTreeSet<(usize, usize)>> = BTreeMap::new();
    let mut setdefault_plan: BTreeMap<String, BTreeMap<(usize, usize), Value>> = BTreeMap::new();
    let mut visited: BTreeSet<(String, usize)> = BTreeSet::new();
    for &p in to_delete_positions {
        visited.insert((parent_table_name.to_string(), p));
    }
    let mut work: Vec<(String, Vec<Value<'static>>)> = to_delete_rows
        .iter()
        .map(|r| (parent_table_name.to_string(), r.clone()))
        .collect();
    while let Some((cur_parent, parent_row)) = work.pop() {
        let parents = partition_fks::referenced_tables(catalog, &cur_parent);
        // 9.1.1 — see `plan_fk_parent_updates`: once per deleted row,
        // so the name list was an allocation and a resolution per table
        // per row.
        for child in catalog.iter_tables() {
            if !child
                .schema()
                .foreign_keys
                .iter()
                .any(|fk| parents.contains(&fk.parent_table.as_str()))
            {
                continue;
            }
            let child_name = child.schema().name.clone();
            for fk in &child.schema().foreign_keys {
                let Some(columns) = partition_fks::referenced_columns(catalog, &parents, fk) else {
                    continue;
                };
                if !fires(fk.ri_enabled[2]) {
                    continue;
                }
                let parent_key: Vec<&Value> = columns.iter().map(|&pi| &parent_row[pi]).collect();
                if parent_key.iter().any(|v| matches!(v, Value::Null)) {
                    continue;
                }
                if fk.on_delete == spg_storage::FkAction::NoAction
                    && matches!(keys, ParentKeyView::Written)
                    && replacement_key_is_visible(catalog, fk, &parent_key, live)
                {
                    continue;
                }
                if let Some(parent) = catalog.get_by_key(&cur_parent) {
                    removes.push(crate::fk_claims::ref_key(parent, &columns, &parent_row));
                }
                // this planner cannot write cold rows: a cold child referencing
                // the parent is refused rather than left orphaned or unchecked
                if iter_cold_rows_of_parent(catalog, child).iter().any(|crow| {
                    fk.local_columns
                        .iter()
                        .enumerate()
                        .all(|(i, &li)| crow.values.get(li) == Some(parent_key[i]))
                }) {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "DELETE on {cur_parent:?}: cold-tier child row in {child_name:?} \
                         references the doomed parent key; cold-tier mutation by this \
                         FK action is a v7.37 candidate. Run COMPACT or move the cold \
                         rows back to the hot tier and retry."
                    )));
                }
                for (child_row_idx, child_row) in child.rows().iter().enumerate() {
                    if child_name == cur_parent
                        && visited.contains(&(child_name.clone(), child_row_idx))
                    {
                        continue;
                    }
                    let matches_key = fk
                        .local_columns
                        .iter()
                        .enumerate()
                        .all(|(i, &li)| child_row.values.get(li) == Some(parent_key[i]));
                    if !matches_key {
                        continue;
                    }
                    // 9.2.0 — only a row that is there counts; one a
                    // transaction still running inserts or removes
                    // decides nothing until it ends. (Every version used
                    // to count, the dead ones included: a parent whose
                    // child had been deleted could not be deleted.)
                    match row_fate(child, child_row_idx, live) {
                        RowFate::Live => {}
                        RowFate::Leaving(x) | RowFate::Arriving(x) => {
                            waits.add(x);
                            continue;
                        }
                        RowFate::Dead => continue,
                    }
                    match fk.on_delete {
                        spg_storage::FkAction::Restrict | spg_storage::FkAction::NoAction => {
                            // v7.39 (SQLSTATE fidelity) — PG's exact phrasing.
                            return Err(EngineError::Unsupported(fk_restrict_message(
                                catalog,
                                &cur_parent,
                                child,
                                &child_name,
                                fk,
                                &parent_key,
                                fk.on_delete,
                            ))
                            .on_table(&child_name));
                        }
                        // one level: the caller follows the rows that did go
                        spg_storage::FkAction::Cascade => {
                            if visited.insert((child_name.clone(), child_row_idx)) {
                                delete_plan
                                    .entry(child_name.clone())
                                    .or_default()
                                    .insert(child_row_idx);
                            }
                        }
                        spg_storage::FkAction::SetNull => {
                            // Verify every local FK column is NULL-able.
                            for &li in &fk.local_columns {
                                let col = child.schema().columns.get(li).ok_or_else(|| {
                                    EngineError::Unsupported(alloc::format!(
                                        "FK local column {li} missing in {child_name:?}"
                                    ))
                                })?;
                                if !col.nullable {
                                    return Err(EngineError::Unsupported(alloc::format!(
                                        "FOREIGN KEY ON DELETE SET NULL: column \
                                         {child_name:?}.{:?} is NOT NULL — cannot SET NULL",
                                        col.name,
                                    )));
                                }
                            }
                            let entry = setnull_plan.entry(child_name.clone()).or_default();
                            for &li in &fk.local_columns {
                                entry.insert((child_row_idx, li));
                            }
                        }
                        spg_storage::FkAction::SetDefault => {
                            // Resolve the DEFAULT for every local FK col.
                            let entry = setdefault_plan.entry(child_name.clone()).or_default();
                            for &li in &fk.local_columns {
                                let col = child.schema().columns.get(li).ok_or_else(|| {
                                    EngineError::Unsupported(alloc::format!(
                                        "FK local column {li} missing in {child_name:?}"
                                    ))
                                })?;
                                let default = col.default.clone().ok_or_else(|| {
                                    EngineError::Unsupported(alloc::format!(
                                        "FOREIGN KEY ON DELETE SET DEFAULT: column \
                                         {child_name:?}.{:?} has no DEFAULT declared",
                                        col.name,
                                    ))
                                })?;
                                entry.insert((child_row_idx, li), default);
                            }
                        }
                    }
                }
            }
        }
    }
    let steps = deletion_steps(delete_plan, setnull_plan, setdefault_plan);
    Ok(ChildPlan::of(steps, removes, waits))
}

fn deletion_steps(
    delete_plan: BTreeMap<String, BTreeSet<usize>>,
    setnull_plan: SetNullPlan,
    setdefault_plan: SetValuePlan,
) -> Vec<FkChildStep> {
    // null and default rewrites precede the child deletes
    let mut steps: Vec<_> = set_null_steps(setnull_plan)
        .chain(set_value_steps(setdefault_plan))
        .collect();
    for (child_table, positions) in delete_plan {
        steps.push(FkChildStep {
            child_table,
            action: FkChildAction::Delete {
                positions: positions.into_iter().collect(),
            },
        });
    }
    steps
}
