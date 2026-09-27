//! A column's declared type: resolving a name the parser could not (an
//! enum, a domain, a composite type) and `ALTER COLUMN … TYPE`.

use alloc::string::String;

use spg_sql::ast::Expr;
use spg_storage::{ColumnSchema, DataType, StorageError, Value};

use crate::{Engine, EngineError, coerce_value, column_type_to_data_type, eval};

impl Engine {
    /// A column declared with a type the parser could not name — an enum,
    /// a domain, a composite type or no type at all — arrives as a text
    /// placeholder carrying the name. Every statement that declares a
    /// column's type resolves it here, so none can store the placeholder.
    pub(crate) fn resolve_declared_type(&self, col: &mut ColumnSchema) -> Result<(), EngineError> {
        let Some(name) = col.user_enum_type.take() else {
            return Ok(());
        };
        let cat = self.active_catalog();
        if cat.enum_types().contains_key(&name) {
            // 8.0.3 — a string default on an enum column is a constant
            // of the ENUM (PG 18.6: `'ok'::mood`). It was deparsed
            // before the column's type was known, as the text
            // placeholder's `'ok'::text`, and a dump restored that.
            if let Some(text) = &col.default_text
                && text.starts_with('\'')
                && let Some(literal) = text.strip_suffix("::text")
            {
                col.default_text = Some(alloc::format!("{literal}::{name}"));
            }
            col.user_enum_type = Some(name);
            return Ok(());
        }
        if let Some(dom) = cat.domain_types().get(&name) {
            let base_type = dom.base_type;
            let dom_default = dom.default.clone();
            col.ty = base_type;
            col.user_domain_type = Some(name);
            if !dom.nullable {
                col.nullable = false;
            }
            // v7.39 (round 259) — two DEFAULT problems on a domain
            // column, both because the column was typed Text (the
            // parser's placeholder for an unknown type name) while its
            // DEFAULT was being resolved, and only re-typed here:
            //   * a COLUMN-level default failed to coerce and the
            //     whole CREATE TABLE errored ("type mismatch") — a
            //     hard failure on valid SQL;
            //   * the DOMAIN's own default was never adopted, so an
            //     omitted column landed NULL where PG gives the
            //     domain default (probed: 42, and a column default
            //     of 7 overrides it).
            if let Some(d) = col.default.take() {
                col.default = Some(crate::conversions::coerce_value(
                    d, base_type, &col.name, 0,
                )?);
            } else if let Some(src) = dom_default {
                let expr = spg_sql::parser::parse_expression(&src).map_err(|e| {
                    EngineError::Storage(spg_storage::StorageError::Corrupt(alloc::format!(
                        "domain default {src:?} failed to re-parse: {e:?}"
                    )))
                })?;
                let empty: alloc::vec::Vec<spg_storage::ColumnSchema> = alloc::vec::Vec::new();
                let ctx = crate::eval::EvalContext::new(&empty, None);
                let row = spg_storage::Row {
                    values: alloc::vec::Vec::new(),
                };
                let v = crate::eval::eval_expr(&expr, &row, &ctx).map_err(EngineError::Eval)?;
                col.default = Some(crate::conversions::coerce_value(
                    v, base_type, &col.name, 0,
                )?);
            }
            return Ok(());
        }
        // v7.37.42-T2 ζ-B — composite type bound to a column.
        // Stored as JSONB at the storage tier (positional + named
        // field access via JSONB path operators is the canonical
        // PG-compatible surface until Value::Composite lands).
        // The composite identity stays in `catalog.composite_types`
        // for introspection / DROP TYPE / column-type-DDL
        // round-trip.
        if cat.composite_types().contains_key(&name) {
            // v7.39 (read01 round 56) — the on-disk form stays JSONB, but
            // the column now RECORDS which composite type it holds. The
            // engine rehydrates the stored JSON into a Value::Composite on
            // read, so field access / ROW comparison / ordering / the
            // canonical `(2,b)` text form all work — every one of those was
            // already implemented on Value::Composite; the column simply
            // never remembered its type.
            col.ty = spg_storage::DataType::Jsonb;
            col.user_composite_type = Some(name.clone());
            return Ok(());
        }
        // v7.38.19 — a PSEUDO-type is a different refusal. The name
        // exists; it just cannot hold a value, which PG reports as an
        // INVALID TABLE DEFINITION (42P16) naming the column rather
        // than an undefined type (42704) naming the type.
        if let Some(pseudo) = crate::conversions::pseudo_type(&name) {
            return Err(EngineError::Unsupported(alloc::format!(
                "column \"{}\" has pseudo-type {pseudo}",
                col.name
            )));
        }
        // v7.39 (read01 round 89) — PG's 42704 wording. The old
        // "column X: unknown column type Y (...)" carried SPG's own
        // vocabulary and fell to the generic error class; PG says
        // simply `type "Y" does not exist`.
        Err(EngineError::Unsupported(alloc::format!(
            "type \"{name}\" does not exist"
        )))
    }
    pub(crate) fn alter_column_type(
        &mut self,
        tbl: &str,
        column: String,
        (new_type, user_type): (spg_sql::ast::ColumnTypeName, Option<String>),
        using: Option<Expr>,
        collation: Option<(spg_sql::ast::Collation, alloc::string::String)>,
    ) -> Result<(), EngineError> {
        // v7.13.0 — mailrs round-5 G8. Re-evaluate each
        // row's column value (either through the USING
        // expression if supplied, or as a direct CAST of
        // the existing value) and re-coerce to the new
        // type. Indices on the column get rebuilt.
        //
        // 9.0.4 — but not while a view reads that column. The view's
        // body is stored as text and re-planned on use, so SPG changed
        // the type underneath it and said nothing; the view then
        // answered a different type than the one it was created with.
        // PostgreSQL refuses, and has no CASCADE for this one:
        //
        // ```text
        //   ERROR:  0A000: cannot alter type of a column used by a view or rule
        //   DETAIL:  rule _RETURN on view wv depends on column "v"
        // ```
        //
        // Before the borrow below, because the check reads the whole
        // catalog. Same reader set the DROP COLUMN refusal uses, so the
        // two cannot disagree about what "reads this column" means.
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
        // v7.38.18 (G2) — a collation PostgreSQL does not have is not a
        // collation, and PG 18.4 says so: `collation "x" for encoding
        // "UTF8" does not exist`. Round 670 chose warn-not-refuse under
        // the zero-customer-change ruling, when this build could perform
        // almost nothing and refusing would have failed working DDL.
        // That calculus has inverted: 880 names are performable now, so
        // the only ones refused here are the ones PG refuses too, and
        // refusing is what keeps a customer's DDL behaving the same.
        //
        // The dialect decides, because MySQL's names are not in PG's
        // catalogue and PG rejects them — measured on 18.4.
        if let Some((_, name)) = &collation
            && !crate::collate::is_known(name)
        {
            return Err(crate::collate::unknown_collation_error(
                name,
                self.sess().speaks_mysql,
            ));
        }
        // v7.38.18 — the warning that used to stand here said range
        // comparisons "still compare by bytes". That stopped being true
        // in this version: a declared collation reaches `<`, `BETWEEN`
        // and the index keys, verified against PG 18.4. A warning that
        // is false is worse than none, so only the unperformable case
        // keeps one.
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
        // v7.39 — under in-place MVCC the row store carries tombstoned
        // versions; their dead values must not join the rewrite (an
        // INT corpse under a TEXT conversion would abort the whole
        // ALTER). Snapshot BEFORE the &mut borrow.
        let scan_snapshot = self.current_snapshot();
        let table = self.active_catalog_mut().get_mut(tbl).ok_or_else(|| {
            EngineError::Storage(StorageError::TableNotFound { name: tbl.into() })
        })?;
        let col_pos = table
            .schema()
            .columns
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(&column))
            .ok_or_else(|| {
                EngineError::Unsupported(alloc::format!(
                    "column {column:?} of relation {:?} does not exist",
                    tbl
                ))
            })?;
        // v7.36 (cold-tier coverage) — ALTER COLUMN TYPE rewrites
        // every row's value to the new representation. Cold-tier
        // rows live in segments encoded against the OLD type and
        // can't be rewritten in-place from this path; doing the
        // ALTER anyway would leave the segments unreadable under
        // the new schema. Match PG / MariaDB's invariant of "never
        // half-apply a schema change" by raising explicitly.
        // v7.39 (round 456) — O(1) predicate first; see the DELETE path.
        if table.has_cold_rows_fast() && table.count_cold_locators() > 0 {
            return Err(EngineError::Unsupported(alloc::format!(
                "ALTER COLUMN TYPE on {tbl:?}: cold-tier rows exist for this table; \
                 cold-tier schema rewrite is a v7.37 candidate. Run COMPACT to bring \
                 the cold rows back to the hot tier and retry."
            )));
        }
        let schema_cols = table.schema().columns.clone();
        // No text value becomes an enum label without a cast saying so.
        if using.is_none()
            && let Some(e) = target.as_ref().and_then(|c| c.user_enum_type.as_ref())
            && schema_cols[col_pos].user_enum_type.as_ref() != Some(e)
        {
            return Err(cannot_cast());
        }
        let ctx = eval::EvalContext::new(&schema_cols, None);
        // `None` = a tombstoned version: left untouched entirely (its
        // slot is never rewritten, so the update_row type check on the
        // NEW schema never sees the old-type corpse).
        let mut new_values: alloc::vec::Vec<Option<Value<'static>>> =
            alloc::vec::Vec::with_capacity(table.row_count());
        for (ri, row) in table.rows().iter().enumerate() {
            if !table.is_row_visible(ri, &scan_snapshot) {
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
            // v7.39 — PG's ALTER TYPE without USING applies the
            // assignment cast, which is wider than INSERT's strict
            // coercion: any value casts to the text family through
            // its output function (INT -> TEXT rewrites the column),
            // while a narrowing like TEXT -> INT is refused with
            // PG's phrasing + HINT. A USING expression bypasses this
            // (its result must strictly coerce).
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
                        "invalid input value for enum {target_name}: \"{s}\""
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
        {
            let sc = &mut table.schema_mut().columns[col_pos];
            sc.ty = new_data_type;
            sc.user_enum_type = target.as_ref().and_then(|c| c.user_enum_type.clone());
            sc.user_domain_type = target.as_ref().and_then(|c| c.user_domain_type.clone());
            sc.user_composite_type = target.as_ref().and_then(|c| c.user_composite_type.clone());
        }
        // v7.39 (round 713) — the collation lands with the type, exactly
        // as CREATE TABLE lands it (the round-370/676 pair of fields).
        // An absent clause is a RESET, not a keep: PG re-derives the
        // collation from the new type, so `TYPE text` alone takes the
        // column back to the default — under the MySQL dialect that
        // default is the folding collation, everywhere else byte order.
        {
            let sc = &mut table.schema_mut().columns[col_pos];
            match &collation {
                Some((cenum, name)) => {
                    sc.collation_name = Some(name.clone());
                    sc.collation = match cenum {
                        spg_sql::ast::Collation::Binary => spg_storage::Collation::Binary,
                        spg_sql::ast::Collation::CaseInsensitive => {
                            spg_storage::Collation::CaseInsensitive
                        }
                    };
                }
                None => {
                    sc.collation_name = None;
                    sc.collation = if mysql_dialect && is_collatable {
                        spg_storage::Collation::CaseInsensitive
                    } else {
                        spg_storage::Collation::Binary
                    };
                }
            }
        }
        for (i, v) in new_values.into_iter().enumerate() {
            let Some(v) = v else { continue };
            let mut row_values = table
                .rows()
                .get(i)
                .expect("bounds-checked above")
                .values
                .clone();
            row_values[col_pos] = v;
            table.update_row(i, row_values)?;
        }
        Ok(())
    }
}
