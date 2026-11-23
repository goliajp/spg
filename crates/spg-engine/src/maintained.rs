//! The relations a VACUUM or ANALYZE names, resolved as PostgreSQL 18.6
//! resolves them: every name before any work, so a missing one is the
//! error and nothing has been done; then each one's column list when it
//! is analysed, so the tables before a bad list are analysed already.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::MaintainedRelation;
use spg_storage::StorageError;

use crate::{Engine, EngineError};

impl Engine {
    /// Each named table's key, a partitioned one's partitions before it,
    /// with the columns its list names. In the list's order: a system
    /// relation draws its warning and is left out, a missing name is the
    /// error, and a table the role may not maintain is skipped with a
    /// warning (`verb` is what it was not).
    pub(crate) fn maintained_tables(
        &mut self,
        relations: &[MaintainedRelation],
        verb: &str,
    ) -> Result<Vec<(String, Vec<String>)>, EngineError> {
        let mut out = Vec::new();
        for r in relations {
            if let Some(sys) = self.system_relation(&r.name) {
                self.maintain_answer(&sys, verb);
                continue;
            }
            let cat = self.active_catalog();
            let Some(key) = cat.get(&r.name).map(|t| t.schema().name.clone()) else {
                return Err(EngineError::Storage(StorageError::TableNotFound {
                    name: r.name.clone(),
                }));
            };
            let keys = crate::rel_estimates::partitions_first(cat, key);
            for key in self.maintainable(keys, verb) {
                out.push((key, r.columns.clone()));
            }
        }
        Ok(out)
    }

    /// A column list naming a column `key` lacks, or one twice, is refused.
    pub(crate) fn check_analyzed_columns(
        &self,
        key: &str,
        columns: &[String],
    ) -> Result<(), EngineError> {
        let refused = |sqlstate: &'static str, message: String| EngineError::Raised {
            sqlstate: Cow::Borrowed(sqlstate),
            message,
        };
        let rel = spg_sql::namespace::relname(key);
        let Some(t) = self.active_catalog().get_by_key(key) else {
            return Ok(());
        };
        for (i, c) in columns.iter().enumerate() {
            if !t.schema().columns.iter().any(|tc| tc.name == *c) {
                let message = alloc::format!("column \"{c}\" of relation \"{rel}\" does not exist");
                return Err(refused("42703", message));
            }
            if columns[..i].contains(c) {
                let message =
                    alloc::format!("column \"{c}\" of relation \"{rel}\" appears more than once");
                return Err(refused("42701", message));
            }
        }
        Ok(())
    }

    /// ANALYZE each table in turn, its column list checked first; `whole`
    /// when no table was named. Answers how many were analysed.
    pub(crate) fn analyze_tables(
        &mut self,
        tables: &[(String, Vec<String>)],
        whole: bool,
    ) -> Result<usize, EngineError> {
        let now_us = self.clock.map(|f| f());
        for (key, columns) in tables {
            self.check_analyzed_columns(key, columns)?;
            self.analyze_one_table(key, columns)?;
            if let Some(us) = now_us
                && let Some(t) = self.active_catalog_mut().get_by_key_mut(key)
            {
                t.stamp_analyze(us);
            }
            // the count PostgreSQL 18 reports beside the stamp, and the
            // reset of `n_mod_since_analyze` that gives it meaning
            self.note_analyze(key, 0, false, columns.is_empty());
        }
        // new statistics: the plans over these tables are made again, every
        // plan after a bare ANALYZE
        if !tables.is_empty() {
            self.world.statistics.bump_version();
            if whole {
                let epoch = self.bump_plan_epoch();
                for bag in self.all_sessions_mut() {
                    bag.plan_cache.clear();
                    bag.saw_plan_epoch(epoch);
                }
            } else {
                for (key, _) in tables {
                    self.evict_plans_referencing(key);
                }
            }
        }
        Ok(tables.len())
    }
}
