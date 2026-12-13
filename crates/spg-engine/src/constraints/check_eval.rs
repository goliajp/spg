//! Evaluate saved CHECK expressions against rows before they are written.

use alloc::string::String;

use spg_sql::ast::Expr;
use spg_storage::StorageError;

use crate::reg_names::domain_check_error;
use crate::{EngineError, eval};

use super::{format_failing_row, parse_check_cached, shown_relname};

pub(crate) fn enforce_check_constraints(
    engine: &crate::Engine,
    table_name: &str,
    rows: &[alloc::vec::Vec<spg_storage::Value<'static>>],
    // the writing session, whose settings a CHECK may read
    sess: Option<&crate::eval::DmlSession>,
) -> Result<(), EngineError> {
    let catalog = engine.active_catalog();
    let table = catalog.get_by_key(table_name).ok_or_else(|| {
        EngineError::Storage(StorageError::TableNotFound {
            name: table_name.into(),
        })
    })?;
    let schema = table.schema();
    // domain CHECKs, each with its constraint name, run beside the table's
    let mut domain_checks_per_col: alloc::vec::Vec<(
        usize,
        String,
        alloc::vec::Vec<(String, alloc::rc::Rc<Expr>)>,
    )> = alloc::vec::Vec::new();
    for (idx, col) in schema.columns.iter().enumerate() {
        let Some(dname) = &col.user_domain_type else {
            continue;
        };
        // an array of the domain checks each element as it is assigned
        let Some(dom) = catalog
            .domain_types()
            .get(dname)
            .filter(|d| d.base_type == col.ty)
        else {
            continue;
        };
        // each CHECK with its name, which the violation reports
        let mut parsed_for_col: alloc::vec::Vec<(alloc::string::String, alloc::rc::Rc<Expr>)> =
            alloc::vec::Vec::with_capacity(dom.checks.len());
        for chk in &dom.checks {
            let src = &chk.expr;
            let expr = parse_check_cached(src).map_err(|e| {
                EngineError::Unsupported(alloc::format!(
                    "DOMAIN {dname:?} CHECK ({src:?}) on column {:?}: re-parse failed: {e:?}",
                    col.name
                ))
            })?;
            parsed_for_col.push((chk.name.clone(), expr));
        }
        if !parsed_for_col.is_empty() {
            domain_checks_per_col.push((idx, dname.clone(), parsed_for_col));
        }
    }
    // a domain over an enum takes only its labels (array elements were checked as assigned)
    let domain_enums: alloc::vec::Vec<(usize, &str, &spg_storage::EnumDef)> = schema
        .columns
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let d = c.user_domain_type.as_deref()?;
            catalog
                .domain_types()
                .get(d)
                .filter(|dom| dom.base_type == c.ty)?;
            let e = catalog.domain_enum_base(d)?;
            Some((i, e, catalog.enum_types().get(e)?))
        })
        .collect();
    if schema.checks.is_empty() && domain_checks_per_col.is_empty() && domain_enums.is_empty() {
        return crate::dml::merge_hierarchy::refuse_misplaced(engine, table_name, rows);
    }
    let ctx = eval::EvalContext::new(&schema.columns, None).with_catalog(catalog);
    let mut ctx = ctx.with_engine_session(engine);
    if let Some(s) = sess {
        ctx = ctx.with_session(s);
    }
    let mut parsed: alloc::vec::Vec<(usize, alloc::rc::Rc<Expr>)> = alloc::vec::Vec::new();
    for (i, src) in schema.checks.iter().enumerate() {
        let expr = parse_check_cached(&src.expr).map_err(|e| {
            let pred = &src.expr;
            EngineError::Unsupported(alloc::format!(
                "CHECK constraint #{i} on {table_name:?} ({pred:?}) failed to re-parse: {e:?}"
            ))
        })?;
        parsed.push((i, expr));
    }
    for (batch_idx, row_values) in rows.iter().enumerate() {
        let tmp_row = spg_storage::Row::new(row_values.clone());
        for (i, expr) in &parsed {
            let v = eval::eval_expr(expr, &tmp_row, &ctx).map_err(|error| {
                if !engine.in_mysql_dialect()
                    && matches!(error, eval::EvalError::TypeMismatch { .. })
                {
                    return EngineError::Unlocated {
                        inner: alloc::boxed::Box::new(EngineError::Eval(error)),
                    };
                }
                EngineError::Eval(error)
            })?;
            // PG: NULL passes (CHECK rejects on definite-false only).
            if matches!(v, spg_storage::Value::Bool(false)) {
                let names =
                    crate::system_catalog::pg_check_connames(table, table_name, &schema.checks);
                let conname = names
                    .get(*i)
                    .cloned()
                    .unwrap_or_else(|| alloc::format!("{table_name}_check"));
                let failing = format_failing_row(row_values);
                return Err(EngineError::Unsupported(alloc::format!(
                    "new row for relation \"{rel}\" violates check constraint \
                     \"{conname}\" DETAIL: Failing row contains ({failing}).",
                    rel = shown_relname(table_name)
                )));
            }
        }
        for (i, name, def) in &domain_enums {
            if let Some(v) = row_values.get(*i) {
                eval::apply_enum_cast(v.clone(), def, name).map_err(EngineError::Eval)?;
            }
        }
        // domain CHECKs read the cell as a one-column row named `value`
        for (col_idx, dname, checks) in &domain_checks_per_col {
            let cell = row_values
                .get(*col_idx)
                .cloned()
                .unwrap_or(spg_storage::Value::Null);
            let mut value = spg_storage::ColumnSchema::new(
                "value",
                schema.columns[*col_idx].ty,
                schema.columns[*col_idx].nullable,
            );
            value.user_composite_type = schema.columns[*col_idx].user_composite_type.clone();
            let synth_cols = alloc::vec![value];
            // the catalog reads a row type's cell back from its stored form,
            // and has the functions the constraint calls
            let mut synth_ctx = eval::EvalContext::new(&synth_cols, None).with_catalog(catalog);
            if let Some(s) = sess {
                synth_ctx = synth_ctx.with_session(s);
            }
            let synth_row = spg_storage::Row {
                values: alloc::vec![cell],
            };
            for (ci, (cname, expr)) in checks.iter().enumerate() {
                let v = eval::eval_expr(expr, &synth_row, &synth_ctx).map_err(EngineError::Eval)?;
                if matches!(v, spg_storage::Value::Bool(false)) {
                    return Err(EngineError::Unsupported(domain_check_error(
                        catalog, dname, cname,
                    )));
                }
            }
        }
    }
    crate::dml::merge_hierarchy::refuse_misplaced(engine, table_name, rows) // after CHECKs, as PG does
}
