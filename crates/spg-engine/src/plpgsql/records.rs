//! A variable declared `record`: which row, if any, it holds.
//!
//! Its fields live as the locals `rec.<col>`. Beside them a marker local
//! says whether a row was ever bound, so `rec.f` can tell PostgreSQL's
//! two refusals apart: no row yet (55000), or a row without that column
//! (42703).

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::Value;

use crate::eval::EvalError;

fn record_key(name: &str) -> String {
    alloc::format!("\0record {}", name.to_ascii_lowercase())
}

/// Declare `name`: a `record` starts with no row. A variable of another
/// type leaves an outer record of the same name in place, since `r.f`
/// still names that record's field.
pub(crate) fn declare(locals: &mut BTreeMap<String, Value<'_>>, name: &str, ty: &str) {
    if ty.trim().eq_ignore_ascii_case("record") {
        clear(locals, name);
        locals.insert(record_key(name), Value::Bool(false));
    }
}

fn field_prefix(name: &str) -> String {
    alloc::format!("{}.", name.to_ascii_lowercase())
}

/// The locals holding record `name`: its marker and its fields, for a
/// block that declares `name` again to put back on exit.
pub(crate) fn keys(locals: &BTreeMap<String, Value<'_>>, name: &str) -> Vec<String> {
    let prefix = field_prefix(name);
    let fields = locals.keys().filter(|k| k.starts_with(&prefix)).cloned();
    core::iter::once(record_key(name)).chain(fields).collect()
}

/// Forget record `name`: its marker and its fields.
pub(crate) fn clear(locals: &mut BTreeMap<String, Value<'_>>, name: &str) {
    let prefix = field_prefix(name);
    locals.retain(|k, _| !k.starts_with(&prefix));
    locals.remove(&record_key(name));
}

/// A row was bound to `name`.
pub(crate) fn assigned(locals: &mut BTreeMap<String, Value<'_>>, name: &str) {
    if let Some(m) = locals.get_mut(&record_key(name)) {
        *m = Value::Bool(true);
    }
}

/// Bind one row to the loop or INTO variable `var`: `var` holds the first
/// cell (what a scalar variable means) and each column also lands as
/// `var.<col>`, so a record variable's fields resolve. Fields of the
/// previous row are dropped first. An empty `row` reads as all NULL.
pub(crate) fn bind_row(
    locals: &mut BTreeMap<String, Value<'static>>,
    var: &str,
    col_names: &[String],
    row: alloc::vec::Vec<Value<'static>>,
) -> Result<(), EvalError> {
    let prefix = field_prefix(var);
    locals.retain(|k, _| !k.starts_with(&prefix));
    let mut cells = row.into_iter();
    let first = cells.next();
    for (i, cname) in col_names.iter().enumerate() {
        let v = if i == 0 { first.clone() } else { cells.next() };
        let key = alloc::format!("{prefix}{}", cname.to_ascii_lowercase());
        locals.insert(key, v.unwrap_or(Value::Null));
    }
    crate::plpgsql::set_local(locals, var, first.unwrap_or(Value::Null))?;
    assigned(locals, var);
    Ok(())
}

/// Why `rec.field` cannot be read or assigned, when `rec` is a record.
pub(crate) fn field_error(
    locals: &BTreeMap<String, Value<'_>>,
    rec: &str,
    field: &str,
) -> Option<EvalError> {
    let bound = locals.get(&record_key(rec))?;
    let (rec, field) = (rec.to_ascii_lowercase(), field.to_ascii_lowercase());
    if locals.contains_key(&alloc::format!("{rec}.{field}")) {
        return None;
    }
    let detail = if matches!(bound, Value::Bool(true)) {
        alloc::format!("record \"{rec}\" has no field \"{field}\"")
    } else {
        alloc::format!(
            "record \"{rec}\" is not assigned yet\nDETAIL:  \
             The tuple structure of a not-yet-assigned record is indeterminate."
        )
    };
    Some(EvalError::TypeMismatch { detail })
}

/// The first `rec.field` in `e` that [`field_error`] refuses.
pub(crate) fn check_fields(
    e: &Expr,
    locals: &BTreeMap<String, Value<'_>>,
) -> Result<(), EvalError> {
    let mut found = None;
    crate::describe::walk_expr(e, &mut |node| {
        if let (None, Expr::Column(c)) = (&found, node)
            && let Some(q) = &c.qualifier
        {
            found = field_error(locals, q, &c.name);
        }
    });
    found.map_or(Ok(()), Err)
}
