//! The catalog's registries at a transaction's COMMIT, reconciled with
//! what other connections committed meanwhile.
//!
//! A transaction works on its own copy of the catalog. A COMMIT that has
//! to install that copy (one that ran DDL) used to install the registries
//! outside the table map whole, so a function, a schema, a comment, a role
//! setting or a GRANT another connection committed while it ran vanished.
//! PostgreSQL keeps both. Each registry is now merged three ways against
//! the committed catalog the copy was last aligned with: what the
//! transaction left as it found it is taken from the latest commit, what
//! it changed keeps its own.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

use crate::{Catalog, CowMeta};

impl<T> CowMeta<T> {
    /// The same shared value, known without comparing it.
    fn same_arc(&self, other: &Self) -> bool {
        matches!((self, other), (CowMeta::Shared(a), CowMeta::Shared(b)) if alloc::sync::Arc::ptr_eq(a, b))
    }
}

/// Whether the transaction left a registry as it found it.
fn untouched<T: PartialEq>(mine: &CowMeta<T>, start: &CowMeta<T>) -> bool {
    mine.same_arc(start) || **mine == **start
}

fn merge_map<K: Ord + Clone, V: Clone + PartialEq>(
    mine: &mut CowMeta<BTreeMap<K, V>>,
    theirs: &CowMeta<BTreeMap<K, V>>,
    start: &CowMeta<BTreeMap<K, V>>,
) {
    if untouched(mine, start) {
        *mine = theirs.clone();
        return;
    }
    let keys: BTreeSet<K> = mine
        .keys()
        .chain(theirs.keys())
        .chain(start.keys())
        .cloned()
        .collect();
    let m = mine.make_mut();
    for k in keys {
        if m.get(&k) != start.get(&k) {
            continue;
        }
        match theirs.get(&k) {
            Some(v) => {
                m.insert(k, v.clone());
            }
            None => {
                m.remove(&k);
            }
        }
    }
}

fn merge_set<K: Ord + Clone>(
    mine: &mut CowMeta<BTreeSet<K>>,
    theirs: &CowMeta<BTreeSet<K>>,
    start: &CowMeta<BTreeSet<K>>,
) {
    if untouched(mine, start) {
        *mine = theirs.clone();
        return;
    }
    let keys: BTreeSet<K> = mine
        .iter()
        .chain(theirs.iter())
        .chain(start.iter())
        .cloned()
        .collect();
    let m = mine.make_mut();
    for k in keys {
        if m.contains(&k) != start.contains(&k) {
            continue;
        }
        if theirs.contains(&k) {
            m.insert(k);
        } else {
            m.remove(&k);
        }
    }
}

/// A list the transaction changed is its own; one it did not is theirs.
fn merge_whole<T: Clone + PartialEq>(
    mine: &mut CowMeta<Vec<T>>,
    theirs: &CowMeta<Vec<T>>,
    start: &CowMeta<Vec<T>>,
) {
    if untouched(mine, start) {
        *mine = theirs.clone();
    }
}

impl Catalog {
    /// Reconcile the registries outside the table map with `base`, the
    /// latest committed catalog; `start` is the committed catalog this
    /// copy was last aligned with.
    pub fn merge_registries_from(&mut self, base: &Catalog, start: &Catalog) {
        merge_map(&mut self.functions, &base.functions, &start.functions);
        merge_map(&mut self.comments, &base.comments, &start.comments);
        merge_map(
            &mut self.db_role_settings,
            &base.db_role_settings,
            &start.db_role_settings,
        );
        merge_map(
            &mut self.replication_slots,
            &base.replication_slots,
            &start.replication_slots,
        );
        merge_map(
            &mut self.large_objects,
            &base.large_objects,
            &start.large_objects,
        );
        merge_set(&mut self.schemas, &base.schemas, &start.schemas);
        merge_map(&mut self.schema_acls, &base.schema_acls, &start.schema_acls);
        merge_map(
            &mut self.default_acls,
            &base.default_acls,
            &start.default_acls,
        );
        merge_set(
            &mut self.created_databases,
            &base.created_databases,
            &start.created_databases,
        );
        merge_whole(&mut self.triggers, &base.triggers, &start.triggers);
        merge_whole(&mut self.rules, &base.rules, &start.rules);
        merge_whole(
            &mut self.statistics_ext,
            &base.statistics_ext,
            &start.statistics_ext,
        );
        merge_whole(
            &mut self.database_acl,
            &base.database_acl,
            &start.database_acl,
        );
    }
}
