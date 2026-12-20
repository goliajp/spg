//! MySQL's `CHECK TABLE`, which only reads, as CHECKSUM does: outside a
//! transaction it runs next to other connections' statements and stops when
//! the statement is cancelled.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{MaintainedRelation, MysqlTableOperation};
use spg_storage::RowLocator;

use super::{MysqlTarget, TargetKind, Verdict, answer, corrupt, failed, ok, tell};
use crate::{CancelToken, Engine, EngineError, QueryResult};

/// How many rows a CHECK reads between two looks at its token.
const CANCEL_EVERY: usize = 1024;

impl Engine {
    /// CHECK only reads, as CHECKSUM does, so it holds nobody back.
    pub(super) fn mysql_check(
        &self,
        targets: &[MaintainedRelation],
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let mut rows = Vec::new();
        for target in targets {
            let found = self.mysql_target(&target.name);
            let verdict = self.check_verdict(&target.name, &found, cancel)?;
            tell(&mut rows, &found.label, MysqlTableOperation::Check, verdict);
        }
        Ok(answer(rows))
    }

    fn check_verdict(
        &self,
        name: &str,
        target: &MysqlTarget,
        cancel: CancelToken<'_>,
    ) -> Result<Verdict, EngineError> {
        if let Some(message) = self.mysql_unlocked(name, false) {
            return Ok(failed(message));
        }
        Ok(match &target.kind {
            TargetKind::Table(keys) => {
                for key in keys {
                    if !self.table_layout_is_consistent(key, cancel)? {
                        return Ok(corrupt("Inconsistent table layout".into()));
                    }
                }
                match self.unreadable_frozen_rows(keys, cancel)? {
                    0 => ok(),
                    n => corrupt(alloc::format!("{n} frozen rows cannot be read")),
                }
            }
            TargetKind::View => match self.refuse_write_through_invalid_view(name) {
                Err(EngineError::Unsupported(message)) => corrupt(message),
                other => other.map(|()| ok())?,
            },
            TargetKind::System => ok(),
            TargetKind::NoDatabase => corrupt(target.refusal()),
            TargetKind::Missing => failed(target.refusal()),
        })
    }

    fn table_layout_is_consistent(
        &self,
        key: &str,
        cancel: CancelToken<'_>,
    ) -> Result<bool, EngineError> {
        let Some(table) = self.active_catalog().get_by_key(key) else {
            return Ok(false);
        };
        let row_count = table.row_count();
        if table.headers().len() != row_count || table.rowids().len() != row_count {
            return Ok(false);
        }
        let width = table.schema().columns.len();
        for (n, row) in table.rows().iter().enumerate() {
            if n % CANCEL_EVERY == 0 {
                cancel.check()?;
            }
            if row.values.len() != width {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// How many rows a freeze moved out of the tables `keys` name no
    /// segment gives back, which every read leaves out.
    fn unreadable_frozen_rows(
        &self,
        keys: &[String],
        cancel: CancelToken<'_>,
    ) -> Result<usize, EngineError> {
        let cat = self.active_catalog();
        let tables = keys.iter().filter_map(|key| cat.get_by_key(key));
        let mut unread = 0;
        for table in tables.filter(|t| t.has_cold_rows_fast()) {
            let key = &table.schema().name;
            let entries = table.cold_capable_indices().flat_map(|i| i.iter_asc());
            for (n, (row, at)) in entries.enumerate() {
                if n % CANCEL_EVERY == 0 {
                    cancel.check()?;
                }
                for locator in at {
                    if let RowLocator::Cold { segment_id, .. } = locator
                        && cat.resolve_cold_locator(key, *segment_id, row).is_none()
                    {
                        unread += 1;
                    }
                }
            }
        }
        Ok(unread)
    }
}
