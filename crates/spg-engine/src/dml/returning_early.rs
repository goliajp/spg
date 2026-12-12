//! The RETURNING of INSERT, UPDATE and DELETE, projected once the rows are
//! written and before the keys' actions, DO ALSO rules and AFTER row
//! triggers run, as PostgreSQL 18.6 projects it: what those change (a
//! setting, a row) is not what the statement returns.

use alloc::vec::Vec;

use spg_sql::ast::{DeleteStatement, UpdateStatement};
use spg_storage::Value;

use super::source_rows::SourceRows;
use super::update_rows::Written;
use super::{InsertApplied, InsertTarget, returning};
use crate::routine_settings::LocalsMark;
use crate::{Engine, EngineError, QueryResult};

/// A statement's RETURNING rows, held until the rest of it has run, and
/// where the settings changed outside a transaction block stood then.
pub(crate) struct Early(Option<QueryResult>, LocalsMark);

impl Early {
    fn new(r: Option<QueryResult>) -> Self {
        Early(r, crate::routine_settings::locals_mark())
    }

    /// The statement's answer, when it has a RETURNING, once what ran
    /// after the rows were written is over.
    pub(crate) fn done(self, e: &mut Engine) -> Option<QueryResult> {
        e.end_after_part(self.1, false);
        self.0
    }
}

impl Engine {
    /// The row written (inserted, or updated on conflict) is the default;
    /// OLD is the conflicting row, or NULL for a plain insert.
    pub(super) fn insert_early(
        &self,
        stmt: InsertTarget<'_>,
        applied: &InsertApplied,
    ) -> Result<Early, EngineError> {
        let Some(items) = stmt.returning else {
            return Ok(Early::new(None));
        };
        let (versions, old_versions) = applied.6.iter().copied().unzip();
        let images = returning::Images {
            old: Some(applied.4.clone()),
            new: Some(applied.0.clone()),
            xmax: applied.5.clone(),
            versions,
            old_versions,
            sources: None,
        };
        let rows = applied.0.clone();
        self.build_returning(stmt.table, stmt.alias, items, rows, images)
            .map(|r| Early::new(Some(r)))
    }

    /// The NEW row is the default; its xmax is 0. Takes the images out of
    /// `w`, which keeps its counts.
    pub(super) fn update_early(
        &self,
        stmt: &UpdateStatement,
        w: &mut Written,
        sources: Option<SourceRows>,
    ) -> Result<Early, EngineError> {
        let Some(items) = &stmt.returning else {
            return Ok(Early::new(None));
        };
        let news = core::mem::take(&mut w.news);
        let images = returning::Images {
            old: Some(core::mem::take(&mut w.olds)),
            new: Some(news.clone()),
            xmax: alloc::vec![0i64; news.len()],
            versions: core::mem::take(&mut w.versions),
            old_versions: core::mem::take(&mut w.old_versions),
            sources,
        };
        self.build_returning(&stmt.table, stmt.alias.as_deref(), items, news, images)
            .map(|r| Early::new(Some(r)))
    }

    /// The OLD row, as it was before removal, is the default; NEW is NULL,
    /// and the removed version's xmax is this writer, nonzero.
    pub(super) fn delete_early(
        &mut self,
        stmt: &DeleteStatement,
        rows: &[Vec<Value<'static>>],
        versions: Vec<returning::Version>,
        sources: Option<SourceRows>,
    ) -> Result<Early, EngineError> {
        let Some(items) = &stmt.returning else {
            return Ok(Early::new(None));
        };
        let del_xmax = self.writer_version_for_current_stmt() as i64;
        let images = returning::Images {
            old: Some(rows.to_vec()),
            new: None,
            xmax: alloc::vec![del_xmax; rows.len()],
            old_versions: (versions.iter())
                .map(|v| Some((*v, del_xmax as u64)))
                .collect(),
            versions,
            sources,
        };
        self.build_returning(
            &stmt.table,
            stmt.alias.as_deref(),
            items,
            rows.to_vec(),
            images,
        )
        .map(|r| Early::new(Some(r)))
    }
}
