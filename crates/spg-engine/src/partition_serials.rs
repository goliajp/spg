//! A row inserted through a partitioned table takes its serial values
//! before it is routed, in the order the statement lists the rows, as
//! PostgreSQL computes defaults before routing. Numbering after routing
//! went partition by partition, so the values came out in another order.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, InsertStatement, Literal};
use spg_storage::{ColumnSchema, StorageError};

use crate::{Engine, EngineError};

impl Engine {
    /// Fill `parent`'s serial columns in every row of `stmt` that leaves
    /// them to their default.
    pub(crate) fn number_before_routing(
        &mut self,
        stmt: &mut InsertStatement,
        parent: &str,
        cols: &[ColumnSchema],
    ) -> Result<(), EngineError> {
        for (pos, col) in cols.iter().enumerate().filter(|(_, c)| c.auto_increment) {
            let at = match &stmt.columns {
                None => Some(pos),
                Some(list) => list.iter().position(|n| n.eq_ignore_ascii_case(&col.name)),
            };
            let open: Vec<usize> = (0..stmt.rows.len())
                .filter(|&r| {
                    at.is_none_or(|a| crate::dml::is_column_default_marker(&stmt.rows[r][a]))
                })
                .collect();
            if open.is_empty() {
                continue;
            }
            let seq =
                crate::auto_counter::column_counter_sequence(self.active_catalog(), parent, col);
            self.ensure_implicit_sequence(&seq);
            let Some(mut def) = self.live_sequence(&seq) else {
                continue;
            };
            let at = match at {
                Some(a) => a,
                None => {
                    let list = stmt.columns.get_or_insert_with(Vec::new);
                    list.push(String::from(&col.name));
                    for row in &mut stmt.rows {
                        row.push(Expr::Literal(Literal::Null));
                    }
                    list.len() - 1
                }
            };
            for r in open {
                let v = def
                    .advance(&seq)
                    .map_err(|e: StorageError| EngineError::Storage(e))?;
                stmt.rows[r][at] = Expr::Literal(Literal::Integer(v));
            }
            self.advance_sequence(&seq, def.last_value);
        }
        Ok(())
    }
}
