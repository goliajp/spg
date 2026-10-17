//! hstore's record functions: `hstore(record)`, and `populate_record(base,
//! h)`, which `base #= h` also spells. A record's field types come from
//! the type it is cast to or the table it is the row of, which only the
//! expression carries; the values alone lose them where a field is NULL.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, Literal};
use spg_storage::{DataType, Row, Value};

use super::{EvalContext, EvalError, eval_expr};

/// The call when it is one of these over a record; `None` leaves it to the
/// ordinary dispatch.
pub(crate) fn call(
    name: &str,
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Option<Value<'static>>, EvalError> {
    let populate = name.eq_ignore_ascii_case("populate_record");
    if !(populate || name.eq_ignore_ascii_case("hstore")) {
        return Ok(None);
    }
    match (populate, args) {
        (true, [base, h]) => {
            let (bv, hv) = (eval_expr(base, row, ctx)?, eval_expr(h, row, ctx)?);
            populate_record(base, bv, hv, ctx)
        }
        (false, [rec]) => {
            let v = eval_expr(rec, row, ctx)?;
            let Some(fields) = fields_of(rec, &v, ctx) else {
                return Ok(None);
            };
            let cells = match &v {
                Value::Composite(f) => f.iter().map(|(_, v)| text_of(v)).collect(),
                _ => alloc::vec![None; fields.len()],
            };
            let pairs = fields.into_iter().map(|(n, _)| n).zip(cells).collect();
            Ok(Some(super::hstore_ops::made(pairs)))
        }
        _ => Ok(None),
    }
}

/// `base` with the fields `h` names replaced, each read as its field's
/// type; `None` when `base` is not a record or `h` not an hstore.
pub(crate) fn populate_record(
    base: &Expr,
    bv: Value<'static>,
    hv: Value<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Option<Value<'static>>, EvalError> {
    let pairs = match hv {
        Value::Hstore(p) => p,
        Value::Null => return Ok(Some(bv)),
        _ => return Ok(None),
    };
    let Some(fields) = fields_of(base, &bv, ctx) else {
        return Ok(None);
    };
    let old = match bv {
        Value::Composite(f) => f.into_iter().map(|(_, v)| v).collect(),
        _ => Vec::new(),
    };
    let mut out = Vec::with_capacity(fields.len());
    for (i, (name, ty)) in fields.into_iter().enumerate() {
        let v = match pairs.iter().find(|(k, _)| *k == name) {
            Some((_, None)) => Value::Null,
            Some((_, Some(s))) => read_as(s, ty, ctx)?,
            None => old.get(i).cloned().unwrap_or(Value::Null),
        };
        out.push((name, v));
    }
    Ok(Some(Value::Composite(out)))
}

/// The record's fields and their types: from the type a cast names, the
/// table a whole-row reference names, or else the values themselves.
fn fields_of(e: &Expr, v: &Value, ctx: &EvalContext<'_>) -> Option<Vec<(String, DataType)>> {
    let named = match e {
        Expr::Cast {
            target: CastTarget::Named(n),
            ..
        } => Some(n.as_str()),
        Expr::Column(c) if c.qualifier.is_none() => Some(c.name.as_str()),
        _ => None,
    };
    if let (Some(n), Some(cat)) = (named, ctx.catalog) {
        if let Some(t) = cat.get(n) {
            return Some(
                t.schema()
                    .columns
                    .iter()
                    .map(|c| (c.name.clone(), c.ty))
                    .collect(),
            );
        }
        if let Some(c) = cat.composite_types().get(n) {
            return Some(c.fields.clone());
        }
    }
    let Value::Composite(f) = v else {
        return None;
    };
    // a NULL field of a row the FROM names (`FROM t AS x`) is typed by its column
    let qualifier = named.map(|q| alloc::format!("{q}."));
    let column_type = |n: &str| {
        let named_n = |c: &&spg_storage::ColumnSchema| {
            c.name == n
                || qualifier
                    .as_ref()
                    .is_some_and(|q| c.name.strip_prefix(q.as_str()) == Some(n))
        };
        ctx.columns.iter().find(named_n).map(|c| c.ty)
    };
    let typed = |(n, v): &(String, Value)| {
        let ty = v.data_type().or_else(|| column_type(n));
        (n.clone(), ty.unwrap_or(DataType::Text))
    };
    Some(f.iter().map(typed).collect())
}

fn text_of(v: &Value) -> Option<String> {
    (!v.is_null()).then(|| super::strings::value_to_format_text(v))
}

/// `s` read by `ty`'s input, its errors in PostgreSQL's words.
fn read_as(s: &str, ty: DataType, ctx: &EvalContext<'_>) -> Result<Value<'static>, EvalError> {
    let cast = Expr::Cast {
        expr: alloc::boxed::Box::new(Expr::Literal(Literal::String(String::from(s)))),
        target: CastTarget::Named(crate::conversions::pg_type_name_for_error(ty)),
    };
    eval_expr(&cast, &Row::new(Vec::new()), ctx)
}
