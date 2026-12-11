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

use crate::{Catalog, CowMeta};

impl<T> CowMeta<T> {
    /// The same shared value, known without comparing it.
    pub(crate) fn same_arc(&self, other: &Self) -> bool {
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

/// [`merge_map`] for the OID registry, which is kept both ways.
fn merge_oids(
    mine: &mut CowMeta<crate::oid_map::OidMap>,
    theirs: &CowMeta<crate::oid_map::OidMap>,
    start: &CowMeta<crate::oid_map::OidMap>,
) {
    if untouched(mine, start) {
        *mine = theirs.clone();
        return;
    }
    let keys: BTreeSet<_> = (mine.keys().chain(theirs.keys()).chain(start.keys()))
        .cloned()
        .collect();
    let m = mine.make_mut();
    for k in keys {
        if m.get(&k) != start.get(&k) {
            continue;
        }
        match theirs.get(&k) {
            Some(v) => {
                m.insert(k, *v);
                // a temporary number taken from theirs keeps its place
                if let Some(at) = theirs.made_at(*v) {
                    m.note_made_at(*v, at);
                }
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
    mine: &mut CowMeta<T>,
    theirs: &CowMeta<T>,
    start: &CowMeta<T>,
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
        self.merge_oids(base, start);
        merge_map(&mut self.schema_acls, &base.schema_acls, &start.schema_acls);
        merge_map(&mut self.object_acls, &base.object_acls, &start.object_acls);
        merge_map(
            &mut self.builtin_acls,
            &base.builtin_acls,
            &start.builtin_acls,
        );
        merge_map(
            &mut self.view_column_acls,
            &base.view_column_acls,
            &start.view_column_acls,
        );
        merge_map(&mut self.user_casts, &base.user_casts, &start.user_casts);
        merge_map(
            &mut self.user_operators,
            &base.user_operators,
            &start.user_operators,
        );
        merge_map(
            &mut self.event_triggers,
            &base.event_triggers,
            &start.event_triggers,
        );
        merge_map(&mut self.ts_dicts, &base.ts_dicts, &start.ts_dicts);
        merge_map(
            &mut self.view_options,
            &base.view_options,
            &start.view_options,
        );
        merge_map(
            &mut self.view_defaults,
            &base.view_defaults,
            &start.view_defaults,
        );
        merge_map(
            &mut self.default_acls,
            &base.default_acls,
            &start.default_acls,
        );
        self.merge_home_database(base, start);
        merge_map(&mut self.temp_slots, &base.temp_slots, &start.temp_slots);
        merge_map(
            &mut self.temp_slot_databases,
            &base.temp_slot_databases,
            &start.temp_slot_databases,
        );
        merge_set(
            &mut self.created_databases,
            &base.created_databases,
            &start.created_databases,
        );
        merge_map(
            &mut self.mysql_collations,
            &base.mysql_collations,
            &start.mysql_collations,
        );
        merge_whole(&mut self.triggers, &base.triggers, &start.triggers);
        merge_whole(&mut self.rules, &base.rules, &start.rules);
        merge_whole(
            &mut self.statistics_ext,
            &base.statistics_ext,
            &start.statistics_ext,
        );
        merge_whole(
            &mut self.publications,
            &base.publications,
            &start.publications,
        );
        merge_whole(
            &mut self.database_acl,
            &base.database_acl,
            &start.database_acl,
        );
    }
}

impl Catalog {
    /// The OID registry: three-way like the others, and when both sides
    /// handed out numbers from the same starting point, this side's are
    /// renumbered after the other's, in the order they were given — the
    /// numbers a recovery replaying the two commits in order hands out.
    fn merge_oids(&mut self, base: &Catalog, start: &Catalog) {
        let mine_from = start.next_oid;
        let mine_to = self.next_oid;
        // What this side handed out. It comes out before the three-way
        // merge and goes back after: when both sides allocated, one number
        // names a different object on each, and a key that embeds its
        // parent's number (an enum label's) is then spelled the same way on
        // both — the merge would keep this side's and lose the other's.
        let mut mine: alloc::vec::Vec<((crate::OidClass, alloc::string::String), u32)> = self
            .oids
            .iter()
            .filter(|(k, o)| (mine_from..mine_to).contains(*o) && !start.oids.contains_key(k))
            .map(|(k, o)| (k.clone(), *o))
            .collect();
        let renumbered: BTreeMap<u32, u32> = if base.next_oid == mine_from {
            BTreeMap::new()
        } else {
            mine.sort_by_key(|(_, o)| *o);
            mine.iter()
                .zip(base.next_oid..)
                .map(|((_, old), new)| (*old, new))
                .collect()
        };
        if !renumbered.is_empty() {
            self.remap_cluster_index_oids(mine.iter().map(|(key, oid)| (key, oid)), &renumbered);
        }
        if !mine.is_empty() {
            let oids = self.oids.make_mut();
            for (key, _) in &mine {
                oids.remove(key);
            }
        }
        // this side's places move with its numbers; theirs, merged in
        // below, are already in the committed numbering
        if let Some(last) = renumbered.values().max() {
            let next = last + 1;
            self.oids
                .make_mut()
                .replace_made_at(&renumbered, mine_to, next);
        }
        merge_oids(&mut self.oids, &base.oids, &start.oids);
        if mine_to == mine_from {
            self.next_oid = base.next_oid;
            return;
        }
        let oids = self.oids.make_mut();
        for ((class, key), old) in mine {
            let key = crate::oids::with_parent_renumbered(class, key, &renumbered);
            oids.insert((class, key), renumbered.get(&old).copied().unwrap_or(old));
        }
        if let Some(last) = renumbered.values().max() {
            self.next_oid = last + 1;
        }
    }
}
