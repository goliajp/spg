use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Statement;
use spg_sql::parser::ParseError;

use crate::{Engine, MysqlRowParam};

impl Engine {
    pub(super) fn rewrite_mysql_number_reads(
        &self,
        stmt: &mut Statement,
        params: &[MysqlRowParam<'_>],
    ) {
        // The diagnostic call has an AST-only marker. A write can be replayed as SQL.
        let bind_projected_rows = !params.is_empty()
            && matches!(stmt, Statement::Select(_))
            && self.section_facts(stmt).is_read_only();
        crate::mysql_number_reads::rewrite(
            stmt,
            self.active_catalog(),
            self.sql_dialect(),
            params,
            bind_projected_rows,
        );
    }

    /// Parse and pre-process a SQL string once, for [`Engine::execute_prepared`] to run again:
    /// ORDER BY positions are resolved, `$N` placeholders stay for each call to fill, and clock
    /// calls stay so the statement reads the clock when it runs. Pgwire's `Parse` lands here.
    pub fn prepare(&self, sql: &str) -> Result<Statement, ParseError> {
        self.prepare_noting(sql).map(|(stmt, _)| stmt)
    }

    /// [`Self::prepare`], with the diagnostics its parse raised.
    pub(crate) fn prepare_noting(&self, sql: &str) -> Result<(Statement, Vec<String>), ParseError> {
        self.prepare_noting_bound_rows(sql, &[])
            .map(|(stmt, notices, _)| (stmt, notices))
    }

    /// Prepare a binary MySQL execution with the types of its directly bound row operands.
    pub fn prepare_mysql_execute(
        &self,
        sql: &str,
        params: &[MysqlRowParam<'_>],
    ) -> Result<Statement, ParseError> {
        self.prepare_noting_bound_rows(sql, params)
            .map(|(stmt, _, _)| stmt)
    }

    /// The retyped columns' warnings of the statement `sql` Parse prepared, for it to send as it
    /// runs: PostgreSQL 18.6 binds an `ALTER COLUMN … TYPE` at Execute, not at Parse.
    pub(super) fn stash_retype_warnings(&mut self, sql: Option<&str>) {
        let parsed = sql.and_then(|q| self.sess().plan_notices.get(q));
        let warnings = parsed.map(|n| retype_warnings(n)).unwrap_or_default();
        self.sess_mut().retype_warnings = warnings;
    }

    /// [`Self::queue_parse_notices`] for a statement the plan cache does not keep, its retype
    /// warnings kept under its text where its Execute finds them.
    pub(super) fn queue_uncached_parse_notices(&mut self, sql: &str, notices: Vec<String>) {
        let kept: Vec<String> = (notices.iter())
            .filter(|n| spg_sql::parser::retype_notice(n).is_some())
            .cloned()
            .collect();
        if !kept.is_empty() {
            self.sess_mut().plan_notices.insert(String::from(sql), kept);
        }
        self.queue_parse_notices(notices);
    }

    pub(super) fn queue_parse_notices(&mut self, mut notices: Vec<String>) {
        // a retyped column's warning waits for the statement to run
        self.sess_mut().retype_warnings = retype_warnings(&notices);
        notices.retain(|n| spg_sql::parser::retype_notice(n).is_none());
        if notices.is_empty() {
            return;
        }
        self.queue_raised(
            notices
                .into_iter()
                .map(crate::eval_notices::parse_notice)
                .collect(),
        );
    }

    /// The statement, its parse's diagnostics, and whether the search path
    /// read two of its FROM names apart (`Engine::refuse_duplicate_names`).
    pub(super) fn prepare_noting_bound_rows(
        &self,
        sql: &str,
        params: &[MysqlRowParam<'_>],
    ) -> Result<(Statement, Vec<String>, bool), ParseError> {
        let (mut stmt, notices) = self.parse_leaving_collations(sql, false)?;
        let by_path = self.refuse_duplicate_names(&stmt)?;
        self.preprocess_rest_bound_rows(&mut stmt, params);
        Ok((stmt, notices, by_path))
    }
}

/// The retyped-column warnings among a parse's notices.
pub(crate) fn retype_warnings(notices: &[String]) -> Vec<(usize, String, String)> {
    let owned = |(at, column, message): (usize, &str, &str)| (at, column.into(), message.into());
    (notices.iter())
        .filter_map(|n| spg_sql::parser::retype_notice(n).map(owned))
        .collect()
}
