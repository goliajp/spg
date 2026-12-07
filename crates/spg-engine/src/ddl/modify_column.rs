//! MySQL's `MODIFY COLUMN c <definition>` and `CHANGE COLUMN old new
//! <definition>`: the definition replaces the column's whole, so what it
//! does not say again is gone. Changes that alter the stored representation
//! convert values as an INSERT would.

mod varchar;

use super::*;
use crate::mysql_command_info::integer_alter_records;
use varchar::VarcharGrowth;

/// The `row`-th value of a column whose definition becomes another.
struct Converted<'a> {
    from: &'a ColumnSchema,
    to: &'a ColumnSchema,
    strict: bool,
    warnings: Vec<crate::MysqlWarning>,
}

/// Whether only the length of a string type differs.
fn same_string(from: &ColumnSchema, to: &ColumnSchema) -> bool {
    let kind = crate::system_catalog::mysql_data_type_text_of;
    let collation = crate::system_catalog::mysql_collation_name;
    kind(from) == kind(to)
        && collation(from) == collation(to)
        && !matches!(from.ty, DataType::Text)
        && to.mysql_members().is_none()
}

/// MySQL's refusal to shorten a value, which is not the one of an INSERT.
fn truncated(e: &EngineError, to: &ColumnSchema, row: usize) -> EngineError {
    let message = alloc::format!("{e}");
    if !message.contains("Data too long for column") {
        return e.clone();
    }
    EngineError::Raised {
        sqlstate: "01000".into(),
        message: alloc::format!("Data truncated for column '{}' at row {row}", to.name),
    }
}

impl Converted<'_> {
    fn value(&mut self, v: Value<'static>, row: usize) -> Result<Value<'static>, EngineError> {
        let Self { from, to, .. } = *self;
        if v.is_null() {
            if to.nullable {
                return Ok(v);
            }
            if self.strict {
                return Err(EngineError::Unsupported("Invalid use of NULL value".into()));
            }
            self.warnings.push(crate::MysqlWarning {
                level: "Warning",
                code: 1265,
                message: alloc::format!("Data truncated for column '{}' at row {row}", to.name),
            });
            return Ok(crate::conversions::mysql_ignore_fit(v, to));
        }
        let v = match v {
            Value::BpChar(s) => Value::text(String::from(s.trim_end_matches(' '))),
            v => v,
        };
        // an ENUM or SET keeps its labels, its numbers what they then are
        let listed = to.mysql_members().is_some();
        let source = if listed { None } else { from.mysql_members() };
        let v = crate::mysql_store::from_string(v, source.as_ref(), to);
        let v =
            crate::dml::mysql_assign::assign(v, to, row, !self.strict, None, &mut self.warnings)
                .map_err(|e| {
                    if same_string(from, to) {
                        truncated(&e, to, row)
                    } else {
                        e
                    }
                })?;
        crate::dml::mysql_assign::stored(v, to)
    }
}

impl Engine {
    pub(super) fn alter_modify_column(
        &mut self,
        tbl: &str,
        column: String,
        rename_to: Option<String>,
        mut definition: ColumnDef,
        position: Option<spg_sql::ast::ColumnPosition>,
    ) -> Result<(), EngineError> {
        let mysql = self.sess().speaks_mysql;
        let table = self.active_catalog().get(tbl).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound { name: tbl.into() })
        })?;
        let mut cols = table.schema().columns.clone();
        let pos = (cols.iter())
            .position(|c| c.name.eq_ignore_ascii_case(&column))
            .ok_or_else(|| {
                EngineError::Storage(StorageError::ColumnNotFound {
                    column: column.clone(),
                })
            })?;
        let old = cols[pos].clone();
        let key = table.schema().name.clone();
        let ordinary = table.schema().partition_role.is_none();
        let primary = (table.schema().uniqueness_constraints.iter())
            .any(|uc| uc.is_primary_key && uc.columns.contains(&pos));
        let mut warns = alloc::vec::Vec::new();
        if mysql {
            let collation = crate::mysql_decl::table_collation(table);
            crate::mysql_decl::column(
                &mut definition,
                collation,
                &mut warns,
                !self.sess().mysql_binary_execute,
            )?;
        }
        self.sess_mut().mysql_stmt_warnings.append(&mut warns);
        if primary && definition.mysql.says_null {
            return Err(crate::mysql_table_rules::null_in_primary_key());
        }
        definition.name.clone_from(&old.name);
        definition.nullable &= !primary;
        let inline_key = super::add_column::inline_key_of(&definition);
        let inline_check = definition.check.clone();
        let mut new = self.column_schema_of(definition, mysql)?;
        self.resolve_declared_type(&mut new)?;
        self.bind_column_collation(&mut new);
        cols[pos] = new.clone();
        self.refuse_stored_change(&old, &new, &cols)?;
        let plain_alter =
            mysql && inline_key.is_none() && inline_check.is_none() && position.is_none();
        let varchar_growth = if plain_alter
            && ordinary
            && rename_to.is_none()
            && !cols.iter().any(|c| c.generated_stored_expr.is_some())
        {
            VarcharGrowth::between(&old, &new)
        } else {
            None
        };
        if matches!(varchar_growth, Some(VarcharGrowth::SamePrefix)) {
            let table = self
                .active_catalog_mut()
                .get_by_key_mut(&key)
                .expect("found above");
            table.schema_mut().columns[pos] = new;
            self.mysql_note_alter_records(0);
            return Ok(());
        }
        let generated = new.generated_stored_expr.is_some();
        let converted_rows = self.replace_column(&key, pos, &old, &new, !generated)?;
        let records = match varchar_growth {
            Some(VarcharGrowth::WiderPrefix) => Some(converted_rows),
            _ if plain_alter && !generated => integer_alter_records(&old, &new, converted_rows),
            _ => None,
        };
        match (old.auto_increment, new.auto_increment) {
            (false, true) => {
                self.serials_take_defaults(&key, Some(&old.name));
                self.active_catalog_mut().register_serial(&key, &old.name);
            }
            (true, false) => self.active_catalog_mut().forget_serial(&key, &old.name),
            _ => {}
        }
        if cols.iter().any(|c| c.generated_stored_expr.is_some()) {
            self.regenerate_table(&key)?;
        }
        self.refuse_shared_keys(&key)?;
        self.note_fresh_table(&key, false);
        self.measure_rebuilt(&key, None, false);
        if let Some(k) = inline_key {
            self.alter_add_table_constraint(tbl, k, spg_sql::ast::SrcToken::NONE)?;
        }
        if let Some(expr) = inline_check {
            let check = spg_sql::ast::TableConstraint::Check {
                name: None,
                expr,
                not_valid: false,
                no_inherit: false,
            };
            self.alter_add_table_constraint(tbl, check, spg_sql::ast::SrcToken::NONE)?;
        }
        if let Some(p) = position {
            self.move_column(tbl, &old.name, &p)?;
        }
        if let Some(n) = rename_to.filter(|n| *n != old.name) {
            self.alter_rename_column(tbl, old.name, n)?;
        }
        if let Some(records) = records {
            self.mysql_note_alter_records(records);
        }
        Ok(())
    }

    /// A column computed when read cannot become a stored one, nor the other
    /// way round, and a plain one becomes neither.
    fn refuse_stored_change(
        &self,
        old: &ColumnSchema,
        new: &ColumnSchema,
        cols: &[ColumnSchema],
    ) -> Result<(), EngineError> {
        let computed = |c: &ColumnSchema| {
            let expr = c.generated_stored_expr.as_ref();
            expr.map(|_| c.mysql.as_ref().is_some_and(|m| m.is_virtual))
        };
        // a stored column may become a plain one, and a plain one a stored one
        if (computed(old) == Some(true)) != (computed(new) == Some(true)) {
            return Err(EngineError::Unsupported(
                "'Changing the STORED status' is not supported for generated columns.".into(),
            ));
        }
        self.refuse_mutable_column(new, cols)
    }

    /// Replace the column and return the number of visible rows converted.
    fn replace_column(
        &mut self,
        key: &str,
        pos: usize,
        old: &ColumnSchema,
        new: &ColumnSchema,
        convert: bool,
    ) -> Result<usize, EngineError> {
        let snapshot = self.current_snapshot();
        let strict = self.sess().mysql_strict;
        let table = (self.active_catalog().get_by_key(key)).expect("found above");
        if table.has_cold_rows_fast() && table.count_cold_locators() > 0 {
            return Err(EngineError::Unsupported(alloc::format!(
                "ALTER TABLE {:?}: the table has cold rows; run COMPACT and retry",
                spg_sql::namespace::relname(key)
            )));
        }
        let mut to = Converted {
            from: old,
            to: new,
            strict,
            warnings: Vec::new(),
        };
        let mut unseen = Converted {
            from: old,
            to: new,
            strict: false,
            warnings: Vec::new(),
        };
        let mut values = Vec::with_capacity(table.rows().len());
        let mut nth = 0;
        for (i, row) in table.rows().iter().enumerate() {
            let v = row.values.get(pos).cloned().unwrap_or(Value::Null);
            values.push(if !convert {
                v
            } else if table.is_row_visible(i, &snapshot) {
                nth += 1;
                to.value(v, nth)?
            } else {
                // a version no snapshot sees is still written by the new type
                unseen.value(v, 0).unwrap_or(Value::Null)
            });
        }
        let warnings = to.warnings;
        let table = (self.active_catalog_mut().get_by_key_mut(key)).expect("found above");
        table.schema_mut().columns[pos] = new.clone();
        table.set_column_values(pos, values);
        table.rebuild_indices_pub();
        self.sess_mut().mysql_stmt_warnings.extend(warnings);
        Ok(nth)
    }

    /// Refuses a table whose converted values now share a unique key.
    fn refuse_shared_keys(&self, key: &str) -> Result<(), EngineError> {
        let snapshot = self.current_snapshot();
        let mysql = self.sess().speaks_mysql;
        let table = (self.active_catalog().get_by_key(key)).expect("found above");
        let rows: Vec<_> = (table.scan_visible(&snapshot))
            .map(|(_, r)| r.clone())
            .collect();
        for uc in &table.schema().uniqueness_constraints {
            let cat = self.active_catalog();
            if let Some(d) = crate::constraints::first_duplicate_key(cat, key, uc, mysql, &snapshot)
            {
                return Err(d.refusal(key, mysql));
            }
        }
        (table.indices().iter().filter(|i| i.is_unique)).try_for_each(|i| {
            crate::constraints::check_existing_unique_violation(
                i,
                table.schema(),
                &rows,
                mysql,
                Some(self.active_catalog()),
            )
        })
    }
}
