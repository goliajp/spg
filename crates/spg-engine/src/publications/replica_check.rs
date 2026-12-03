//! An UPDATE or DELETE of a table a publication publishes that change for
//! needs the table's replica identity, refused before the statement runs
//! (whether or not it touches a row) when there is none, when a row filter
//! reads a column outside it, or when a column list leaves part of it out.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::ReplicaIdentity;
use spg_sql::namespace::relname;
use spg_storage::{Catalog, PartitionRole, PublishedTable, Table};

use crate::{Engine, EngineError};

/// `publication_catalog::is_publishable` for a relation by its key.
pub(crate) fn is_publishable_key(cat: &Catalog, key: &str) -> bool {
    let bare = spg_sql::namespace::bare_of(key);
    cat.get_by_key(key).is_some_and(|t| !t.schema().unlogged)
        && !bare.starts_with(Catalog::TEMP_NAME_MARKER)
        && !bare.starts_with(Catalog::INTERNAL_NAME_MARKER)
        && !cat.materialized_views().contains_key(key)
}

#[derive(Clone, Copy)]
pub(crate) enum Change {
    Update,
    Delete,
}

/// The columns that name a row of `t`, or `None` when nothing does.
fn identity_columns(t: &Table) -> Option<Vec<String>> {
    let s = t.schema();
    let names = |cols: &[usize]| {
        cols.iter()
            .filter_map(|&c| s.columns.get(c))
            .map(|c| c.name.clone())
            .collect()
    };
    match &s.replica_identity {
        ReplicaIdentity::Full => Some(s.columns.iter().map(|c| c.name.clone()).collect()),
        ReplicaIdentity::Nothing => None,
        ReplicaIdentity::Default => s
            .uniqueness_constraints
            .iter()
            .find(|u| u.is_primary_key)
            .map(|u| names(&u.columns)),
        ReplicaIdentity::Index(name) => t.indices().iter().find(|i| i.name == *name).map(|i| {
            let cols: Vec<usize> = core::iter::once(i.column_position)
                .chain(i.extra_column_positions.iter().copied())
                .collect();
            names(&cols)
        }),
    }
}

fn parent_of(t: &Table) -> Option<&str> {
    match &t.schema().partition_role {
        Some(
            PartitionRole::Range { parent_name, .. }
            | PartitionRole::List { parent_name, .. }
            | PartitionRole::Hash { parent_name, .. }
            | PartitionRole::Default { parent_name, .. },
        ) => Some(parent_name),
        _ => None,
    }
}

fn refused(sqlstate: &'static str, message: String) -> EngineError {
    EngineError::Raised {
        sqlstate: sqlstate.into(),
        message,
    }
}

impl Engine {
    pub(crate) fn check_published_change(
        &self,
        key: &str,
        change: Change,
    ) -> Result<(), EngineError> {
        let pubs = self.publications();
        if pubs.is_empty() {
            return Ok(());
        }
        let cat = self.active_catalog();
        let Some(t) = cat.get_by_key(key) else {
            return Ok(());
        };
        if !is_publishable_key(cat, key) {
            return Ok(());
        }
        // the table and the partitioned tables above it
        let mut chain: Vec<&str> = alloc::vec![key];
        while let Some(p) = chain
            .last()
            .and_then(|k| cat.get_by_key(k))
            .and_then(parent_of)
        {
            chain.push(p);
        }
        // each publication publishing this change, with the entry that lists it
        let mut entries: Vec<Option<&PublishedTable>> = Vec::new();
        for p in &pubs {
            let wanted = match change {
                Change::Update => p.publish.update,
                Change::Delete => p.publish.delete,
            };
            if !wanted || !chain.iter().any(|k| self.publication_covers(p, k)) {
                continue;
            }
            let by_schema = chain.iter().any(|k| {
                p.schemas
                    .iter()
                    .any(|s| s == spg_sql::namespace::schema_of(k))
            });
            let listed = chain
                .iter()
                .find_map(|k| p.tables.iter().find(|e| e.table == *k))
                .filter(|_| !p.all_tables && !by_schema);
            entries.push(listed);
        }
        if entries.is_empty() {
            return Ok(());
        }
        let (verb, noun, gerund) = match change {
            Change::Update => ("update", "updates", "updating"),
            Change::Delete => ("delete from", "deletes", "deleting from"),
        };
        let shown = relname(key);
        let identity = identity_columns(t);
        let full = t.schema().replica_identity == ReplicaIdentity::Full;
        let detailed = |detail: &str| EngineError::Hinted {
            hint: alloc::format!("DETAIL:  {detail}"),
            inner: alloc::boxed::Box::new(refused(
                "42P10",
                alloc::format!("cannot {verb} table \"{shown}\""),
            )),
        };
        let within = |cols: &[String]| {
            cols.iter()
                .all(|c| identity.as_ref().is_some_and(|id| id.contains(c)))
        };
        for e in entries.iter().flatten() {
            if let Some(f) = &e.filter
                && !full
                && !within(&crate::system_catalog::referenced_columns(t, f))
            {
                return Err(detailed(
                    "Column used in the publication WHERE expression is not part of the replica \
                     identity.",
                ));
            }
        }
        for e in entries.iter().flatten() {
            if let (Some(list), Some(id)) = (&e.columns, &identity)
                && !id.iter().all(|c| list.contains(c))
            {
                return Err(detailed(
                    "Column list used by the publication does not cover the replica identity.",
                ));
            }
        }
        if identity.is_none() {
            return Err(EngineError::Hinted {
                hint: alloc::format!(
                    "HINT:  To enable {gerund} the table, set REPLICA IDENTITY using ALTER TABLE."
                ),
                inner: alloc::boxed::Box::new(refused(
                    "55000",
                    alloc::format!(
                        "cannot {verb} table \"{shown}\" because it does not have a replica \
                         identity and publishes {noun}"
                    ),
                )),
            });
        }
        Ok(())
    }

    /// [`Self::check_published_change`] for the table `name` names, or for
    /// each leaf partition under it.
    pub(crate) fn check_published_leaves(
        &self,
        name: &str,
        change: Change,
    ) -> Result<(), EngineError> {
        if self.publications().is_empty() {
            return Ok(());
        }
        let cat = self.active_catalog();
        let Some(t) = cat.get(name) else {
            return Ok(());
        };
        self.check_published_keyed(&t.schema().name, change)
    }

    fn check_published_keyed(&self, key: &str, change: Change) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        if crate::partition::is_partition_parent(cat, key) {
            for child in crate::partition::children_of_parent(cat, key) {
                self.check_published_keyed(&child, change)?;
            }
            return Ok(());
        }
        self.check_published_change(key, change)
    }

    /// The changes a MERGE's actions make to its target.
    pub(crate) fn check_published_merge(
        &self,
        stmt: &spg_sql::ast::MergeStatement,
    ) -> Result<(), EngineError> {
        for c in &stmt.clauses {
            match c.action {
                spg_sql::ast::MergeAction::Update { .. } => {
                    self.check_published_leaves(&stmt.target, Change::Update)?;
                }
                spg_sql::ast::MergeAction::Delete => {
                    self.check_published_leaves(&stmt.target, Change::Delete)?;
                }
                spg_sql::ast::MergeAction::Insert { .. } | spg_sql::ast::MergeAction::DoNothing => {
                }
            }
        }
        Ok(())
    }

    /// `INSERT … ON CONFLICT DO UPDATE` updates, whether or not a row conflicts.
    pub(crate) fn check_published_upsert(
        &self,
        stmt: &spg_sql::ast::InsertStatement,
    ) -> Result<(), EngineError> {
        match stmt.on_conflict.as_ref().map(|c| &c.action) {
            Some(spg_sql::ast::OnConflictAction::Update { .. }) => {
                self.check_published_leaves(&stmt.table, Change::Update)
            }
            _ => Ok(()),
        }
    }
}
