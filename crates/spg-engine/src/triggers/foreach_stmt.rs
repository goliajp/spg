//! PL/pgSQL's FOREACH loop over an array.

use alloc::borrow::Cow;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, PlPgSqlStmt};
use spg_storage::{Row, ShapedArray, Value};

use super::{
    BodyCtx, BodyOutcome, DeferredEmbeddedStmt, TriggerError, eval_with_new_old_and_locals,
    execute_stmts, jump_is_mine,
};
use crate::eval::values::{array_2d_dims, array_elements, array_len};

/// What one FOREACH statement names: its variable, slice, array, body and
/// label.
pub(super) type ForEach<'s> = (&'s str, u32, &'s Expr, &'s [PlPgSqlStmt], Option<&'s str>);

/// Bind each element of the array, or each `slice`-dimensional slice of
/// it, to the variable in turn and run the body.
pub(super) fn execute_foreach(
    (var, slice, array, body, label): ForEach<'_>,
    (current_new, old_row, locals, ctx): (
        &mut Option<Row<'static>>,
        Option<&Row<'static>>,
        &mut BTreeMap<String, Value<'static>>,
        &BodyCtx<'_>,
    ),
    deferred: &mut Vec<DeferredEmbeddedStmt>,
) -> Result<BodyOutcome, TriggerError> {
    let fail = |sqlstate: &'static str, message: String| TriggerError::Sql {
        function: ctx.function.into(),
        sqlstate: Cow::Borrowed(sqlstate),
        message,
    };
    let (cols, table, params) = (ctx.columns, ctx.table_name, ctx.params);
    let (dts, into) = (ctx.default_text_search_config, ctx.select_into_resolver);
    let v = eval_with_new_old_and_locals(
        array,
        current_new.as_ref(),
        old_row,
        locals,
        cols,
        table,
        params,
        dts,
        into,
    )
    .map_err(|c| ctx.failed(c))?;
    if matches!(v, Value::Null) {
        return Err(fail("22004", "FOREACH expression must not be null".into()));
    }
    let dims = match &v {
        Value::Shaped(a) => a.dims.len(),
        _ if array_len(&v).is_some() => 1,
        _ if array_2d_dims(&v).is_some() => 2,
        _ => {
            let ty = crate::eval::strings::pg_typeof_name(&v);
            let msg = alloc::format!("FOREACH expression must yield an array, not type {ty}");
            return Err(fail("42804", msg));
        }
    };
    let slice = slice as usize;
    if slice > dims {
        let msg = alloc::format!("slice dimension ({slice}) is out of the valid range 0..{dims}");
        return Err(fail("2202E", msg));
    }
    let array_var = crate::plpgsql::types::declared(locals, var)
        .is_none_or(|t| t.trim_end().ends_with("[]") || t.starts_with('_'));
    if slice > 0 && !array_var {
        let msg = "FOREACH ... SLICE loop variable must be of an array type".into();
        return Err(fail("42804", msg));
    }
    let items = match (&v, slice) {
        (_, s) if s == dims => alloc::vec![v],
        (Value::Shaped(a), s) => shaped_items(a, s),
        (_, 0) if dims == 2 => array_elements(&v)
            .unwrap_or_default()
            .iter()
            .flat_map(|row| array_elements(row).unwrap_or_default())
            .collect(),
        _ => array_elements(&v).unwrap_or_default(),
    };
    let any = !items.is_empty();
    for item in items {
        if var.contains(',') {
            // a list of variables takes the element's fields in order
            let fields: Vec<Value<'static>> = match item {
                Value::Null => Vec::new(),
                Value::Composite(f) => f.into_iter().map(|(_, v)| v).collect(),
                // an array's row elements come as their record text
                Value::Text(t) if crate::eval::parse_record_text(&t).is_some() => {
                    let cells = crate::eval::parse_record_text(&t).unwrap_or_default();
                    cells
                        .into_iter()
                        .map(|c| c.map_or(Value::Null, Value::text))
                        .collect()
                }
                _ => {
                    let msg = "cannot assign non-composite value to a row variable".into();
                    return Err(fail("42804", msg));
                }
            };
            let mut fields = fields.into_iter();
            for target in var.split(',') {
                let v = fields.next().unwrap_or(Value::Null);
                crate::plpgsql::set_local(locals, target, v).map_err(|c| ctx.failed(c))?;
            }
        } else {
            crate::plpgsql::set_local(locals, var, item).map_err(|c| ctx.failed(c))?;
        }
        match execute_stmts(body, current_new, old_row, locals, ctx, deferred)? {
            BodyOutcome::FellThrough => {}
            BodyOutcome::Continue(t) if jump_is_mine(label, t.as_deref()) => {}
            BodyOutcome::Break(t) if jump_is_mine(label, t.as_deref()) => break,
            early => return Ok(early),
        }
    }
    super::diagnostics::set_found(locals, any);
    Ok(BodyOutcome::FellThrough)
}

fn shaped_items(a: &ShapedArray, slice: usize) -> Vec<Value<'static>> {
    if slice == 0 {
        return array_elements(&a.items).expect("shaped array has flat elements");
    }
    let len = array_len(&a.items).expect("shaped array has flat elements");
    if len == 0 {
        return Vec::new();
    }
    let trailing = &a.dims[a.dims.len() - slice..];
    let stride = trailing.iter().map(|&(_, n)| n as usize).product::<usize>();
    (0..len)
        .step_by(stride)
        .map(|start| {
            let items = crate::eval::array_slices::slice(&a.items, |_| (start, start + stride))
                .expect("shaped array has flat elements");
            Value::shaped(trailing.to_vec(), items)
        })
        .collect()
}
