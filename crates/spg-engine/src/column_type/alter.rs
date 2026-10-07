//! `ALTER COLUMN … TYPE`.

use super::*;

impl Engine {
    pub(crate) fn alter_column_type(
        &mut self,
        tbl: &str,
        column: String,
        (new_type, user_type, time_precision): (
            spg_sql::ast::ColumnTypeName,
            Option<String>,
            Option<u8>,
        ),
        using: Option<Expr>,
        collation: Option<(spg_sql::ast::Collation, alloc::string::String)>,
    ) -> Result<(), EngineError> {
        // Each row's value goes through USING (or a cast of itself) to the
        // new type. Not while a view reads the column, as PostgreSQL refuses;
        // the readers are the ones DROP COLUMN's refusal uses.
        {
            let readers = self.views_reading_column(tbl, &column);
            if let Some(v) = readers.first() {
                return Err(EngineError::Unsupported(alloc::format!(
                    "cannot alter type of a column used by a view or rule\n\
                     DETAIL:  rule _RETURN on view {v} depends on column \"{column}\""
                )));
            }
        }
        // An enum, domain or composite target resolves as a declared
        // column's type does; `target` then carries what the column records.
        let target = match user_type {
            Some(name) => {
                let mut c = ColumnSchema::new(column.clone(), DataType::Text, true);
                c.user_enum_type = Some(name);
                self.resolve_declared_type(&mut c)?;
                Some(c)
            }
            None => None,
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
                .unwrap_or_default(),
            None => String::from(
                crate::eval::pg_typeof_name_for_datatype(new_data_type).unwrap_or("unknown"),
            ),
        };
        let mysql = self.sess().speaks_mysql;
        let cannot_cast = || {
            EngineError::Unsupported(alloc::format!(
                "column \"{column}\" cannot be cast automatically to type {target_name}\n\
                 HINT:  You might need to specify \"USING {column}::{target_name}\"."
            ))
        };
        // v7.39 (round 713) — `TYPE <ty> COLLATE <name>`. PG refuses a
        // collation on a non-collatable type; on a collatable one it
        // re-collates, and NO clause resets to the type default (both
        // measured round 713). The clause parsed here all along and was
        // dropped — the statement succeeded, the ordering never changed.
        let is_collatable = matches!(
            new_data_type,
            DataType::Text | DataType::Varchar(_) | DataType::Char(_)
        );
        if collation.is_some() && !is_collatable {
            let spelled = crate::conversions::regtype_oid_to_name(
                crate::system_catalog::pg_type_oid(new_data_type),
            )
            .unwrap_or("this type");
            return Err(EngineError::Unsupported(alloc::format!(
                "collations are not supported by type {spelled}"
            )));
        }
        // a collation PostgreSQL does not have is refused, by the dialect's
        // own catalogue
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
        // The table is written out again, as PostgreSQL does: versions no
        // transaction can still see are dropped, and the ones left that the
        // statement does not see are converted below.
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
        // cold-tier rows are encoded by the old type and cannot be rewritten
        // here; refuse rather than half-apply the change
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
        // No text value becomes an enum label without a cast saying so.
        if using.is_none()
            && let Some(e) = target.as_ref().and_then(|c| c.user_enum_type.as_ref())
            && schema_cols[col_pos].user_enum_type.as_ref() != Some(e)
        {
            return Err(cannot_cast());
        }
        let ctx = eval::EvalContext::new(&schema_cols, None);
        // `None` = a version no snapshot sees, whose value still takes the
        // new type (NULL when it does not convert), since a checkpoint
        // writes every version by the column's type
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
                Some(expr) => eval::eval_expr(expr, row, &ctx).map_err(|e| {
                    EngineError::Unsupported(alloc::format!(
                        "ALTER COLUMN TYPE: USING expression failed: {e:?}"
                    ))
                })?,
                None => row.values.get(col_pos).cloned().unwrap_or(Value::Null),
            };
            // without USING the assignment cast applies, wider than INSERT's:
            // anything converts to the text family through its output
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
            let coerced = match time_precision {
                Some(p) => crate::eval::cast::round_temporal_to_precision(coerced, p, false),
                None => coerced,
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
        let rewrites = using.is_some()
            || crate::rel_estimates::type_change_rewrites(
                table.schema().columns[col_pos].ty,
                new_data_type,
            );
        {
            let sc = &mut table.schema_mut().columns[col_pos];
            sc.ty = new_data_type;
            sc.time_precision = time_precision;
            spg_storage::note_reg_type(new_data_type);
            sc.user_enum_type = target.as_ref().and_then(|c| c.user_enum_type.clone());
            sc.user_domain_type = target.as_ref().and_then(|c| c.user_domain_type.clone());
            sc.user_composite_type = target.as_ref().and_then(|c| c.user_composite_type.clone());
        }
        // the collation comes with the type, an absent clause resetting it
        // to the new type's default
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
                    (sc.collation_name, sc.collation_oid) = (None, None);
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
        // PostgreSQL writes the table out again and builds its indexes anew
        if rewrites {
            self.measure_rebuilt(&key, None, false);
        }
        Ok(())
    }
}
