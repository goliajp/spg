//! The order MySQL lists a table's keys in. Every MySQL DDL on a table
//! sorts its keys again, stably, and the table keeps that order until the
//! next one: unique keys first, among them those whose columns are all NOT
//! NULL, then the primary key, then those without a prefix part; full-text
//! keys after the other non-unique ones. The keys the table had come first
//! in their old order, the statement's new ones after in the order written.
//!
//! A column counts as NOT NULL for a key as the statement stood when it
//! reached that key: a table-level `PRIMARY KEY (b)` makes `b` NOT NULL for
//! the keys after it, so `UNIQUE (b)` written before it, or kept from before
//! an `ALTER … ADD PRIMARY KEY (b)`, sorts as a key over a nullable column
//! until the next DDL.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{AlterTableTarget, Statement, TableConstraint};
use spg_storage::{Catalog, IndexKind, Table};

use crate::Engine;
use crate::system_catalog::{CatalogIndex, mysql_index_name, mysql_is_primary};

/// What a statement's table looked like before it ran.
pub(crate) struct Before {
    table: String,
    keys: Vec<String>,
    nullable: Vec<(String, bool)>,
    /// how many of the statement's new unique keys are written before its primary key
    uniques_before_primary: usize,
    makes: Makes,
}

/// What a successful statement has made, unless it found that there.
enum Makes {
    /// a key of the table
    Key,
    Nothing,
}

impl Engine {
    /// The table a MySQL DDL statement sorts the keys of, as it was.
    pub(crate) fn mysql_keys_before(&self, stmt: &Statement) -> Option<Before> {
        if !self.sess().speaks_mysql {
            return None;
        }
        let cat = self.active_catalog();
        let (name, uniques_before_primary) = match stmt {
            Statement::CreateTable(c) => {
                let nullable = c
                    .columns
                    .iter()
                    .map(|c| (c.name.clone(), c.nullable))
                    .collect();
                let before = uniques_before(c.table_constraints.iter());
                return Some(Before {
                    table: c.name.clone(),
                    keys: Vec::new(),
                    nullable,
                    uniques_before_primary: before,
                    makes: Makes::Nothing,
                });
            }
            Statement::AlterTable(a) if !a.view => {
                let added = a.targets.iter().filter_map(|t| match t {
                    AlterTableTarget::AddTableConstraint { constraint, .. } => Some(constraint),
                    _ => None,
                });
                (&a.name, uniques_before(added))
            }
            Statement::CreateIndex(c) => (&c.table, 0),
            Statement::DropIndex { table: Some(t), .. } => (t, 0),
            _ => return None,
        };
        let t = cat.get(name)?;
        let mut keys: Vec<String> = shown_order(cat, t).iter().map(mysql_index_name).collect();
        if let Statement::AlterTable(a) = stmt {
            for target in &a.targets {
                if let AlterTableTarget::RenameIndex { old, new } = target {
                    keys.iter_mut()
                        .filter(|k| k.eq_ignore_ascii_case(old))
                        .for_each(|k| k.clone_from(new));
                }
            }
        }
        let nullable = t
            .schema()
            .columns
            .iter()
            .map(|c| (c.name.clone(), c.nullable))
            .collect();
        Some(Before {
            table: name.clone(),
            keys,
            nullable,
            uniques_before_primary,
            makes: match stmt {
                Statement::CreateIndex(c) if c.if_not_exists => Makes::Key,
                _ => Makes::Nothing,
            },
        })
    }

    /// Sorts the keys of the table `before` names as MySQL does after a DDL;
    /// one that found its index there leaves them as they are.
    pub(crate) fn sort_mysql_keys(&mut self, before: Before) {
        let cat = self.active_catalog();
        let Some(t) = cat.get(&before.table) else {
            return;
        };
        let key = t.schema().name.clone();
        if matches!(before.makes, Makes::Key)
            && crate::system_catalog::table_indexes(cat, &key).len() == before.keys.len()
        {
            return;
        }
        let order = sorted(cat, t, &before);
        if let Some(t) = self.active_catalog_mut().get_by_key_mut(&key) {
            t.schema_mut().mysql_key_order = order;
        }
    }
}

fn uniques_before<'a>(added: impl Iterator<Item = &'a TableConstraint>) -> usize {
    added
        .take_while(|c| !matches!(c, TableConstraint::PrimaryKey { .. }))
        .filter(|c| matches!(c, TableConstraint::Unique { .. }))
        .count()
}

fn sorted(cat: &Catalog, t: &Table, before: &Before) -> Vec<String> {
    let mut all = crate::system_catalog::table_indexes(cat, &t.schema().name);
    computed_order(&mut all);
    let named: Vec<(String, &CatalogIndex)> =
        all.iter().map(|i| (mysql_index_name(i), i)).collect();
    // the keys the table had, in their order, then the statement's own
    let old = |n: &String| before.keys.iter().position(|k| k == n);
    let mut walk: Vec<&(String, &CatalogIndex)> = named.iter().collect();
    walk.sort_by_key(|(n, _)| old(n).unwrap_or(usize::MAX));
    let new_primary = named
        .iter()
        .find(|(n, i)| mysql_is_primary(i) && old(n).is_none());
    let made_not_null = |pos: usize| {
        let col = &t.schema().columns[pos];
        new_primary.is_some_and(|(_, p)| p.columns.contains(&pos))
            && before
                .nullable
                .iter()
                .any(|(n, null)| *n == col.name && *null)
    };
    let mut new_uniques = 0;
    let mut ranked: Vec<((bool, bool, bool, bool, bool), &String)> = Vec::new();
    for (name, i) in walk {
        let ahead_of_primary = if old(name).is_some() {
            true
        } else if i.is_unique && !mysql_is_primary(i) {
            new_uniques += 1;
            new_uniques <= before.uniques_before_primary
        } else {
            false
        };
        let nullable = i.columns.iter().any(|&p| {
            t.schema().columns.get(p).is_none_or(|c| c.nullable)
                || (ahead_of_primary && made_not_null(p))
        });
        let unique = i.is_unique;
        let rank = (
            !unique,
            unique && nullable,
            unique && !mysql_is_primary(i),
            unique && has_prefix(t, i),
            fulltext(t, i),
        );
        ranked.push((rank, name));
    }
    ranked.sort_by_key(|(rank, _)| *rank);
    ranked.into_iter().map(|(_, n)| n.clone()).collect()
}

/// The keys of `t` in the order SHOW INDEX lists them: the order the last
/// MySQL DDL left, then any key it does not name in the computed order.
pub(crate) fn shown_order(cat: &Catalog, t: &Table) -> Vec<CatalogIndex> {
    let mut listed = crate::system_catalog::table_indexes(cat, &t.schema().name);
    computed_order(&mut listed);
    let kept = &t.schema().mysql_key_order;
    listed.sort_by_key(|i| {
        kept.iter()
            .position(|k| *k == mysql_index_name(i))
            .unwrap_or(usize::MAX)
    });
    listed
}

/// PRIMARY, then the other unique keys as they were made, then the rest.
fn computed_order(all: &mut [CatalogIndex]) {
    all.sort_by_key(|i| match (mysql_is_primary(i), i.is_unique) {
        (true, _) => (0, 0),
        (false, true) => (1, i.backs_constraint.unwrap_or(usize::MAX)),
        (false, false) => (2, 0),
    });
}

fn storage<'t>(t: &'t Table, i: &CatalogIndex) -> Option<&'t spg_storage::Index> {
    t.indices().iter().find(|s| s.name == i.name)
}

pub(super) fn has_prefix(t: &Table, i: &CatalogIndex) -> bool {
    storage(t, i).is_some_and(|s| (0..i.columns.len()).any(|k| s.part_prefix(k).is_some()))
}

pub(super) fn fulltext(t: &Table, i: &CatalogIndex) -> bool {
    storage(t, i).is_some_and(|s| matches!(s.kind, IndexKind::GinFulltext(_)))
}
