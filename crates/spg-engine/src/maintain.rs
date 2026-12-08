//! VACUUM, REINDEX and CLUSTER statements.

mod catalogs;

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{MaintainKind, ReindexTarget};
use spg_sql::namespace::is_qualified;
use spg_storage::StorageError;

use crate::{Engine, EngineError, QueryResult};

impl Engine {
    /// REINDEX builds the target table's indexes again from its rows,
    /// which repairs keys encoded under a collation the column no longer
    /// has; `REINDEX DATABASE` does so for every table of the current
    /// database. SPG's system catalogs are not stored, so `REINDEX SYSTEM`
    /// owes only PostgreSQL's checks. CLUSTER imposes no order; it owes
    /// PostgreSQL's check of the target (a maintenance script that
    /// misspells a table must be told) and the measurement a rebuild leaves
    /// in `pg_class`.
    pub(crate) fn exec_maintain(
        &mut self,
        kind: MaintainKind,
        concurrently: bool,
        target: Option<&str>,
    ) -> Result<QueryResult, EngineError> {
        let verbose = match kind {
            MaintainKind::ReindexVerbose(target) => Some(target),
            _ => None,
        };
        let kind = kind.without_verbose();
        if concurrently {
            self.require_no_transaction_block(match kind {
                MaintainKind::ClusterRelation => "CLUSTER",
                _ => "REINDEX CONCURRENTLY",
            })?;
        }
        // a previously committed DO block can contain both CLUSTER and writes
        let check_cluster_transaction = !crate::replay_mode::active();
        match kind {
            MaintainKind::Whole if check_cluster_transaction => {
                self.require_no_transaction_block("CLUSTER")?;
            }
            MaintainKind::ReindexSchema => self.require_no_transaction_block("REINDEX SCHEMA")?,
            MaintainKind::ReindexDatabase | MaintainKind::ReindexSystem => {
                self.check_reindex_database(kind, concurrently, target)?;
            }
            _ => {}
        }
        let rebuilt: Vec<(String, Option<String>)> = match (kind, target) {
            (MaintainKind::ReindexRelation | MaintainKind::ClusterRelation, Some(t)) => {
                // an index is a relation too: `REINDEX INDEX ix` names one
                let cat = self.active_catalog();
                let indexes = crate::system_catalog::catalog_indexes(cat);
                let index = match verbose {
                    Some(ReindexTarget::Table) => None,
                    Some(ReindexTarget::Index) => {
                        let oid = if is_qualified(t) {
                            crate::system_catalog::relation_oid(cat, t)
                        } else {
                            crate::system_catalog::relation_oid_on_path(cat, t)
                        };
                        indexes.into_iter().find(|ci| Some(ci.oid) == oid)
                    }
                    _ => indexes
                        .into_iter()
                        .find(|ci| ci.name.eq_ignore_ascii_case(t)),
                };
                match index {
                    Some(ci) => {
                        if self.require_maintain(&ci.table, "index").is_err() {
                            return Err(EngineError::Raised {
                                sqlstate: alloc::borrow::Cow::Borrowed("42501"),
                                message: alloc::format!("permission denied for index {}", ci.name),
                            });
                        }
                        alloc::vec![(ci.table, Some(ci.key_name))]
                    }
                    None => {
                        let Some(key) = self
                            .active_catalog()
                            .get(t)
                            .map(|t| t.schema().name.clone())
                        else {
                            return Err(EngineError::Storage(StorageError::TableNotFound {
                                name: t.into(),
                            }));
                        };
                        if verbose == Some(ReindexTarget::Index) {
                            return Err(EngineError::Raised {
                                sqlstate: "42809".into(),
                                message: alloc::format!("\"{t}\" is not an index"),
                            });
                        }
                        self.require_maintain(&key, "table")?;
                        alloc::vec![(key, None)]
                    }
                }
            }
            (MaintainKind::ReindexSchema, Some(t)) => {
                if !spg_storage::is_builtin_schema(t) && !self.active_catalog().schema_exists(t) {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "schema \"{t}\" does not exist"
                    )));
                }
                let cat = self.active_catalog();
                cat.table_names()
                    .into_iter()
                    .filter(|k| cat.listed_schema(k) == t)
                    .map(|k| (k, None))
                    .collect()
            }
            // PostgreSQL leaves the system catalogs out of REINDEX DATABASE
            (MaintainKind::ReindexDatabase, _) => self
                .user_relations()
                .into_iter()
                .map(|k| (k, None))
                .collect(),
            // `REINDEX SYSTEM` / a bare `CLUSTER` name nothing to check
            _ => Vec::new(),
        };
        let clusters = kind == MaintainKind::ClusterRelation;
        let report = verbose.filter(|_| !crate::replay_mode::active());
        let report_indexes = report.map(|_| {
            let mut indexes = crate::system_catalog::catalog_indexes(self.active_catalog());
            indexes.sort_by_key(|i| i.oid);
            indexes
        });
        for (key, index) in &rebuilt {
            if clusters {
                if check_cluster_transaction
                    && crate::partition::is_partition_parent(self.active_catalog(), key)
                {
                    self.require_no_transaction_block("CLUSTER")?;
                }
                self.note_fresh_table(key, false);
            } else if let Some(t) = self.active_catalog_mut().get_mut(key) {
                t.rebuild_indices_pub();
                crate::expr_index::refresh_named(self.active_catalog_mut(), key)?;
                if let Some((scope, indexes)) = report.zip(report_indexes.as_deref()) {
                    self.report_reindex(scope, key, index.as_deref(), indexes);
                }
            }
            self.measure_rebuilt(key, index.as_deref(), clusters);
        }
        // logged, so a replay after a crash builds the keys again too
        let reindexed = !clusters && !rebuilt.is_empty();
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: reindexed && self.catalog_change_is_committed(),
        })
    }

    fn report_reindex(
        &mut self,
        scope: ReindexTarget,
        key: &str,
        index: Option<&str>,
        indexes: &[crate::system_catalog::CatalogIndex],
    ) {
        use crate::NoticeSeverity::Info;

        let cat = self.active_catalog();
        let Some(table) = cat.listed_name(key) else {
            return;
        };
        let mut notices = Vec::new();
        for ix in indexes.iter().filter(|ix| {
            ix.table == key && ix.is_storage && index.is_none_or(|name| name == ix.key_name)
        }) {
            if let Some(name) = cat.listed_name(&ix.name) {
                notices.push(crate::Notice {
                    severity: Info,
                    message: alloc::format!("index \"{name}\" was reindexed"),
                    position: None,
                });
            }
        }
        if matches!(scope, ReindexTarget::Database | ReindexTarget::Schema) && !notices.is_empty() {
            let schema = cat.listed_schema(key);
            notices.push(crate::Notice {
                severity: Info,
                message: alloc::format!("table \"{schema}.{table}\" was reindexed"),
                position: None,
            });
        }
        if scope == ReindexTarget::Table && !indexes.iter().any(|ix| ix.table == key) {
            notices.push(crate::Notice {
                severity: crate::NoticeSeverity::Notice,
                message: alloc::format!("table \"{table}\" has no indexes to reindex"),
                position: None,
            });
        }
        self.sess_mut().pending_notices.extend(notices);
    }

    /// What PostgreSQL checks before `REINDEX DATABASE` / `REINDEX SYSTEM`
    /// does any work: no transaction block, no concurrent rebuild of system
    /// catalogs, only the database the session is in, and its owner or a
    /// member of `pg_maintain`.
    fn check_reindex_database(
        &self,
        kind: MaintainKind,
        concurrently: bool,
        target: Option<&str>,
    ) -> Result<(), EngineError> {
        let system = kind == MaintainKind::ReindexSystem;
        self.require_no_transaction_block(if system {
            "REINDEX SYSTEM"
        } else {
            "REINDEX DATABASE"
        })?;
        let unsupported = |message: &str| EngineError::Raised {
            sqlstate: alloc::borrow::Cow::Borrowed("0A000"),
            message: String::from(message),
        };
        if system && concurrently {
            return Err(unsupported("cannot reindex system catalogs concurrently"));
        }
        let current = String::from(self.session_param("spg.database").unwrap_or("spg"));
        if target.is_some_and(|t| t != current) {
            return Err(unsupported("can only reindex the currently open database"));
        }
        if self.holds_predefined_role("pg_maintain") {
            return Ok(());
        }
        self.require_owner(self.database_owner(&current), || {
            alloc::format!("database {current}")
        })
    }

    /// VACUUM does real work under the MVCC gate: tombstoned versions are
    /// actual bloat.
    pub(crate) fn exec_vacuum(
        &mut self,
        tables: &[spg_sql::ast::MaintainedRelation],
        full: bool,
        analyze: bool,
    ) -> Result<QueryResult, EngineError> {
        if !analyze && tables.iter().any(|t| !t.columns.is_empty()) {
            return Err(EngineError::Raised {
                sqlstate: alloc::borrow::Cow::Borrowed("0A000"),
                message: "ANALYZE option must be specified when a column list is provided".into(),
            });
        }
        // PG 18.4, measured: every VACUUM form — bare, with a table, and
        // VACUUM ANALYZE — is refused inside a transaction block with
        // 25001, while a plain ANALYZE is allowed. Reclaiming storage
        // cannot be rolled back, so it must not be able to join a
        // transaction that can.
        self.require_no_transaction_block("VACUUM")?;
        let named = self.maintained_tables(tables, "vacuum")?;
        let keys: Vec<String> = if !tables.is_empty() {
            // each in turn, vacuumed and then analysed: one whose column list
            // is refused leaves the rest alone
            for one in &named {
                self.vacuum_one_table(&one.0);
                if full {
                    self.measure_rebuilt(&one.0, None, true);
                }
                if analyze {
                    self.analyze_tables(core::slice::from_ref(one), false)?;
                }
            }
            return Ok(QueryResult::CommandOk {
                affected: 0,
                modified_catalog: false,
            });
        } else if self.is_superuser() {
            let _ = self.vacuum_pass(false);
            self.active_catalog().table_names()
        } else {
            self.warn_system_tables("vacuum");
            let keys = self.maintainable(self.user_relations(), "vacuum");
            for key in &keys {
                self.vacuum_one_table(key);
            }
            keys
        };
        if full {
            for key in &keys {
                self.measure_rebuilt(key, None, true);
            }
        }
        // only what was vacuumed is analysed, so a skipped table warns once
        if analyze {
            let analysed: Vec<(String, Vec<String>)> = (self.user_relations().into_iter())
                .filter(|k| keys.contains(k))
                .map(|k| (k, Vec::new()))
                .collect();
            self.analyze_tables(&analysed, true)?;
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }

    /// The user's tables and materialized views, in the order they were made.
    pub(crate) fn user_relations(&self) -> Vec<String> {
        let cat = self.active_catalog();
        let mut keys: Vec<String> = cat
            .table_names()
            .into_iter()
            .filter(|n| !crate::is_internal_table_name(n))
            .collect();
        keys.sort_by_key(|k| crate::system_catalog::relation_oid(cat, k).unwrap_or(i64::MAX));
        keys
    }

    /// v7.39 (round 169) — explicit per-table vacuum, the manual twin of
    /// `maybe_autovacuum` without the thresholds (a customer's VACUUM
    /// means "reclaim now"). Gate-off / unknown table are no-ops.
    pub(crate) fn vacuum_one_table(&mut self, table_name: &str) {
        if !self.mvcc_inplace {
            return;
        }
        let oldest_active = self.vacuum_oldest_active();
        let now_us = self.clock.map(|f| f());
        if let Some(t) = self.active_catalog_mut().get_by_key_mut(table_name) {
            let report = t.vacuum(oldest_active, false);
            crate::rel_estimates::measure_vacuumed(t, report.rows_reclaimed > 0);
        }
        // 9.0.5 — this is `VACUUM <table>`, which only an operator
        // issues: it reached here stamping `last_autovacuum`, so a
        // manual VACUUM was reported as the daemon's work and
        // `last_vacuum` was NULL whatever anyone did.
        self.note_vacuum(table_name, now_us.unwrap_or(0), 0, false);
    }

    /// `dry_run = true` counts the reclaimable rows without mutating.
    pub fn vacuum_pass(&mut self, dry_run: bool) -> spg_storage::vacuum::VacuumReport {
        // Gate-off: physical delete leaves no tombstones. Provable
        // no-op — do not even walk the tables so the default path is
        // byte-for-byte unchanged.
        if !self.mvcc_inplace {
            return spg_storage::vacuum::VacuumReport::default();
        }
        let oldest_active = self.vacuum_oldest_active();
        let report = self.world.catalog.vacuum_all(oldest_active, dry_run);
        if !dry_run {
            crate::rel_estimates::measure_all_vacuumed(&mut self.world.catalog, &report);
        }
        report
    }
}
