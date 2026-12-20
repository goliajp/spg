use super::*;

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
        if crate::zero_dates::is_zero(&v) && crate::mysql_store::same_type(from, to) {
            return Ok(v);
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
    /// Replace the column and return the number of visible rows converted.
    pub(super) fn replace_column(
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
    pub(super) fn refuse_shared_keys(&self, key: &str) -> Result<(), EngineError> {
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
