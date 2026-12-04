//! `ALTER COLUMN … TYPE`.

use super::*;

impl Engine {
    pub(crate) fn alter_column_type(
        &mut self,
        tbl: &str,
        column: String,
        (new_type, user_type, (time_precision, interval_fields), (elem_len, array_ndims)): (
            spg_sql::ast::ColumnTypeName,
            Option<String>,
            (Option<u8>, Option<spg_sql::interval_typmod::IntervalFields>),
            (Option<u32>, u8),
        ),
        using: Option<Expr>,
        collation: Option<(spg_sql::ast::Collation, alloc::string::String)>,
    ) -> Result<(), EngineError> {
        // not while a view reads the column or a column holds the table's rows
        if let Some((_, v)) = self.views_reading(tbl, &column).first() {
            let v = crate::ddl::shown_relation(self.active_catalog(), v);
            return Err(EngineError::Unsupported(alloc::format!(
                "cannot alter type of a column used by a view or rule\n\
                 DETAIL:  rule _RETURN on view {v} depends on column \"{column}\""
            )));
        }
        self.refuse_if_row_type_used(tbl)?;
        self.refuse_published_column_type(tbl, &column)?;
        // a user type target resolves as a declared column's type does
        let target = match user_type {
            Some(name) => {
                let mut c = ColumnSchema::new(column.clone(), DataType::Text, true);
                c.user_enum_type = Some(name);
                self.resolve_declared_type(&mut c)?;
                self.inherit_domain_collation(&mut c);
                Some(c)
            }
            None => {
                self.require_data_type_usage(column_type_to_data_type(new_type))?;
                None
            }
        };
        let new_data_type = target
            .as_ref()
            .map_or(column_type_to_data_type(new_type), |c| c.ty);
        let target_name: String = match &target {
            Some(c) => c
                .user_enum_type
                .clone()
                .or_else(|| c.user_domain_type.clone())
                .or_else(|| c.user_composite_type.clone())
                .or_else(|| c.user_range_type.clone())
                .unwrap_or_default(),
            None => crate::conversions::pg_type_name_for_error(new_data_type),
        };
        let mysql = self.sess().speaks_mysql;
        let cannot_cast = || {
            EngineError::Unsupported(alloc::format!(
                "column \"{column}\" cannot be cast automatically to type {target_name}\n\
                 HINT:  You might need to specify \"USING {column}::{target_name}\"."
            ))
        };
        // `TYPE <ty> COLLATE <name>`: refused on a non-collatable type, else re-collates; none resets
        let is_collatable = matches!(
            new_data_type,
            DataType::Text | DataType::Varchar(_) | DataType::Char(_)
        );
        if collation.is_some() {
            let cat = self.active_catalog();
            crate::collate_column::refuse_on_type(cat, new_data_type, target.as_ref())?;
        }
        // a collation PostgreSQL does not have is refused, by the dialect's own catalogue
        if let Some((_, name)) = &collation
            && !crate::collate::is_known(name)
        {
            return Err(crate::collate::unknown_collation_error(
                name,
                self.sess().speaks_mysql,
            ));
        }
        // warn only for a collation this build cannot perform
        if let Some((_, name)) = &collation
            && !crate::collate::is_supported(name)
        {
            self.warning(alloc::format!(
                "column \"{column}\" declares COLLATE \"{name}\", which this build \
                 cannot perform; SPG records the declaration and orders this column \
                 by bytes (the C collation)"
            ));
        }
        let mysql_dialect = self.sess().speaks_mysql;
        let bound = collation.as_ref().map(|(_, n)| self.bound_collation(n));
        // the table is written out again, as PostgreSQL does; unseen versions dropped, the rest converted
        let scan_snapshot = self.current_snapshot();
        let oldest_active = self.vacuum_oldest_active();
        let mvcc = self.mvcc_inplace;
        let table = self.active_catalog_mut().get_mut(tbl).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound { name: tbl.into() })
        })?;
        if mvcc {
            table.vacuum(oldest_active, false);
        }
        let col_pos = table
            .schema()
            .columns
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(&column))
            .ok_or_else(|| {
                EngineError::Unsupported(alloc::format!(
                    "column \"{column}\" of relation \"{}\" does not exist",
                    tbl
                ))
            })?;
        // cold-tier rows are encoded by the old type: refuse, not half-apply
        if table.has_cold_rows_fast() && table.count_cold_locators() > 0 {
            return Err(EngineError::Unsupported(alloc::format!(
                "ALTER COLUMN TYPE on {tbl:?}: cold-tier rows exist for this table; \
                 cold-tier schema rewrite is a v7.37 candidate. Run COMPACT to bring \
                 the cold rows back to the hot tier and retry."
            )));
        }
        let schema_cols = table.schema().columns.clone();
        // without USING the old type must convert by assignment
        let old = &schema_cols[col_pos];
        if using.is_none()
            && !mysql
            && target.is_none()
            && old.user_enum_type.is_none()
            && old.user_domain_type.is_none()
            && old.user_composite_type.is_none()
            && !crate::casts::assignable(old.ty, new_data_type)
        {
            return Err(cannot_cast());
        }
        // No text value becomes an enum label, nor any other a range, without a cast saying so.
        let made = |c: &ColumnSchema| c.user_enum_type.clone().or(c.user_range_type.clone());
        if using.is_none()
            && let Some(e) = target.as_ref().and_then(made)
            && made(&schema_cols[col_pos]).as_ref() != Some(&e)
        {
            return Err(cannot_cast());
        }
        let ctx = eval::EvalContext::new(&schema_cols, None);
        // `None` = a version no snapshot sees, still in the new type (NULL when it does not
        // convert), since a checkpoint writes every version by the column's type
        let mut new_values: alloc::vec::Vec<Option<Value<'static>>> =
            alloc::vec::Vec::with_capacity(table.row_count());
        let mut dead: alloc::vec::Vec<(usize, Value<'static>)> = alloc::vec::Vec::new();
        for (ri, row) in table.rows().iter().enumerate() {
            if !table.is_row_visible(ri, &scan_snapshot) {
                let old = row.values.get(col_pos).cloned().unwrap_or(Value::Null);
                if let Ok(v) = coerce_value(old, new_data_type, &column, col_pos) {
                    dead.push((ri, v));
                } else if schema_cols[col_pos].nullable {
                    dead.push((ri, Value::Null));
                } else {
                    return Err(cannot_cast());
                }
                new_values.push(None);
                continue;
            }
            let raw = match &using {
                Some(expr) => eval::eval_expr(expr, row, &ctx).map_err(EngineError::Eval)?,
                None => row.values.get(col_pos).cloned().unwrap_or(Value::Null),
            };
            // without USING the assignment cast (wider than INSERT's): anything converts to text
            let coerced = match coerce_value(raw.clone(), new_data_type, &column, col_pos) {
                Ok(v) => v,
                Err(_)
                    if using.is_none()
                        && matches!(
                            new_data_type,
                            DataType::Text | DataType::Varchar(_) | DataType::Char(_)
                        ) =>
                {
                    coerce_value(
                        Value::text(crate::eval::value_to_text(&raw)),
                        new_data_type,
                        &column,
                        col_pos,
                    )?
                }
                Err(e) => {
                    if using.is_none() {
                        return Err(cannot_cast());
                    }
                    return Err(e);
                }
            };
            let coerced = match (time_precision, elem_len) {
                _ if new_data_type == DataType::Interval => {
                    crate::eval::cast::interval::adjust_to(coerced, interval_fields, time_precision)
                }
                (Some(p), _) => crate::eval::cast::round_temporal_to_precision(coerced, p),
                (_, Some(n)) => crate::char_arrays::assign(new_data_type, n, &column, coerced)?,
                _ => coerced,
            };
            new_values.push(Some(coerced));
        }
        if let Some(t) = &target {
            let cat = self.active_catalog();
            let labels = t
                .user_enum_type
                .as_ref()
                .and_then(|e| cat.enum_types().get(e))
                .map(|d| &d.labels);
            let domain = t
                .user_domain_type
                .as_ref()
                .and_then(|d| cat.domain_types().get(d).map(|def| (d, def)));
            for v in new_values.iter().flatten() {
                if let (Some(labels), Value::Text(s)) = (labels, v)
                    && !labels.iter().any(|l| l == s)
                {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "invalid input value for enum {}: \"{s}\"",
                        spg_sql::namespace::display_key(&target_name)
                    )));
                }
                if let Some((name, def)) = domain {
                    crate::eval::apply_domain_constraints(v.clone(), def, name, cat)
                        .map_err(EngineError::Eval)?;
                }
            }
        }
        let table = self.active_catalog_mut().get_mut(tbl).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound { name: tbl.into() })
        })?;
        let key = table.schema().name.clone();
        let key_collations = |t: &spg_storage::Table| -> alloc::vec::Vec<Option<String>> {
            let idx = t.indices().iter();
            idx.map(|i| t.index_collation(i).map(String::from))
                .collect()
        };
        let collations_before = key_collations(table);
        let rewrites = using.is_some()
            || crate::rel_estimates::type_change_rewrites(
                table.schema().columns[col_pos].ty,
                new_data_type,
            );
        {
            let sc = &mut table.schema_mut().columns[col_pos];
            sc.ty = new_data_type;
            sc.time_precision = time_precision;
            sc.interval_fields = interval_fields;
            (sc.elem_len, sc.array_ndims) = (elem_len, Some(array_ndims));
            spg_storage::note_reg_type(new_data_type);
            sc.user_enum_type = target.as_ref().and_then(|c| c.user_enum_type.clone());
            sc.user_domain_type = target.as_ref().and_then(|c| c.user_domain_type.clone());
            sc.user_composite_type = target.as_ref().and_then(|c| c.user_composite_type.clone());
        }
        // the collation comes with the type; no clause resets it to the default
        {
            let sc = &mut table.schema_mut().columns[col_pos];
            match &collation {
                Some((cenum, _)) => {
                    let (name, oid) = bound.clone().unwrap_or_default();
                    (sc.collation_name, sc.collation_oid) = (Some(name), oid);
                    sc.collation = match cenum {
                        spg_sql::ast::Collation::Binary => spg_storage::Collation::Binary,
                        spg_sql::ast::Collation::CaseInsensitive => {
                            spg_storage::Collation::CaseInsensitive
                        }
                    };
                }
                None => {
                    (sc.collation_name, sc.collation_oid) = (target.as_ref())
                        .map_or((None, None), |c| {
                            (c.collation_name.clone(), c.collation_oid)
                        });
                    sc.collation = if mysql_dialect && is_collatable {
                        spg_storage::Collation::CaseInsensitive
                    } else {
                        spg_storage::Collation::Binary
                    };
                }
            }
        }
        let written = new_values
            .into_iter()
            .enumerate()
            .filter_map(|(i, v)| Some((i, v?)));
        for (i, v) in written.chain(dead) {
            let mut row_values = table
                .rows()
                .get(i)
                .expect("bounds-checked above")
                .values
                .clone();
            row_values[col_pos] = v;
            table.update_row(i, row_values)?;
        }
        // a key encoded under the old collation is not found by a probe under the new one
        let rekey = key_collations(table) != collations_before;
        if rekey {
            table.rebuild_indices_pub();
            crate::expr_index::refresh_named(self.active_catalog_mut(), &key)?;
        }
        // PostgreSQL writes the table out again and builds its indexes anew
        if rewrites {
            self.note_fresh_table(&key, false);
            self.measure_rebuilt(&key, None, false);
        }
        Ok(())
    }
}
