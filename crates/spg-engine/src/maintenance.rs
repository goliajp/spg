//! Table-maintenance executors: `ANALYZE` (re-stat) and
//! `COMPACT COLD SEGMENTS` (cold-segment merge). Split out of
//! `lib.rs` (cut 19); verbatim move, the only edit beyond
//! visibility is reuniting the `exec_compact_cold_segments` doc,
//! whose first half had drifted above `set_session_param`.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{MaintainedRelation, MysqlTableOperation};
use spg_storage::{ColumnSchema, CompactReport, DataType, IndexKind, Row, StorageError, Value};

use crate::{
    COMPACTION_TARGET_DEFAULT_BYTES, Engine, EngineError, QueryResult, is_internal_table_name,
};

impl Engine {
    /// v6.2.0 — `ANALYZE [<table>]` runtime. Bare `ANALYZE` walks every user table; `ANALYZE
    /// <name>` re-stats one. For each target table, single-pass scan + per-column histogram +
    /// `null_frac` + `n_distinct`. Replaces the table's prior stats; resets the modified-row
    /// counter.
    ///
    /// A large table is sampled (`crate::analyze`).
    /// v7.39 (round 320, V53) — `DISCARD { ALL | PLANS | SEQUENCES | TEMP }`.
    /// pgbouncer sends `DISCARD ALL` between pooled client sessions so the
    /// next client sees a clean connection. It used to be swallowed as
    /// "dump noise" on the theory that SPG had no per-connection state
    /// worth discarding — untrue since round 279 gave every connection its
    /// own session bag (GUC overrides, prepared statements, large-object
    /// descriptors). A no-op meant one pooled client's state leaked to the
    /// next one.
    ///
    /// PG 18.4 measured: `SET application_name='x'; PREPARE p …;
    /// DISCARD ALL` leaves application_name back at its startup value and
    /// `EXECUTE p` failing with "prepared statement \"p\" does not
    /// exist"; inside a transaction block it is
    /// `ERROR: DISCARD ALL cannot run inside a transaction block`.
    ///
    /// Cursors are closed too, as PG's DISCARD ALL does: they live in the
    /// session bag, so "all" is this connection's. Statements named with
    /// the protocol's Parse are dropped too; DISCARD PLANS, TEMP and
    /// SEQUENCES keep both kinds (PG 18.6).
    pub(crate) fn exec_discard(
        &mut self,
        target: spg_sql::ast::DiscardTarget,
    ) -> Result<QueryResult, EngineError> {
        use spg_sql::ast::DiscardTarget;
        if matches!(target, DiscardTarget::All)
            && self.current_tx.is_some_and(|tx| self.is_tx_open(tx))
        {
            return Err(EngineError::Unsupported(alloc::format!(
                "DISCARD {target} cannot run inside a transaction block"
            )));
        }
        match target {
            DiscardTarget::All => {
                self.discard_temp()?;
                self.reset_session_authorization();
                self.reset_all_gucs();
                self.sess_mut().prepared_statements = alloc::sync::Arc::default();
                self.sess_mut().wire.drop_all();
                self.sess_mut().lo_descriptors.clear();
                self.sess_mut().lo_next_fd = 0;
                self.sess_mut().cursors.clear();
                let listening = core::mem::take(&mut self.sess_mut().listen_channels);
                self.unlisten_shared(listening);
                self.sess_mut().plan_cache.clear();
                self.refresh_render_style();
            }
            DiscardTarget::Plans => self.sess_mut().plan_cache.clear(),
            DiscardTarget::Temp => self.discard_temp()?,
            // `currval` reads the catalog: no per-session sequence state to drop
            DiscardTarget::Sequences => {}
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }

    pub(crate) fn exec_analyze(
        &mut self,
        targets: &[MaintainedRelation],
    ) -> Result<QueryResult, EngineError> {
        // `SPG_TEST_STATS_FROZEN=1` keeps a test's statistics, and so its plans, fixed across
        // sessions
        if self.env_cfg().stats_frozen {
            return Ok(QueryResult::CommandOk {
                affected: 0,
                modified_catalog: false,
            });
        }
        // MySQL answers `ANALYZE TABLE` with a result set, one verdict per written name
        if self.sess().speaks_mysql && !targets.is_empty() {
            let none = crate::CancelToken::none();
            return self.mysql_maintain(MysqlTableOperation::Analyze, targets, none);
        }
        // the active catalog: the tables this transaction created count
        let tables = if targets.is_empty() {
            self.warn_system_tables("analyze");
            let keys = self.maintainable(self.user_relations(), "analyze");
            keys.into_iter().map(|k| (k, Vec::new())).collect()
        } else {
            self.maintained_tables(targets, "analyze")?
        };
        let analysed = self.analyze_tables(&tables, targets.is_empty())?;
        Ok(QueryResult::CommandOk {
            affected: analysed,
            modified_catalog: true,
        })
    }

    /// `TRUNCATE [TABLE] <t>[, ...] [RESTART IDENTITY]`: every row of each
    /// named table goes, and RESTART IDENTITY resets its sequences. A table
    /// comes as its key; a name that reached no table comes as written.
    pub(crate) fn exec_truncate(
        &mut self,
        tables: &[String],
        restart_identity: bool,
        only: bool,
        cascade: bool,
    ) -> Result<QueryResult, EngineError> {
        // a view or a sequence is a relation TRUNCATE cannot empty
        for n in tables {
            let cat = self.active_catalog();
            if cat.get_by_key(n).is_none() && (cat.view(n).is_some() || cat.has_sequence(n)) {
                return Err(EngineError::Raised {
                    sqlstate: alloc::borrow::Cow::Borrowed("42809"),
                    message: alloc::format!(
                        "\"{}\" is not a table",
                        spg_sql::namespace::relname(n)
                    ),
                });
            }
        }
        let mut targets: Vec<String> = tables.to_vec();
        if !tables.is_empty() {
            for name in tables {
                if only {
                    if crate::partition::is_partition_parent(self.active_catalog(), name) {
                        return Err(EngineError::Raised {
                            sqlstate: "42809".into(),
                            message: "cannot truncate only a partitioned table\nHINT:  Do not specify the ONLY keyword, or use TRUNCATE ONLY on the partitions directly.".into(),
                        });
                    }
                    continue;
                }
                let mut frontier = alloc::vec![name.clone()];
                while let Some(cur) = frontier.pop() {
                    for kid in crate::partition::children_of_parent(self.active_catalog(), &cur) {
                        frontier.push(kid.clone());
                        targets.push(kid);
                    }
                }
            }
        }
        // A referenced table cannot simply be emptied: a referencing table
        // named in the same statement is emptied with it, and CASCADE pulls
        // the rest in transitively, as on PostgreSQL.
        {
            let mut i = 0;
            while i < targets.len() {
                let name = targets[i].clone();
                i += 1;
                for (child, _) in self.referencing_foreign_keys(&name) {
                    if targets.iter().any(|t| t.eq_ignore_ascii_case(&child)) {
                        continue;
                    }
                    if !cascade {
                        return Err(EngineError::Unsupported(alloc::format!(
                            "cannot truncate a table referenced in a foreign key constraint\n\
                             DETAIL:  Table \"{c}\" references \"{p}\".\n\
                             HINT:  Truncate table \"{c}\" at the same time, or use \
                             TRUNCATE ... CASCADE.",
                            c = spg_sql::namespace::relname(&child),
                            p = spg_sql::namespace::relname(&name),
                        )));
                    }
                    targets.push(child);
                }
            }
        }
        let mut affected: usize = 0;
        let mut emptied = Vec::new();
        for name in &targets {
            let cat = self.active_catalog_mut();
            let Some(t) = cat.get_written_mut(name, true) else {
                return Err(EngineError::Storage(StorageError::TableNotFound {
                    name: name.clone(),
                }));
            };
            affected = affected.saturating_add(t.row_count());
            // releases before 9.2.0 left the cold rows there
            if crate::replay_mode::older_release() {
                t.truncate_hot();
            } else {
                t.truncate();
            }
            let key = t.schema().name.clone();
            // every table emptied, also one CASCADE or a partitioned parent took with it
            self.table_emptied(&key);
            self.forget_measurements(&key);
            self.note_fresh_table(&key, false);
            emptied.push(key);
        }
        if restart_identity {
            self.restart_owned_sequences(&emptied);
        }
        Ok(QueryResult::CommandOk {
            affected,
            modified_catalog: false,
        })
    }

    pub(crate) fn exec_compact_cold_segments(&mut self) -> Result<QueryResult, EngineError> {
        let target = COMPACTION_TARGET_DEFAULT_BYTES;
        let mut reports = self.compact_cold_segments_with_target(target)?;
        for (table, index, report) in &reports {
            if let Some(e) = &report.failed {
                self.warning(alloc::format!("{table}.{index} was not compacted: {e}"));
            }
        }
        reports.retain(|(_, _, report)| report.merged_segment_id.is_some());
        let columns = alloc::vec![
            ColumnSchema::new("table_name", DataType::Text, false),
            ColumnSchema::new("index_name", DataType::Text, false),
            ColumnSchema::new("sources_merged", DataType::BigInt, false),
            ColumnSchema::new("merged_segment_id", DataType::BigInt, false),
            ColumnSchema::new("merged_rows", DataType::BigInt, false),
            ColumnSchema::new("deleted_rows_pruned", DataType::BigInt, false),
            ColumnSchema::new("bytes_reclaimed_estimate", DataType::BigInt, false),
        ];
        let rows: Vec<Row<'static>> = reports
            .into_iter()
            .map(|(tname, iname, report)| {
                Row::new(alloc::vec![
                    Value::text(tname),
                    Value::text(iname),
                    Value::BigInt(i64::try_from(report.sources.len()).unwrap_or(i64::MAX)),
                    Value::BigInt(i64::from(report.merged_segment_id.unwrap_or(0))),
                    Value::BigInt(i64::try_from(report.merged_rows).unwrap_or(i64::MAX)),
                    Value::BigInt(i64::try_from(report.deleted_rows_pruned).unwrap_or(i64::MAX),),
                    Value::BigInt(
                        i64::try_from(report.bytes_reclaimed_estimate).unwrap_or(i64::MAX),
                    ),
                ])
            })
            .collect();
        Ok(QueryResult::Rows { columns, rows })
    }

    /// Merges the small cold segments of every BTree index of every user
    /// table, those of each header version among themselves, oldest first.
    /// Answers a `(table, index, report)` for each merge, so an index may
    /// have several, and one more for an index where a version failed, its
    /// `failed` the first failure. The other versions and indexes go on,
    /// since a merge done before it exists nowhere but in the reports until
    /// the caller has persisted it (see [`CompactReport`]). Refused while
    /// any transaction is open, as a freeze is: one that made a cold row
    /// hot or deleted it repeats that at COMMIT by the row's segment, which
    /// a merge renumbers. A log replays it where it ran.
    pub fn compact_cold_segments_with_target(
        &mut self,
        target_segment_bytes: u64,
    ) -> Result<Vec<(String, String, CompactReport)>, EngineError> {
        if self.in_transaction() && !crate::replay_mode::active() {
            return Err(EngineError::Unsupported("a transaction is open".into()));
        }
        let mut reports: Vec<(String, String, CompactReport)> = Vec::new();
        for tname in self.active_catalog().table_names() {
            if is_internal_table_name(&tname) {
                continue;
            }
            let Some(t) = self.active_catalog().get(&tname) else {
                continue;
            };
            let idx_names: Vec<String> = t
                .indices()
                .iter()
                .filter(|i| matches!(i.kind, IndexKind::BTree(_)))
                .map(|i| i.name.clone())
                .collect();
            for iname in idx_names {
                let catalog = self.active_catalog_mut();
                let mut failed = None;
                for version in catalog.mergeable_cold_versions(&tname, &iname, target_segment_bytes)
                {
                    match catalog.compact_cold_segments_of_version(
                        &tname,
                        &iname,
                        target_segment_bytes,
                        version,
                    ) {
                        Ok(report) => {
                            if let Some(t) = catalog.get_mut(&tname) {
                                // the merge dropped rows no locator referenced
                                t.mark_cold_row_count_stale();
                            }
                            reports.push((tname.clone(), iname.clone(), report));
                        }
                        Err(e) => failed = failed.or(Some(e)),
                    }
                }
                if failed.is_some() {
                    let report = CompactReport {
                        failed,
                        ..CompactReport::default()
                    };
                    reports.push((tname.clone(), iname, report));
                }
            }
        }
        Ok(reports)
    }
}
