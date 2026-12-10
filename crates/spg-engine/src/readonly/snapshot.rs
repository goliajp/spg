//! The snapshot path: a statement read against a `CatalogSnapshot`,
//! borrowing no engine.

use alloc::vec::Vec;

use spg_sql::ast::Statement;
use spg_sql::parser::{self, ParseError};
use spg_storage::{ColumnSchema, Value};

use crate::describe;
use crate::{
    CancelToken, CatalogSnapshot, Engine, EngineError, QueryResult, expand_group_by_all, reorder,
    resolve_order_by_position, rewrite_clock_calls, substitute_placeholders,
};

/// A transient engine over the snapshot's state: cheap to build (no I/O,
/// the catalog's tables are shared), so the read path stays as it is.
fn over_snapshot(snapshot: &CatalogSnapshot) -> Engine {
    Engine {
        world: crate::world::WorldRef::Owned(crate::world::World {
            catalog: snapshot.catalog.clone(),
            statistics: snapshot.statistics.clone(),
            ..crate::world::World::default()
        }),
        clock: snapshot.clock,
        max_query_rows: snapshot.max_query_rows,
        ..Engine::default()
    }
}

impl Engine {
    /// `execute_readonly` against a `CatalogSnapshot`, without an `Engine`
    /// borrow alongside it; DDL and DML are refused the same way.
    pub fn execute_readonly_on_snapshot(
        snapshot: &CatalogSnapshot,
        sql: &str,
    ) -> Result<QueryResult, EngineError> {
        Self::execute_readonly_on_snapshot_with_cancel(snapshot, sql, CancelToken::none())
    }

    /// v7.11.1 — `execute_readonly_on_snapshot` with cooperative
    /// cancellation. Builds a transient `Engine` over the snapshot
    /// state, runs `execute_readonly_with_cancel`, drops. The
    /// transient engine is cheap to construct (no I/O; everything
    /// is just struct moves) and lets the existing read path stay
    /// untouched.
    pub fn execute_readonly_on_snapshot_with_cancel(
        snapshot: &CatalogSnapshot,
        sql: &str,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let transient = over_snapshot(snapshot);
        transient.execute_readonly_with_cancel(sql, cancel)
    }

    /// A prepared `Statement` with `params`, read-only against a snapshot,
    /// with no `Engine` borrow (a write is `WriteRequired`). A snapshot
    /// that drifted from the one it was prepared against answers the
    /// ordinary error; re-preparing is the caller's choice.
    pub fn execute_readonly_prepared_on_snapshot(
        snapshot: &CatalogSnapshot,
        stmt: Statement,
        params: &[Value<'static>],
    ) -> Result<QueryResult, EngineError> {
        Self::execute_readonly_prepared_on_snapshot_with_cancel(
            snapshot,
            stmt,
            params,
            CancelToken::none(),
        )
    }

    /// v7.18 — cancellable variant of
    /// [`Engine::execute_readonly_prepared_on_snapshot`].
    pub fn execute_readonly_prepared_on_snapshot_with_cancel(
        snapshot: &CatalogSnapshot,
        mut stmt: Statement,
        params: &[Value<'static>],
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        cancel.check()?;
        substitute_placeholders(&mut stmt, params)?;
        let transient = over_snapshot(snapshot);
        // 9.2.0 — fold what the parameters made constant; see
        // `Engine::execute_prepared_in_as`.
        transient.fold_constants(&mut stmt);
        transient.execute_readonly_stmt_with_cancel(stmt, cancel)
    }

    /// v7.18 — describe a prepared `Statement` against a
    /// `CatalogSnapshot`. Same `(parameter_oids, output_columns)`
    /// shape as [`Engine::describe_prepared`]; resolves names
    /// against the snapshot's catalog instead of `self`. Pure
    /// function — no engine state read.
    pub fn describe_prepared_on_snapshot(
        snapshot: &CatalogSnapshot,
        stmt: &Statement,
    ) -> (Vec<u32>, Vec<ColumnSchema>) {
        describe::describe_prepared(stmt, &snapshot.catalog)
    }

    /// [`Engine::prepare`] against a snapshot, without the writer lock.
    ///
    /// # Errors
    /// [`ParseError`] from the parser, or a FROM name given twice at one
    /// level; the rest of the schema is checked at execute.
    pub fn prepare_on_snapshot(
        snapshot: &CatalogSnapshot,
        sql: &str,
    ) -> Result<Statement, ParseError> {
        let mut stmt = parser::parse_statement_with(sql, spg_sql::lexer::Dialect::PG)?;
        // checked as parsed, before the pre-passes below rewrite its FROM lists
        over_snapshot(snapshot).refuse_duplicate_names(&stmt)?;
        let now_micros = snapshot.clock.map(|f| f());
        // A snapshot carries no session, so PG's reading — the stricter one — is the honest default
        // here. A snapshot carries no session, so there is no zone to read the local-clock family
        // in — UTC, as before.
        rewrite_clock_calls(&mut stmt, now_micros, false, 0);
        if let Statement::Select(s) = &mut stmt {
            expand_group_by_all(s);
            resolve_order_by_position(s);
            reorder::reorder_joins(s, &snapshot.catalog, &snapshot.statistics);
        }
        Ok(stmt)
    }
}
