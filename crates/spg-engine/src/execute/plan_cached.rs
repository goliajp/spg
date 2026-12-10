//! A statement prepared through the plan cache.

use alloc::string::String;

use spg_sql::ast::Statement;
use spg_sql::parser::ParseError;

use crate::{Engine, plan_cache};

impl Engine {
    /// `prepare` through the plan cache: a hit skips the parse and join reordering, and is cloned.
    pub fn prepare_cached(&mut self, sql: &str) -> Result<Statement, ParseError> {
        self.prepare_cached_by_path(sql).map(|(stmt, _)| stmt)
    }

    /// [`Self::prepare_cached`], and whether the search path read two of
    /// the statement's FROM names apart: a host keeping the statement
    /// checks it again before it runs under another path
    /// ([`Self::refuse_duplicate_names_in`]).
    pub fn prepare_cached_by_path(&mut self, sql: &str) -> Result<(Statement, bool), ParseError> {
        // not cached: a large statement (cloning 24 KB costs 640 µs, parsing 190), one recovery
        // reads as an older release, one read where the path puts a user type before a built-in
        const PLAN_CACHE_MAX_SQL_BYTES: usize = 4096;
        let uncached = self.sess().older_release_statement || self.path_shadows_a_type();
        if sql.len() > PLAN_CACHE_MAX_SQL_BYTES || uncached {
            let (stmt, notices, by_path) = self.prepare_noting_bound_rows(sql, &[])?;
            self.queue_uncached_parse_notices(sql, notices);
            return Ok((stmt, by_path));
        }
        // 9.2.0 — plans another connection's DDL made stale.
        let epoch = self
            .shared
            .plan_epoch
            .load(core::sync::atomic::Ordering::Relaxed);
        if self.sess().plan_epoch_seen != epoch {
            let bag = self.sess_mut();
            bag.plan_cache.clear();
            bag.plan_epoch_seen = epoch;
        }
        // a plan prepared before the latest ANALYZE is replanned
        let current_version = self.world.statistics.version();
        // a clock-bearing hit is the parse, prepared here for this execution
        let hit = self
            .sess_mut()
            .plan_cache
            .get(sql)
            .filter(|plan| plan.statistics_version == current_version)
            .map(|plan| (plan.stmt.clone(), plan.needs_preprocess));
        if let Some((mut stmt, needs_preprocess)) = hit {
            let again = self.sess().plan_notices.get(sql).cloned();
            self.queue_parse_notices(again.unwrap_or_default());
            let mut by_path = false;
            if needs_preprocess {
                by_path = self.refuse_duplicate_names(&stmt)?;
                self.preprocess_rest(&mut stmt);
            }
            return Ok((stmt, by_path));
        }
        self.sess_mut().plan_cache.evict(sql);
        let (parsed, notices) = self.parse_leaving_collations(sql, false)?;
        let by_path = self.refuse_duplicate_names(&parsed)?;
        if !notices.is_empty() {
            self.sess_mut()
                .plan_notices
                .insert(String::from(sql), notices.clone());
        }
        self.queue_parse_notices(notices);
        let mut stmt = parsed.clone();
        // unfolded (see `prepare`); reading the clock decides what is kept
        let clock_folded = crate::clock::statement_reads_the_clock(&stmt, self.sess().speaks_mysql);
        // a choice between a column and a function, or of a path-reached item, is made each time
        let again = self.preprocess_rest(&mut stmt) || clock_folded || by_path;
        let source_tables = plan_cache::collect_source_tables(&stmt);
        let plan = plan_cache::PreparedPlan {
            stmt: if again { parsed } else { stmt.clone() },
            statistics_version: current_version,
            source_tables,
            describe_columns: alloc::vec::Vec::new(),
            needs_preprocess: again,
        };
        self.sess_mut().plan_cache.insert(String::from(sql), plan);
        Ok((stmt, by_path))
    }
}
