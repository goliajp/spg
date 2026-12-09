//! `json_populate_record(base, json)` as a scalar: a record of the row
//! type its first argument names, each field the json sets read by the
//! field's type and fitted to its modifier, the others kept from `base`.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::{Row, Value};

use super::{EvalContext, EvalError, eval_expr};

/// The record; `None` when the first argument does not name a row type,
/// which leaves the ordinary dispatch to answer.
pub(super) fn as_composite(
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Option<Value<'static>>, EvalError> {
    // the type a cast names, or a FROM item's whole row's relation
    let type_name = match args.first() {
        Some(Expr::Cast {
            target: spg_sql::ast::CastTarget::Named(n),
            ..
        }) => n.clone(),
        Some(Expr::Column(c)) => match crate::row_typeof::whole_row(c, ctx) {
            Some(written) => spg_sql::namespace::key_from_text(&written),
            None => return Ok(None),
        },
        _ => return Ok(None),
    };
    let Some(cat) = ctx.catalog else {
        return Ok(None);
    };
    let fields: Vec<(String, spg_storage::DataType)> = if let Some(t) = cat.get(&type_name) {
        (t.schema().columns.iter())
            .map(|c| (c.name.clone(), c.ty))
            .collect()
    } else if let Some(c) = cat.composite_types().get(&type_name) {
        c.fields.clone()
    } else {
        return Ok(None);
    };
    let base = eval_expr(&args[0], row, ctx)?;
    let doc = eval_expr(&args[1], row, ctx)?;
    if matches!(doc, Value::Null) {
        return Ok(Some(base));
    }
    let base_fields = match &base {
        Value::Composite(f) => f.clone(),
        _ => Vec::new(),
    };
    let mut out: Vec<(String, Value<'static>)> = Vec::with_capacity(fields.len());
    let mut set = Vec::with_capacity(fields.len());
    for (i, (fname, ty)) in fields.iter().enumerate() {
        let v = match crate::json_populate::field(&doc, fname, *ty)? {
            Some(v) => {
                set.push(i);
                v
            }
            None => base_fields.get(i).map_or(Value::Null, |(_, v)| v.clone()),
        };
        out.push((fname.clone(), super::record_tz::tag(v, *ty)));
    }
    let Some(def) = crate::plpgsql::row_types::composite_def(cat, &type_name) else {
        return Ok(Some(Value::Composite(out)));
    };
    super::composite_cast::assign_fields(out, &def, Some(cat), |i| set.contains(&i)).map(Some)
}
