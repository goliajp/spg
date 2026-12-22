//! A row inserted through a partitioned table takes its serial values
//! before it is routed, in the order the statement lists the rows, as
//! PostgreSQL computes defaults before routing. Numbering after routing
//! went partition by partition, so the values came out in another order.
//! The other defaults are the parent's too, which a partition attached
//! with defaults of its own does not share.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, InsertStatement, Literal};
use spg_storage::{ColumnSchema, StorageError};

use crate::operand_types::constant_calls::keep_stored;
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

    /// Write `parent`'s default into every cell of `stmt` that leaves its
    /// column to it.
    pub(crate) fn default_before_routing(
        &self,
        stmt: &mut InsertStatement,
        cols: &[ColumnSchema],
    ) -> Result<(), EngineError> {
        let default_of = |c: &ColumnSchema| -> Result<Option<Expr>, EngineError> {
            if let Some(text) = &c.runtime_default {
                let mut e = spg_sql::parser::parse_expression(text).map_err(EngineError::Parse)?;
                keep_stored(&mut e, self.active_catalog());
                return Ok(Some(e));
            }
            Ok(c.default.clone().map(|v| crate::zero_dates::written(v)))
        };
        let width = stmt.rows.iter().map(Vec::len).max().unwrap_or(0);
        let list = stmt
            .columns
            .get_or_insert_with(|| cols.iter().take(width).map(|c| c.name.clone()).collect());
        for col in cols.iter().filter(|c| !c.auto_increment) {
            let Some(def) = default_of(col)? else {
                continue;
            };
            match list.iter().position(|n| n.eq_ignore_ascii_case(&col.name)) {
                Some(at) => {
                    for row in &mut stmt.rows {
                        if row
                            .get(at)
                            .is_some_and(crate::dml::is_column_default_marker)
                        {
                            row[at] = def.clone();
                        }
                    }
                }
                None => {
                    list.push(String::from(&col.name));
                    stmt.rows.iter_mut().for_each(|r| r.push(def.clone()));
                }
            }
        }
        Ok(())
    }
}
