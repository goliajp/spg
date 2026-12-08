//! `ALTER TABLE … ADD COLUMN`.

use super::*;

impl Engine {
    pub(super) fn alter_add_column(
        &mut self,
        tbl: &str,
        mut column: ColumnDef,
        if_not_exists: bool,
        position: Option<spg_sql::ast::ColumnPosition>,
    ) -> Result<(), EngineError> {
        let clock = self.default_now_micros();
        let add_mysql = self.sess().speaks_mysql;
        let report_numbers = !self.sess().mysql_binary_execute;
        let mut warns = alloc::vec::Vec::new();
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
                self.notice(alloc::format!(
                    "column \"{}\" of relation \"{}\" already exists, skipping",
                    column.name,
                    spg_sql::namespace::relname(tbl)
                ));
                return Ok(());
            }
            return Err(repeated_column(&column.name, tbl, add_mysql));
        }
        if add_mysql {
            crate::mysql_decl::column(
                &mut column,
                crate::mysql_decl::table_collation(table),
                &mut warns,
                report_numbers,
            )?;
        }
        let col_name = column.name.clone();
        let constant_default = (column.default.clone())
            .filter(|d| !add_mysql && !is_nextval_call(d) && !is_runtime_default_expr(d));
        let nullable = column.nullable;
        let has_default = column.default.is_some() || column.auto_increment;
        let inline_check = column.check.clone().map(|e| e.to_string());
        let inline_no_inherit = column.check_no_inherit;
        let inline_check_name = column
            .constraint_names
            .checks
            .first()
            .and_then(|c| c.0.clone());
        let inline_key = inline_key_of(&column);
        let identity_options = column
            .identity
            .map(|_| column.identity_options.clone().unwrap_or_default());
        let mut cols = table.schema().columns.clone();
        cols.push(ColumnSchema::new(column.name.clone(), DataType::Text, true));
        // PostgreSQL 18.6 reads an added column's type twice before its default: bound with
        // its position, then described; each child that takes the column reads it once more
        let declared = self.declared_precision(core::slice::from_ref(&column));
        self.warn_bound_precision(declared.as_ref());
        self.warn_described_precision(declared.as_ref());
        let stored = crate::expr_names::stored_exprs_of(core::slice::from_ref(&column), &[]);
        for (e, place) in &stored {
            self.check_expr_names(e, &cols, *place)?;
        }
        let mut col_schema = self.column_schema_of(column, add_mysql)?;
        self.resolve_declared_type(&mut col_schema)?;
        let written = col_schema.collation_name.clone();
        crate::collate_column::refuse_on_column(&col_schema, self.active_catalog())
            .and_then(|()| super::column_storage::check(self.active_catalog(), &col_schema))
            .map(|()| self.bind_column_collation(&mut col_schema))?;
        // as CREATE TABLE refuses it; a statement a log replays adds what its release added
        if let (Some(w), Some(bound)) = (&written, &col_schema.collation_name)
            && !add_mysql
            && !crate::replay_mode::active()
            && (!crate::collate::is_known(bound) || self.unlisted_declared(w))
        {
            return Err(self.undeclarable_collation(w, bound, 0));
        }
        *cols.last_mut().expect("the column just pushed") = col_schema.clone();
        for (e, _) in &stored {
            crate::operand_types::check_stored(e, &cols, self.active_catalog(), add_mysql)?;
        }
        self.refuse_mutable_column(&col_schema, &cols)?;
        // CREATE TABLE left its failure to each INSERT; ADD COLUMN computes it now
        if let Some(d) = &constant_default
            && col_schema.runtime_default.is_some()
            && col_schema.user_enum_type.is_none()
            && !crate::replay_mode::active()
            && let Some(e) =
                super::stored_quals::failing_constant_default(d, &col_schema, self.active_catalog())
        {
            return Err(e);
        }
        // a computed default or a counter is computed per row, as PG rewrites the table
        let per_row = identity_options.is_none()
            && (col_schema.runtime_default.is_some() || col_schema.auto_increment);
        let default = if !per_row && (has_default || col_schema.runtime_default.is_some()) {
            Some(self.column_default_value(&col_schema, clock, None)?)
        } else {
            None
        };
        let table = self.active_catalog_mut().get_mut(tbl).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound { name: tbl.into() })
        })?;
        let row_count = table.row_count();
        // NOT NULL without a DEFAULT errors when the table has rows, as in PG
        let fill_value: Value<'static> = if per_row {
            Value::Null
        } else if let Some(v) = default {
            v
        } else if nullable || row_count == 0 {
            Value::Null
        } else {
            return Err(EngineError::Unsupported(alloc::format!(
                "column \"{col_name}\" of relation \"{rel}\" contains null values",
                rel = spg_sql::namespace::relname(tbl)
            )));
        };
        let serial = col_schema.auto_increment;
        let generated = col_schema.generated_stored_expr.is_some();
        let table_key = table.schema().name.clone();
        // MySQL's `AFTER a` / `FIRST` places the column (measured on 9.7.2)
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
        if serial {
            self.serials_take_defaults(&table_key, Some(&col_name));
        }
        if per_row {
            self.fill_added_column(&table_key, &col_name, clock)?;
        }
        if generated {
            self.regenerate_table(&table_key)?;
            self.note_fresh_table(&table_key, false);
        }
        if let Some(key) = inline_key {
            self.alter_add_table_constraint(tbl, key, spg_sql::ast::SrcToken::NONE)?;
        }
        let cat = self.active_catalog().clone();
        let table = self
            .active_catalog_mut()
            .get_by_key_mut(&table_key)
            .expect("the column was just added");
        // the CHECK is checked on the rows, as PG does; a refusal drops the column
        if let Some(src) = inline_check {
            let pos = table.schema().columns.len() - 1;
            let name = inline_check_name
                .clone()
                .unwrap_or_else(|| alloc::format!("{tbl}_{col_name}_check"));
            if let Err(e) = crate::constraints::validate_check_against_existing_rows(
                (&cat, table),
                tbl,
                &name,
                &src,
            ) {
                table.drop_column(pos);
                return Err(e);
            }
            table
                .schema_mut()
                .checks
                .push(spg_storage::CheckConstraint {
                    // unnamed, `pg_check_connames` gives it PG's generated name
                    name: inline_check_name,
                    expr: src,
                    validated: true,
                    no_inherit: inline_no_inherit,
                    declared_locally: false,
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
        self.sess_mut().mysql_stmt_warnings.append(&mut warns);
        Ok(())
    }

    /// Each existing row's value of the new column: its default, or the next number.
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
            let default = |l: bool| l.then(|| self.column_default_value(&col, clock, Some(&sess)));
            (live.iter())
                .map(|&l| default(l).unwrap_or(Ok(Value::Null)))
                .collect::<Result<_, _>>()?
        };
        self.active_catalog_mut()
            .get_by_key_mut(key)
            .expect("the column was just added")
            .set_column_values(pos, values);
        self.note_fresh_table(key, false);
        self.measure_rebuilt(key, None, false);
        Ok(())
    }

    /// A new counter column's rows, numbered in stored order from its sequence.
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
        if let Some(def) = self.live_sequence(&seq) {
            let floor = if def.is_called {
                def.last_value + 1
            } else {
                def.last_value
            };
            floors.insert(pos, crate::auto_counter::SeqCounter::own(floor, def));
        }
        let mut cursors = alloc::collections::BTreeMap::new();
        let t = self
            .active_catalog()
            .get_by_key(key)
            .expect("the column was just added");
        let mut out = Vec::with_capacity(live.len());
        for &l in live {
            if !l {
                out.push(Value::Null);
                continue;
            }
            let n = crate::auto_counter::pg_next_auto(t, pos, col, &floors, &mut cursors)?;
            // a value of the column's own type: `serial` is an integer, not a bigint
            let r = |t: &str| EngineError::Unsupported(alloc::format!("{t} out of range"));
            use spg_storage::DataType as D;
            out.push(match col.ty {
                D::SmallInt => Value::SmallInt(i16::try_from(n).map_err(|_| r("smallint"))?),
                D::Int => Value::Int(i32::try_from(n).map_err(|_| r("integer"))?),
                _ => Value::BigInt(n),
            });
        }
        if let Some(&last) = cursors.get(&pos)
            && self.active_catalog().has_sequence(&seq)
        {
            self.advance_sequence(&seq, last);
        }
        Ok(out)
    }
}

/// `ADD COLUMN id bigserial PRIMARY KEY`, `ADD COLUMN k int UNIQUE`: the table constraint on that one column, which was once dropped with no index.
pub(super) fn inline_key_of(column: &ColumnDef) -> Option<spg_sql::ast::TableConstraint> {
    use spg_sql::ast::TableConstraint as C;
    if column.is_primary_key {
        Some(C::PrimaryKey {
            prefix_lengths: Vec::new(),
            include: Vec::new(),
            name: column.constraint_names.primary_key.clone(),
            columns: alloc::vec![column.name.clone()],
            deferrable: column.constraint_deferrable,
            initially_deferred: column.constraint_initially_deferred,
            using_index: None,
        })
    } else if column.is_unique {
        Some(C::Unique {
            include: Vec::new(),
            name: column.constraint_names.unique.clone(),
            columns: alloc::vec![column.name.clone()],
            nulls_not_distinct: column.unique_nulls_not_distinct,
            deferrable: column.constraint_deferrable,
            initially_deferred: column.constraint_initially_deferred,
            prefix_lengths: Vec::new(),
            descending: Vec::new(),
            using_index: None,
        })
    } else {
        None
    }
}
