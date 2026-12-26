//! The tables a read-only WITH's queries become before the query over them.

use alloc::string::String;

use spg_storage::TableSchema;

use super::{infer_column_types, session_engine};
use crate::transition_tables::HeldRows;
use crate::{CancelToken, Engine, EngineError, QueryResult, select_refers_to};

impl Engine {
    /// v7.37.43-T4.4 — read-only CTE materialiser used by the
    /// `&self` SELECT path. Caller guarantees no modifying CTE bodies are present.
    pub(crate) fn materialise_ctes_readonly(
        &self,
        ctes: &[spg_sql::ast::Cte],
        kept: &[(String, crate::cte_namesakes::Kept)],
        cancel: CancelToken<'_>,
        as_role: Option<&str>,
    ) -> Result<crate::Catalog, EngineError> {
        cancel.check()?;
        let mut catalog = self.active_catalog().clone();
        crate::cte_namesakes::keep(&mut catalog, kept)?;
        for cte in ctes {
            let body_select = cte.body.as_select().ok_or_else(|| {
                EngineError::Unsupported(alloc::format!(
                    "data-modifying CTE not supported on this SELECT entry"
                ))
            })?;
            // a CTE shadows a same-named relation for the outer query and
            // later CTEs, while a non-recursive body still sees the relation:
            // the body runs on the untouched clone, then the namesakes go. A
            // recursive self-reference is the CTE itself, so there they go first.
            let mut held = None;
            let (columns, mut rows) = if cte.recursive && select_refers_to(body_select, &cte.name) {
                let synthetic = spg_sql::ast::Cte {
                    name: cte.name.clone(),
                    body: spg_sql::ast::CteBody::Select(body_select.clone()),
                    recursive: true,
                    column_overrides: cte.column_overrides.clone(),
                    search: None,
                    cycle: None,
                    view: None,
                    materialized: None,
                };
                catalog.clear_name_for_statement(&cte.name);
                self.materialise_recursive_cte(&synthetic, &catalog, cancel)?
            } else {
                held = HeldRows::of(&catalog, cte);
                let mut body_engine = self.cte_engine(catalog.clone(), as_role);
                self.read_as_view_owner(&mut body_engine, cte.view.as_deref());
                let _stored = session_engine::running_view(&catalog, cte.view.as_deref());
                let read = held.as_ref().and_then(|h| h.columns.body.as_select());
                let read = read.unwrap_or(body_select);
                let body_result = (body_engine.exec_select_cancel(read, cancel))
                    .map_err(|e| self.invalid_view_body(e, cte.view.as_deref()))?;
                let QueryResult::Rows { columns, rows } = body_result else {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "CTE {:?} body did not return rows",
                        cte.name
                    )));
                };
                (columns, rows)
            };
            crate::aggregate::mysql_avg::materialize_rows(&mut rows, self.sess().speaks_mysql);
            let inferred = infer_column_types(&columns, &rows);
            let mut columns = inferred;
            if !cte.column_overrides.is_empty() {
                if cte.column_overrides.len() != columns.len() {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "CTE {:?} column list has {} names but body returns {} columns",
                        cte.name,
                        cte.column_overrides.len(),
                        columns.len()
                    )));
                }
                for (col, name) in columns.iter_mut().zip(cte.column_overrides.iter()) {
                    col.name.clone_from(name);
                }
            }
            crate::derived_names::make_unique(&mut columns);
            let schema = TableSchema::new(cte.name.clone(), columns);
            // v7.39 (round 156) — the body ran against the untouched clone;
            // from here on the CTE name resolves to the temp (PG scoping).
            catalog.clear_name_for_statement(&cte.name);
            catalog
                .create_statement_table(schema, spg_storage::shadowing::MadeIn::Scratch)
                .map_err(EngineError::Storage)?;
            let table = catalog
                .get_mut(&cte.name)
                .expect("just-created CTE table must exist");
            if let Some(held) = held {
                held.put_in(table);
            }
            for row in rows {
                table.insert(row).map_err(EngineError::Storage)?;
            }
        }
        Ok(catalog)
    }
}
