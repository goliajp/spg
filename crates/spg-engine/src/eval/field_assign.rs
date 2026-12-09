//! Fields of a composite column: `__field_assign(base, 'field', value)`,
//! which `UPDATE … SET c.f = v` is written as, gives `base` with one field
//! replaced; an element of a composite array column reads as a record.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal};
use spg_storage::{DataType, Row, Value};

use super::{EvalContext, EvalError, eval_expr};

/// `text`, an element `base` (`arr[i]`) took from an array column of a
/// composite type, as a record of that type; `None` for any other base.
pub(super) fn element_record(
    base: &Expr,
    text: &str,
    ctx: &EvalContext<'_>,
) -> Result<Option<Value<'static>>, EvalError> {
    let Expr::ArraySubscript { target, .. } = base else {
        return Ok(None);
    };
    let Expr::Column(c) = target.as_ref() else {
        return Ok(None);
    };
    let key = ctx
        .columns
        .iter()
        .find(|col| col.name == c.name && col.ty == DataType::TextArray)
        .and_then(|col| col.user_composite_type.as_deref());
    let (Some(key), Some(cat)) = (key, ctx.catalog) else {
        return Ok(None);
    };
    let Some(def) = crate::plpgsql::row_types::composite_def(cat, key) else {
        return Ok(None);
    };
    // an element of a stored array is read as stored
    super::read_stored_composite(Value::text(String::from(text)), &def, Some(cat)).map(Some)
}

pub(super) fn eval(
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let mismatch = |detail: String| EvalError::TypeMismatch { detail };
    let [base, Expr::Literal(Literal::String(field)), value] = args else {
        return Err(mismatch(String::from("malformed field assignment")));
    };
    let mut root = base;
    while let Expr::FunctionCall { name, args, .. } = root
        && name == "__field_assign"
        && let Some(first) = args.first()
    {
        root = first;
    }
    // an INSERT's first field starts from `NULL::<type>`, an UPDATE's from
    // the column, or from an element of a composite array column (`d[i]`)
    let (c, cast, element) = match root {
        Expr::Column(c) => (c.name.as_str(), None, false),
        Expr::ArraySubscript { target, .. } if let Expr::Column(c) = target.as_ref() => {
            (c.name.as_str(), None, true)
        }
        Expr::Cast {
            target: spg_sql::ast::CastTarget::Named(k),
            ..
        } => ("", Some(k.as_str()), false),
        _ => return Err(mismatch(String::from("malformed field assignment"))),
    };
    let col = ctx.columns.iter().find(|col| col.name == c);
    let key = cast.or_else(|| {
        col.filter(|col| (col.ty == DataType::TextArray) == element)
            .and_then(|col| col.user_composite_type.as_deref())
    });
    let cat = ctx.catalog;
    let def = key
        .zip(cat)
        .and_then(|(k, cat)| crate::plpgsql::row_types::composite_def(cat, k));
    let (Some(key), Some(def), Some(cat)) = (key, def, cat) else {
        let ty = col
            .and_then(|col| super::pg_typeof_name_for_datatype(col.ty))
            .unwrap_or("unknown");
        return Err(mismatch(alloc::format!(
            "cannot assign to field \"{field}\" of column \"{c}\" because its type {ty} is not a composite type"
        )));
    };
    let Some(at) = def.fields.iter().position(|(f, _)| f == field) else {
        return Err(mismatch(alloc::format!(
            "cannot assign to field \"{field}\" of column \"{c}\" because there is no such column in data type {}",
            spg_sql::namespace::display_key(key)
        )));
    };
    let current = eval_expr(base, row, ctx)?;
    let current = match (&current, element && core::ptr::eq(base, root)) {
        (Value::Text(t), true) => element_record(root, t, ctx)?.unwrap_or(current),
        _ => current,
    };
    let current = super::resolve::json_to_composite(&current, key, ctx).unwrap_or(current);
    let mut fields: Vec<(String, Value<'static>)> = match current {
        Value::Composite(f) if f.len() == def.fields.len() => f,
        _ => def
            .fields
            .iter()
            .map(|(n, _)| (n.clone(), Value::Null))
            .collect(),
    };
    fields[at].1 = eval_expr(value, row, ctx)?;
    super::composite_cast::assign_fields(fields, &def, Some(cat), |i| i == at)
}

/// A value for a string field of a record: every type converts to a string by its text form, as
/// an explicit cast does.
pub(super) fn into_string_field(val: Value<'static>, fty: DataType) -> Value<'static> {
    match val {
        v if matches!(fty, DataType::Text | DataType::Varchar(_))
            && !matches!(v, Value::Text(_) | Value::Composite(_)) =>
        {
            Value::text(super::values::value_to_text(&v))
        }
        v => v,
    }
}
