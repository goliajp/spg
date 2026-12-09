//! A value cast or assigned to a composite type, field by field: each is
//! coerced to its field's type and fitted to the modifier the field
//! declares, rounded, or cut to length where the cast is explicit. A
//! stored value read back is coerced but not fitted: PostgreSQL never
//! changes a stored value on read.

use spg_storage::Value;

use super::{EvalError, field_assign, field_typmod, parse_record_text, record_tz, user_types};
use crate::system_catalog::field_atttypmod;

/// How a value meets its fields' modifiers.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fit {
    /// An assignment: rounded, refused when too long.
    Assigned,
    /// An explicit cast: rounded, cut to length.
    Explicit,
    /// A stored value read back: as it is.
    Stored,
}

/// `v` cast to the row type `key`, which `written` names: a composite
/// type, or a table's or view's rows. A record of the type, as `expr`
/// answers it, is as it is; any other record or record's text is fitted
/// field by field. `Err` hands `v` back when `key` is neither.
pub(super) fn to_row_type(
    v: Value<'static>,
    expr: &spg_sql::ast::Expr,
    (written, key): (&str, &str),
    ctx: &super::EvalContext<'_>,
    cat: &spg_storage::Catalog,
) -> Result<Result<Value<'static>, EvalError>, Value<'static>> {
    use spg_sql::ast::Expr;
    let fit = || {
        let source = crate::record_array::source::row_type_of(expr, ctx.columns, cat);
        let of_type =
            source.is_some() && source == crate::record_array::source::named_row_type(cat, written);
        if of_type { Fit::Stored } else { Fit::Explicit }
    };
    // `'(1,x)'::<composite>` parses the record text form against the
    // type's fields and a ROW value is coerced field by field
    if let Some(comp) = cat.composite_types().get(key) {
        let written: alloc::vec::Vec<_> = match expr {
            Expr::FunctionCall { name, args, .. } if name.eq_ignore_ascii_case("row") => args
                .iter()
                .map(|a| crate::describe::describe_expr_type(a, &[]))
                .collect(),
            _ => alloc::vec::Vec::new(),
        };
        return Ok(apply_composite_cast_typed(
            v,
            comp,
            ctx.catalog,
            &written,
            fit(),
        ));
    }
    // every table names a row type: a row or a record's text casts to it field by field, a
    // scalar does not (`1::mytable` is PG's error) `public.t` is held under the bare key, and
    // names public's table even where a temporary one of that name is on the path
    let relation = if spg_sql::namespace::is_qualified(written) {
        use spg_sql::namespace::{bare_of, qualified_key, schema_of};
        let k = qualified_key(schema_of(written), bare_of(written));
        cat.get_written(&k, true).is_some() || cat.view(&k).is_some()
    } else {
        cat.get(key).is_some() || cat.view(key).is_some()
    };
    if !relation {
        return Err(v);
    }
    Ok(match v {
        Value::Null => Ok(Value::Null),
        Value::Composite(_) | Value::Text(_)
            if let Some(comp) = crate::plpgsql::row_types::row_type(cat, key) =>
        {
            apply_composite_cast_typed(v, &comp, ctx.catalog, &[], fit())
        }
        other => Err(EvalError::TypeMismatch {
            detail: alloc::format!(
                "cannot cast type {} to {key}",
                crate::eval::strings::pg_typeof_name(&other),
            ),
        }),
    })
}

/// `v` of type `ty` fitted to the modifier `typmod` as an assignment does.
pub(crate) fn fit_to_typmod(
    v: Value<'static>,
    ty: spg_storage::DataType,
    typmod: i32,
    name: &str,
) -> Result<Value<'static>, EvalError> {
    super::field_typmod::apply(v, ty, typmod, name, false)
}

/// v7.39 (round 263) — crate-visible wrapper so the write path can
/// relabel + coerce a value into a composite column's declared type.
pub(crate) fn apply_composite_cast_pub(
    v: Value<'static>,
    comp: &spg_storage::CompositeDef,
    cat: Option<&spg_storage::Catalog>,
) -> Result<Value<'static>, EvalError> {
    apply_composite_cast_in(v, comp, cat)
}

/// A stored record's value as its type's fields hold it, not fitted again.
pub(crate) fn read_stored_composite(
    v: Value<'static>,
    comp: &spg_storage::CompositeDef,
    cat: Option<&spg_storage::Catalog>,
) -> Result<Value<'static>, EvalError> {
    apply_composite_cast_typed(v, comp, cat, &[], Fit::Stored)
}

/// A record of the type with the fields `assigned` says assigned: those
/// are fitted to their modifiers, the others kept as they are.
pub(crate) fn assign_fields(
    fields: alloc::vec::Vec<(alloc::string::String, Value<'static>)>,
    comp: &spg_storage::CompositeDef,
    cat: Option<&spg_storage::Catalog>,
    assigned: impl Fn(usize) -> bool,
) -> Result<Value<'static>, EvalError> {
    let fit_of = |i| {
        if assigned(i) {
            Fit::Assigned
        } else {
            Fit::Stored
        }
    };
    cast_fields(fields, comp, cat, &[], fit_of)
}

/// v7.39 (round 264) — resolve one field's value, recursing when the field is itself a COMPOSITE.
/// Without this a nested field kept the inner record's TEXT rendering, so `(x).inner.street`
/// errored and `row_to_json` nested a string rather than an object.
fn coerce_composite_field(
    val: Value<'static>,
    fname: &str,
    (fty, typmod): (spg_storage::DataType, i32),
    user_ty: Option<&str>,
    cat: Option<&spg_storage::Catalog>,
    fit: Fit,
) -> Result<Value<'static>, EvalError> {
    if matches!(val, Value::Null) {
        return Ok(val);
    }
    if let Some(tn) = user_ty
        && let Some(inner) = cat.and_then(|c| crate::plpgsql::row_types::composite_def(c, tn))
    {
        return apply_composite_cast_typed(val, &inner, cat, &[], fit);
    }
    let val = field_assign::into_string_field(record_tz::untag(val), fty);
    let val = if fit == Fit::Explicit {
        field_typmod::cut(val, fty)
    } else {
        val
    };
    let v = crate::conversions::coerce_value(val, fty, fname, 0).map_err(|e| {
        EvalError::TypeMismatch {
            detail: alloc::format!("{e}"),
        }
    })?;
    // A field of an enum or a domain holds what a value of that type may.
    let checked = match (user_ty, cat) {
        (Some(tn), Some(c)) => {
            if let Some(en) = c.enum_types().get(tn) {
                user_types::apply_enum_cast(v, en, tn)
            } else if let Some(dom) = c.domain_types().get(tn) {
                user_types::apply_domain_constraints(
                    v,
                    dom,
                    &spg_sql::namespace::display_key(tn),
                    c,
                )
            } else {
                Ok(v)
            }
        }
        _ => Ok(v),
    };
    let fitted = match fit {
        Fit::Stored => checked,
        _ => checked.and_then(|v| field_typmod::apply(v, fty, typmod, fname, fit == Fit::Explicit)),
    };
    fitted.map(|v| record_tz::tag(v, fty))
}

fn apply_composite_cast(
    v: Value<'static>,
    comp: &spg_storage::CompositeDef,
) -> Result<Value<'static>, EvalError> {
    apply_composite_cast_in(v, comp, None)
}

pub(super) fn apply_composite_cast_in(
    v: Value<'static>,
    comp: &spg_storage::CompositeDef,
    cat: Option<&spg_storage::Catalog>,
) -> Result<Value<'static>, EvalError> {
    apply_composite_cast_typed(v, comp, cat, &[], Fit::Assigned)
}

/// `written` holds the type each field was written with, where it is
/// known: a value alone cannot tell timestamptz from timestamp.
pub(super) fn apply_composite_cast_typed(
    v: Value<'static>,
    comp: &spg_storage::CompositeDef,
    cat: Option<&spg_storage::Catalog>,
    written: &[Option<spg_storage::DataType>],
    fit: Fit,
) -> Result<Value<'static>, EvalError> {
    match v {
        Value::Null => Ok(Value::Null),
        Value::Composite(fields) => cast_fields(fields, comp, cat, written, |_| fit),
        Value::Text(s) => {
            let raw = parse_record_text(s.as_ref()).ok_or_else(|| EvalError::TypeMismatch {
                detail: alloc::format!("malformed record literal: \"{s}\""),
            })?;
            if raw.len() != comp.fields.len() {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!("malformed record literal: \"{s}\""),
                });
            }
            let mut out: alloc::vec::Vec<(alloc::string::String, Value<'static>)> =
                alloc::vec::Vec::with_capacity(raw.len());
            for (i, ((fname, fty), field_text)) in comp.fields.iter().zip(raw).enumerate() {
                let ut = comp.field_user_types.get(i).and_then(Option::as_deref);
                let val = match field_text {
                    None => Value::Null,
                    Some(t) => {
                        let field = (*fty, field_atttypmod(comp, i));
                        // record text is read as an assignment, never cut
                        let fit = if fit == Fit::Stored {
                            fit
                        } else {
                            Fit::Assigned
                        };
                        coerce_composite_field(Value::text(t), fname, field, ut, cat, fit)?
                    }
                };
                out.push((fname.clone(), val));
            }
            Ok(Value::Composite(out))
        }
        other => Err(EvalError::TypeMismatch {
            detail: alloc::format!(
                "cannot cast {} to composite type \"{}\"",
                crate::conversions::pg_type_name_for_error_opt(other.data_type()),
                comp.name
            ),
        }),
    }
}

/// `fields` coerced to `comp`'s, field `i` fitted as `fit_of(i)` says.
fn cast_fields(
    fields: alloc::vec::Vec<(alloc::string::String, Value<'static>)>,
    comp: &spg_storage::CompositeDef,
    cat: Option<&spg_storage::Catalog>,
    written: &[Option<spg_storage::DataType>],
    fit_of: impl Fn(usize) -> Fit,
) -> Result<Value<'static>, EvalError> {
    let refused = |detail: alloc::string::String| EvalError::TypeMismatch {
        detail: alloc::format!(
            "cannot cast type record to {}\nDETAIL:  {detail}",
            comp.name
        ),
    };
    // field by field, a count that does not match refused after the fields both have
    let many = ["few", "many"][usize::from(fields.len() > comp.fields.len())];
    let mismatch = (fields.len() != comp.fields.len()).then_some(many);
    // each field is coerced, so a value its field cannot hold is refused
    let mut out: alloc::vec::Vec<(alloc::string::String, Value<'static>)> =
        alloc::vec::Vec::with_capacity(comp.fields.len());
    for (i, ((name, fty), (_, val))) in comp.fields.iter().zip(fields).enumerate() {
        let ut = comp.field_user_types.get(i).and_then(Option::as_deref);
        let from = match written.get(i).copied().flatten() {
            Some(t) => crate::conversions::pg_type_name_for_error(t),
            None => alloc::string::String::from(crate::eval::strings::pg_typeof_name(&val)),
        };
        let field = (*fty, field_atttypmod(comp, i));
        let coerced = match coerce_composite_field(val, name, field, ut, cat, fit_of(i)) {
            Err(EvalError::TypeMismatch { detail })
                if detail.contains("type mismatch in column") =>
            {
                return Err(refused(alloc::format!(
                    "Cannot cast type {} to {} in column {}.",
                    from,
                    crate::conversions::pg_type_name_for_error(*fty),
                    i + 1
                )));
            }
            r => r?,
        };
        out.push((name.clone(), coerced));
    }
    if let Some(many) = mismatch {
        return Err(refused(alloc::format!("Input has too {many} columns.")));
    }
    Ok(Value::Composite(out))
}
