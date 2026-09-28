//! `ALTER TABLE … ADD COLUMN`.

use super::*;

impl Engine {
    pub(super) fn alter_add_column(
        &mut self,
        tbl: &str,
        column: ColumnDef,
        if_not_exists: bool,
        position: Option<spg_sql::ast::ColumnPosition>,
    ) -> Result<(), EngineError> {
        // v7.13.0 — mailrs round-5 G1. Append-only column add
        // with back-fill of the DEFAULT (or NULL) into every
        // existing row. Column positions don't shift, so we
        // skip index rebuild.
        let clock = self.default_now_micros();
        let add_mysql = self.sess().speaks_mysql;
        let table = self.active_catalog_mut().get_mut(tbl).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound { name: tbl.into() })
        })?;
        if table
            .schema()
            .columns
            .iter()
            .any(|c| c.name.eq_ignore_ascii_case(&column.name))
        {
            if if_not_exists {
                // v7.39 (read01 round 46) — PG's IF NOT EXISTS skip NOTICE.
                self.notice(alloc::format!(
                    "column {:?} of relation {:?} already exists, skipping",
                    column.name,
                    tbl
                ));
                return Ok(());
            }
            // v7.39 (read01 round 45) — PG wording (42701 at the wire).
            return Err(EngineError::Unsupported(alloc::format!(
                "column {:?} of relation {:?} already exists",
                column.name,
                tbl
            )));
        }
        let col_name = column.name.clone();
        let nullable = column.nullable;
        let has_default = column.default.is_some() || column.auto_increment;
        // v7.38.3 (sentori 2.2) — the inline `CHECK (…)` on an ADD COLUMN.
        // The parser has always put it on the ColumnDef and this path has
        // never read it, so `ALTER TABLE t ADD COLUMN env text CHECK (env
        // IN ('a','b'))` was ACCEPTED and registered nothing: pg_constraint
        // showed no row and a violating INSERT went in. A constraint that
        // silently does not exist is worse than one that loudly does not
        // work. (The separate `ADD CONSTRAINT` form was always enforced —
        // only the inline-on-ADD-COLUMN spelling vanished.)
        let inline_check = column.check.clone().map(|e| e.to_string());
        let inline_key = inline_key_of(&column);
        let identity_options = column
            .identity
            .map(|_| column.identity_options.clone().unwrap_or_default());
        {
            let mut cols = table.schema().columns.clone();
            cols.push(ColumnSchema::new(column.name.clone(), DataType::Text, true));
            for (e, place) in
                crate::expr_names::stored_exprs_of(core::slice::from_ref(&column), &[])
            {
                self.check_expr_names(&e, &cols, place)?;
            }
        }
        let mut col_schema = column_def_to_schema(column, add_mysql)?;
        self.resolve_declared_type(&mut col_schema)?;
        let table = self.active_catalog_mut().get_mut(tbl).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound { name: tbl.into() })
        })?;
        let row_count = table.row_count();
        // 9.2.0 — a default that is computed, or a counter, is computed for
        // each row, as PostgreSQL does by writing the table out again. It
        // was computed once and copied: every row one `gen_random_uuid()`,
        // and NULL for `nextval` and `serial`.
        let per_row = identity_options.is_none()
            && (col_schema.runtime_default.is_some() || col_schema.auto_increment);
        // Compute the back-fill value. Literal / runtime DEFAULT
        // funnels through the same resolver that INSERT uses
        // (v7.9.21 `resolve_column_default_free`). NULL when
        // the column is nullable and has no DEFAULT. NOT NULL
        // without DEFAULT errors when the table has existing
        // rows — same as PG.
        let fill_value: Value<'static> = if per_row {
            Value::Null
        } else if has_default || col_schema.runtime_default.is_some() {
            resolve_column_default_free(&col_schema, clock, None)?
        } else if nullable || row_count == 0 {
            Value::Null
        } else {
            // v7.39 (read01 round 89) — PG's exact wording (23502):
            // `column "req" of relation "t" contains null values`.
            return Err(EngineError::Unsupported(alloc::format!(
                "column \"{col_name}\" of relation \"{tbl}\" contains null values"
            )));
        };
        let serial = col_schema.auto_increment;
        let table_key = table.schema().name.clone();
        // v7.39.9 — MySQL says where the column goes, and means it:
        // measured on 9.7.2, `AFTER a` lands it at ordinal 3 and pushes
        // the old third column to 4. Appending instead would answer a
        // different `SELECT *`.
        match &position {
            None => table.add_column(col_schema, fill_value),
            Some(spg_sql::ast::ColumnPosition::First) => {
                table.add_column_at(0, col_schema, fill_value);
            }
            Some(spg_sql::ast::ColumnPosition::After(after)) => {
                let Some(at) = table
                    .schema()
                    .columns
                    .iter()
                    .position(|c| c.name.eq_ignore_ascii_case(after))
                else {
                    return Err(EngineError::Storage(StorageError::ColumnNotFound {
                        column: after.clone(),
                    }));
                };
                table.add_column_at(at + 1, col_schema, fill_value);
            }
        }
        if per_row {
            self.fill_added_column(&table_key, &col_name, clock)?;
        }
        if let Some(key) = inline_key {
            self.alter_add_table_constraint(tbl, key, spg_sql::ast::SrcToken::NONE)?;
        }
        let table = self
            .active_catalog_mut()
            .get_by_key_mut(&table_key)
            .expect("the column was just added");
        // The column exists before the CHECK is validated, because the
        // predicate is written in terms of it. PG validates against the
        // rows already there and refuses the whole statement if any fails
        // — measured: adding `e text CHECK (e IS NOT NULL)` to a table
        // with a row errors ("is violated by some row"), while the same
        // column with a DEFAULT that satisfies it succeeds. On refusal the
        // column has to come back out; nothing else has happened yet.
        if let Some(src) = inline_check {
            let pos = table.schema().columns.len() - 1;
            let name = alloc::format!("{tbl}_{col_name}_check");
            if let Err(e) =
                crate::constraints::validate_check_against_existing_rows(table, tbl, &name, &src)
            {
                table.drop_column(pos);
                return Err(e);
            }
            table
                .schema_mut()
                .checks
                .push(spg_storage::CheckConstraint {
                    // Unnamed: `pg_check_connames` synthesises PG's
                    // `<table>_<column>_check` from the referenced column, the
                    // same name the CREATE TABLE spelling gets.
                    name: None,
                    expr: src,
                    validated: true,
                });
        }
        if let Some(options) = identity_options {
            let pos = table
                .schema()
                .columns
                .iter()
                .position(|c| c.name == col_name)
                .expect("the column was just added");
            let col = table.schema().columns[pos].clone();
            let seq = self.create_identity_sequence(tbl, &col, None, options)?;
            self.fill_identity_column(tbl, pos, &seq)?;
        }
        if serial {
            self.active_catalog_mut()
                .register_serial(&table_key, &col_name);
        }
        Ok(())
    }

    /// Give each existing row the new column's own value: the default
    /// evaluated for it, or the counter's next number.
    fn fill_added_column(
        &mut self,
        key: &str,
        name: &str,
        clock: Option<i64>,
    ) -> Result<(), EngineError> {
        let t = self
            .active_catalog()
            .get_by_key(key)
            .expect("the column was just added");
        let pos = t
            .schema()
            .columns
            .iter()
            .position(|c| c.name == name)
            .expect("just added");
        let col = t.schema().columns[pos].clone();
        let headers = t.headers();
        // a deleted row no snapshot can see needs no value
        let live: Vec<bool> = (0..t.rows().len())
            .map(|i| {
                headers
                    .get(i)
                    .is_some_and(|h| h.xmax == spg_storage::row_header::XMAX_ALIVE)
            })
            .collect();
        let values = if col.auto_increment {
            self.active_catalog_mut().register_serial(key, name);
            self.number_rows(key, &col, pos, &live)?
        } else {
            let sess = self.dml_session();
            let mut out = Vec::with_capacity(live.len());
            for &l in &live {
                out.push(if l {
                    resolve_column_default_free(&col, clock, Some(&sess))?
                } else {
                    Value::Null
                });
            }
            out
        };
        self.active_catalog_mut()
            .get_by_key_mut(key)
            .expect("the column was just added")
            .set_column_values(pos, values);
        // and its indexes are built again, as after any rewrite
        self.measure_rebuilt(key, None, false);
        Ok(())
    }

    /// The rows of a new counter column, numbered in the order they are
    /// stored, from the column's sequence — which then stands at the last.
    fn number_rows(
        &mut self,
        key: &str,
        col: &ColumnSchema,
        pos: usize,
        live: &[bool],
    ) -> Result<Vec<Value<'static>>, EngineError> {
        let seq = crate::auto_counter::column_counter_sequence(self.active_catalog(), key, col);
        if !self.sess().speaks_mysql {
            self.ensure_implicit_sequence(&seq);
        }
        let mut floors = alloc::collections::BTreeMap::new();
        if let Some(def) = self.active_catalog().sequence(&seq).cloned() {
            let floor = if def.is_called {
                def.last_value + 1
            } else {
                def.last_value
            };
            floors.insert(pos, crate::auto_counter::SeqCounter { floor, def });
        }
        let mut cursors = alloc::collections::BTreeMap::new();
        let t = self
            .active_catalog()
            .get_by_key(key)
            .expect("the column was just added");
        let mut out = Vec::with_capacity(live.len());
        for &l in live {
            out.push(if l {
                Value::BigInt(crate::auto_counter::pg_next_auto(
                    t,
                    pos,
                    col,
                    &floors,
                    &mut cursors,
                )?)
            } else {
                Value::Null
            });
        }
        if let Some(&last) = cursors.get(&pos)
            && self.active_catalog().has_sequence(&seq)
        {
            let _ = self
                .active_catalog_mut()
                .sequence_set_value(&seq, last, true);
            if let Some(def) = self.active_catalog().sequence(&seq).cloned() {
                crate::stmt_sequences::refresh(&seq, def);
            }
        }
        Ok(out)
    }
}

/// 9.2.0 — `ADD COLUMN id bigserial PRIMARY KEY` and `ADD COLUMN k int
/// UNIQUE` are the table constraints on that one column. The column was
/// added and the keyword dropped: no index, and duplicates went in.
fn inline_key_of(column: &ColumnDef) -> Option<spg_sql::ast::TableConstraint> {
    use spg_sql::ast::TableConstraint as C;
    let columns = alloc::vec![column.name.clone()];
    if column.is_primary_key {
        Some(C::PrimaryKey {
            name: None,
            columns,
            deferrable: column.constraint_deferrable,
            initially_deferred: column.constraint_initially_deferred,
            using_index: None,
        })
    } else if column.is_unique {
        Some(C::Unique {
            name: None,
            columns,
            nulls_not_distinct: column.unique_nulls_not_distinct,
            deferrable: column.constraint_deferrable,
            initially_deferred: column.constraint_initially_deferred,
            prefix_lengths: Vec::new(),
            using_index: None,
        })
    } else {
        None
    }
}
