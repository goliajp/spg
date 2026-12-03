//! What `DROP COLUMN` settles beyond its own table.
//!
//! Constraints hold columns by position, and dropping a column moved
//! every later one down: a foreign key of another table that read this
//! one went on reading the position, so it checked the next column over
//! (a valid key refused, a missing one accepted), and a partitioned
//! table's key did the same (every insert then found no partition).
//! PostgreSQL also refuses to drop a partition key column, a column a
//! partition or an inheritance child inherited, and a column another
//! table's foreign key references unless CASCADE takes the key with it;
//! and dropping a column from a parent drops it from the children that
//! have it from that parent alone (`inherited_columns`).

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::namespace::bare_of;
use spg_storage::PartitionRole;

use super::inherited_columns::inherit_count;
use crate::{Engine, EngineError};

/// Where a `DROP COLUMN` goes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reach {
    /// `ALTER TABLE ONLY`: this table; its children keep the column.
    Only,
    /// This table and, through it, its children.
    Children,
    /// Reached from a parent: as `Children`, but the column may be one
    /// this table inherited.
    FromParent,
}

impl Engine {
    /// `ALTER TABLE tbl DROP COLUMN column`, with what goes with it.
    pub(crate) fn drop_column_from(
        &mut self,
        tbl: &str,
        column: String,
        if_exists: bool,
        cascade: bool,
        reach: Reach,
    ) -> Result<(), EngineError> {
        let found = self.active_catalog().get(tbl).and_then(|t| {
            let pos = t
                .schema()
                .columns
                .iter()
                .position(|c| c.name.eq_ignore_ascii_case(&column))?;
            Some((
                t.schema().name.clone(),
                pos,
                t.schema().columns[pos].name.clone(),
            ))
        });
        let Some((key, pos, name)) = found else {
            // the table's own lookup answers for a missing one
            return self.drop_column_and_its_stats(tbl, column, if_exists, cascade);
        };
        self.refuse_structural_drop(&key, &name, pos, reach == Reach::FromParent)?;
        let children = crate::partition::children_of_parent(self.active_catalog(), &key);
        let partitioned = self
            .active_catalog()
            .get_by_key(&key)
            .is_some_and(|t| t.schema().partitioned_as().is_some());
        if reach == Reach::Only && partitioned && !children.is_empty() {
            return Err(EngineError::Unsupported(String::from(
                "cannot drop column from only the partitioned table when partitions exist\n\
                 HINT:  Do not specify the ONLY keyword.",
            )));
        }
        let doomed = self.keys_reading_column(&key, pos);
        if !doomed.is_empty() && !cascade {
            let detail: Vec<String> = doomed
                .iter()
                .map(|(t, c)| {
                    alloc::format!(
                        "constraint {c} on table {} depends on column {name} of table {}",
                        bare_of(t),
                        bare_of(&key)
                    )
                })
                .collect();
            // reached from a parent, PostgreSQL names no single object
            let head = if reach == Reach::FromParent {
                String::from("cannot drop desired object(s) because other objects depend on them")
            } else {
                alloc::format!(
                    "cannot drop column {name} of table {} because other objects depend on it",
                    bare_of(&key)
                )
            };
            return Err(EngineError::Unsupported(alloc::format!(
                "{head}\nDETAIL:  {}\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
                detail.join("\n")
            )));
        }
        self.settle_published_column(&key, &name, cascade)?;
        self.drop_foreign_keys(&doomed);
        for child in children {
            // ONLY: the child keeps the column as its own, which the rule
            // below then leaves
            if reach == Reach::Only {
                self.declare_columns(&child, core::slice::from_ref(&name), true);
            }
            let cat = self.active_catalog();
            let Some(t) = cat.get_by_key(&child) else {
                continue;
            };
            let inherited_only = t.schema().columns.iter().any(|c| {
                c.name == name
                    && !c.declared_locally
                    && inherit_count(cat, t, &name, Some(&key)) == 0
            });
            if inherited_only {
                let child = crate::bind_names::exact_name(cat, &child);
                self.drop_column_from(&child, name.clone(), false, cascade, Reach::FromParent)?;
            }
        }
        let exact = crate::bind_names::exact_name(self.active_catalog(), &key);
        self.drop_column_and_its_stats(&exact, name.clone(), false, cascade)?;
        self.active_catalog_mut().shift_fk_parent_columns(&key, pos);
        Ok(())
    }

    /// PostgreSQL's refusals for a column the table's structure rests on.
    fn refuse_structural_drop(
        &self,
        key: &str,
        name: &str,
        pos: usize,
        inherited: bool,
    ) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let Some(t) = cat.get_by_key(key) else {
            return Ok(());
        };
        let refuse = |msg: String| Err(EngineError::Unsupported(msg));
        if let Some(PartitionRole::Parent {
            key_column_positions,
            ..
        }) = t.schema().partitioned_as()
            && key_column_positions.contains(&pos)
        {
            return refuse(alloc::format!(
                "cannot drop column \"{name}\" because it is part of the partition key of relation \"{}\"",
                bare_of(key)
            ));
        }
        match &t.schema().partition_role {
            Some(
                PartitionRole::Range { .. }
                | PartitionRole::List { .. }
                | PartitionRole::Hash { .. }
                | PartitionRole::Default { .. },
            ) if !inherited => refuse(alloc::format!("cannot drop inherited column \"{name}\"")),
            Some(PartitionRole::Inherits { parent_names })
                if !inherited
                    && parent_names.iter().any(|p| {
                        crate::partition::keyed(cat, p)
                            .is_some_and(|pt| pt.schema().columns.iter().any(|c| c.name == name))
                    }) =>
            {
                refuse(alloc::format!("cannot drop inherited column \"{name}\""))
            }
            _ => Ok(()),
        }
    }

    /// The foreign keys, `(table, constraint)`, that read column `pos` of
    /// `parent`.
    fn keys_reading_column(&self, parent: &str, pos: usize) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for t in self.active_catalog().iter_tables() {
            let tname = bare_of(&t.schema().name);
            for fk in &t.schema().foreign_keys {
                if fk.parent_table == parent && fk.parent_columns.contains(&pos) {
                    let name = crate::system_catalog::pg_fk_conname(t, fk, tname);
                    out.push((t.schema().name.clone(), name));
                }
            }
        }
        out
    }

    /// Drop the named foreign keys, with PostgreSQL's CASCADE notice.
    /// Drop the views that read `column` of `tbl`, saying so when
    /// `notify`, as a CASCADE does.
    pub(crate) fn drop_views_reading(
        &mut self,
        tbl: &str,
        column: &str,
        notify: bool,
    ) -> Result<(), EngineError> {
        let readers = self.views_reading(tbl, column);
        if notify {
            let listed: Vec<(&'static str, String)> = readers
                .iter()
                .map(|(kind, v)| (*kind, spg_sql::namespace::display_key(v)))
                .collect();
            self.notice_cascade(&listed);
        }
        for (kind, view) in readers {
            let names = [view];
            if kind == "materialized view" {
                self.exec_drop_materialized_view(&names, true)?;
            } else {
                self.exec_drop_view(&names, true, true)?;
            }
        }
        Ok(())
    }

    /// The views and materialized views that read `column` of `tbl`, as
    /// `(kind, key)`, oldest first.
    pub(crate) fn views_reading(&self, tbl: &str, column: &str) -> Vec<(&'static str, String)> {
        let cat = self.active_catalog();
        let mut readers: Vec<(&'static str, String)> = self
            .views_reading_column(tbl, column)
            .into_iter()
            .map(|v| {
                let matview = cat.materialized_views().contains_key(&v);
                (if matview { "materialized view" } else { "view" }, v)
            })
            .collect();
        // by the stored key: a name lookup follows the path, which may not reach it
        readers.sort_by_key(|(_, v)| crate::system_catalog::relation_oid(cat, v));
        readers
    }

    fn drop_foreign_keys(&mut self, doomed: &[(String, String)]) {
        let shown = self.remove_foreign_keys(doomed);
        self.notice_cascade(&shown);
    }

    /// Remove the foreign keys `doomed` names, saying nothing; what was
    /// removed, as a CASCADE notice lists it.
    pub(crate) fn remove_foreign_keys(
        &mut self,
        doomed: &[(String, String)],
    ) -> Vec<(&'static str, String)> {
        let mut shown = Vec::new();
        for (table, constraint) in doomed {
            let tname = String::from(bare_of(table));
            let Some(t) = self.active_catalog_mut().get_by_key_mut(table) else {
                continue;
            };
            let names: Vec<String> = t
                .schema()
                .foreign_keys
                .iter()
                .map(|fk| crate::system_catalog::pg_fk_conname(t, fk, &tname))
                .collect();
            let mut i = 0;
            t.schema_mut().foreign_keys.retain(|_| {
                let keep = names[i] != *constraint;
                i += 1;
                keep
            });
            shown.push((
                "constraint",
                alloc::format!("{constraint} on table {tname}"),
            ));
        }
        shown
    }
}
