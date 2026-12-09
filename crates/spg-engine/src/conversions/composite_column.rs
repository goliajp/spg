//! What a composite column, or an array of one, is given: a record fitted
//! to its type, or one already of the type as it is.

use spg_storage::{ColumnSchema, DataType, Value};

use crate::EngineError;
use crate::record_array::source::Source;

/// A value written into a composite column, relabelled by the declared
/// type's field names (a `ROW(…)` carries `f1`, `f2`) and each field coerced
/// to its type; a record text literal is parsed. Without it the stored JSON
/// had the wrong keys and read back as all NULL. Other columns: untouched.
/// `source` says what the value's expression is: a record of the column's
/// own row type is copied as it is, not fitted again, and so is each field
/// of a `ROW(…)` of the field's own row type.
pub(crate) fn normalize_composite_for_column(
    v: Value<'static>,
    col: &ColumnSchema,
    catalog: Option<&spg_storage::Catalog>,
    source: &Source,
) -> Result<Value<'static>, EngineError> {
    let Some(tname) = col.user_composite_type.as_deref() else {
        return Ok(v);
    };
    if matches!(v, Value::Null) {
        return Ok(v);
    }
    // no catalog in scope keeps the value, as the read side does
    let Some((cat, def)) =
        catalog.and_then(|c| Some((c, crate::plpgsql::row_types::composite_def(c, tname)?)))
    else {
        return Ok(v);
    };
    if col.ty == DataType::TextArray {
        // an array of a domain over the type is the domain's to check
        if col.user_domain_type.is_some() {
            return Ok(v);
        }
        let records = crate::record_array::assigned_of_type(v, &def, cat, source.is_columns(col));
        return records.map_err(EngineError::Eval);
    }
    // a Json value is already in storage form
    if matches!(v, Value::Json(_)) {
        return Ok(v);
    }
    let v = match (source, v) {
        (s, v) if s.is_columns(col) => crate::eval::read_stored_composite(v, &def, catalog),
        (Source::Anonymous, _) => Err(crate::eval::EvalError::TypeMismatch {
            detail: alloc::format!("cannot cast type record to {}", def.name),
        }),
        // each field of its own row type as it is, the others fitted
        (Source::Row(args), Value::Composite(fields)) if fields.len() == def.fields.len() => {
            let own = |i: usize| {
                let field = def.field_user_types.get(i).and_then(Option::as_ref);
                field.is_some() && args.get(i).and_then(Option::as_ref) == field
            };
            crate::eval::assign_fields(fields, &def, catalog, |i| !own(i))
        }
        (_, v) => crate::eval::apply_composite_cast_pub(v, &def, catalog),
    };
    v.map_err(EngineError::Eval)
}
