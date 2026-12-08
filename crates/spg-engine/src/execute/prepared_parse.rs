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
    }

    /// Prepare a binary MySQL execution with the types of its directly bound row operands.
    pub fn prepare_mysql_execute(
        &self,
        sql: &str,
        params: &[MysqlRowParam<'_>],
    ) -> Result<Statement, ParseError> {
        self.prepare_noting_bound_rows(sql, params)
            .map(|(stmt, _)| stmt)
    }

    pub(super) fn queue_parse_notices(&mut self, mut notices: Vec<String>) {
        if notices.is_empty() {
            return;
        }
        // a notice the parser placed keeps its position
        notices.retain(|n| match spg_sql::parser::placed_notice(n) {
            (message, Some(at)) => {
                if self.notice_severity_reaches_client(crate::NoticeSeverity::Warning) {
                    self.warning_at(String::from(message), Some(at));
                }
                false
            }
            (_, None) => true,
        });
        self.queue_raised(
            notices
                .into_iter()
                .map(crate::eval_notices::parse_notice)
                .collect(),
        );
    }

    fn prepare_noting_bound_rows(
        &self,
        sql: &str,
        params: &[MysqlRowParam<'_>],
    ) -> Result<(Statement, Vec<String>), ParseError> {
        let (mut stmt, notices) = self.parse_leaving_collations(sql, false)?;
        self.preprocess_rest_bound_rows(&mut stmt, params);
        Ok((stmt, notices))
    }
}
