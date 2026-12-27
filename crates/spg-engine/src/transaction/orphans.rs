//! The children a frozen snapshot hid from the statement that took their
//! parent's key away.
//!
//! A REPEATABLE READ transaction's DELETE acts on the children it sees. One
//! another transaction committed since is in the catalog COMMIT is about to
//! install, with no parent. PostgreSQL's DELETE fails there; here COMMIT does.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::snapshot::Snapshot;
use spg_storage::{ForeignKeyConstraint, Table, Value};

use crate::aggregate::encode_key_refs_into_in;
use crate::constraints::partition_fks::{referenced_columns, referenced_tables};
use crate::constraints::{enforce_fk_inserts, fk_deferred_in, lookup_row_position_in};
use crate::{Engine, TxId};

impl Engine {
    /// Why `tx`'s COMMIT would leave a child without its parent, if it would.
    pub(crate) fn orphans_at_commit(&self, tx: TxId, versions: &[u64]) -> Option<String> {
        let st = self.tx_catalogs.get(&tx)?;
        st.cached_snapshot.as_ref()?;
        let live = self.check_snapshot();
        let mysql = self.sess().speaks_mysql;
        for name in st.written_tables() {
            let Some(parent) = st.copy.catalog.get_by_key(&name) else {
                continue;
            };
            let targets = referenced_tables(&st.copy.catalog, &name);
            for child in st.copy.catalog.iter_tables() {
                let on = &child.schema().name;
                if st.unchecked_fk_tables.contains(on) {
                    continue;
                }
                // a key that did not fire left its children on purpose
                let unfired = |fk| st.unfired_fks.iter().any(|(t, f)| t == on && f == fk);
                let keys = (child.schema().foreign_keys.iter())
                    .filter(|fk| !fk_deferred_in(st, fk) && !unfired(*fk));
                for fk in keys {
                    let Some(columns) = referenced_columns(&st.copy.catalog, &targets, fk) else {
                        continue;
                    };
                    let lost = lost_keys(parent, &columns, versions, &live, mysql);
                    if lost.is_empty() {
                        continue;
                    }
                    let left: Vec<Vec<Value<'static>>> = (child.rows().iter().enumerate())
                        .filter(|(_, row)| {
                            lost.contains(&key_of(&row.values, &fk.local_columns, mysql))
                        })
                        .filter(|(pos, _)| child.is_row_visible(*pos, &live))
                        .map(|(_, row)| row.values.clone())
                        .collect();
                    let found = enforce_fk_inserts(
                        &st.copy.catalog,
                        &crate::bind_names::exact_name(&st.copy.catalog, on),
                        core::slice::from_ref(fk),
                        &left,
                        mysql,
                        &live,
                    );
                    if let Err(e) = found {
                        return Some(alloc::format!("{e}"));
                    }
                }
            }
        }
        None
    }

    /// Remember the keys referring to `table` that do not fire now (`which`:
    /// 2 for a delete, 3 for an update) and whose parent rows the statement
    /// takes away: COMMIT is not to look for their children.
    pub(crate) fn note_unfired_actions(
        &mut self,
        table: &str,
        which: usize,
        takes: &dyn Fn(&[usize]) -> bool,
    ) {
        let Some(tx) = self.current_tx else { return };
        let cat = self.active_catalog();
        let Some(key) = cat.get(table).map(|t| t.schema().name.as_str()) else {
            return;
        };
        let targets = referenced_tables(cat, key);
        let mut unfired: Vec<(String, ForeignKeyConstraint)> = Vec::new();
        for child in cat.iter_tables().map(spg_storage::Table::schema) {
            let keys = child.foreign_keys.iter().filter(|fk| {
                !self.fires_now(fk.ri_enabled[which])
                    && referenced_columns(cat, &targets, fk).is_some_and(|cols| takes(&cols))
            });
            unfired.extend(keys.map(|fk| (child.name.clone(), fk.clone())));
        }
        if let Some(st) = self.tx_catalogs.get_mut(&tx) {
            unfired.retain(|f| !st.unfired_fks.contains(f));
            st.unfired_fks.extend(unfired);
        }
    }
}

/// A row's key as its child and its parent both spell it: integers of any
/// width alike, and text folded on the MySQL side, where what the folding
/// alone makes equal is looked up before it counts.
fn key_of(row: &[Value<'static>], cols: &[usize], mysql: bool) -> String {
    let wide = |c: &usize| match row.get(*c) {
        Some(Value::SmallInt(n)) => Value::BigInt(i64::from(*n)),
        Some(Value::Int(n)) => Value::BigInt(i64::from(*n)),
        Some(v) => v.clone(),
        None => Value::Null,
    };
    let key: Vec<Value<'static>> = cols.iter().map(wide).collect();
    let mut out = String::new();
    encode_key_refs_into_in(&key.iter().collect::<Vec<_>>(), &mut out, mysql);
    out
}

/// The referenced keys that `versions` took out of `parent`, as
/// [`key_of`] writes them.
fn lost_keys(
    parent: &Table,
    columns: &[usize],
    versions: &[u64],
    live: &Snapshot,
    mysql: bool,
) -> BTreeSet<String> {
    let gone = (versions.iter()).flat_map(|&v| parent.extract_tx_writeset(v).tombstoned);
    let mut keys: BTreeMap<String, &[Value<'static>]> = BTreeMap::new();
    for row in gone.filter_map(|(_, pos)| parent.rows().get(pos as usize)) {
        keys.insert(key_of(&row.values, columns, mysql), &row.values);
    }
    keys.retain(|_, row| {
        let key: Vec<&Value> = columns.iter().map(|&c| &row[c]).collect();
        lookup_row_position_in(parent, columns, &key, live).is_none()
    });
    keys.into_keys().collect()
}
