//! A variable declared `record` or a composite type: which row, if any, it
//! holds.
//!
//! Its fields live as the locals `rec.<col>`. Beside them a marker local
//! says whether a row was ever bound, so `rec.f` can tell PostgreSQL's
//! two refusals apart: no row yet (55000), or a row without that column
//! (42703). A variable of a composite type also holds its whole value,
//! NULL or the row of its fields, kept in step with them.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::Value;

use crate::eval::EvalError;

fn record_key(name: &str) -> String {
    alloc::format!("\0record {}", name.to_ascii_lowercase())
}

fn row_key(name: &str) -> String {
    alloc::format!("\0row {}", name.to_ascii_lowercase())
}

pub(super) fn composite_key(ty: &str) -> String {
    let bare = spg_sql::namespace::bare_of(crate::plpgsql::row_type_name(ty));
    alloc::format!("\0composite {}", bare.to_ascii_lowercase())
}

/// The local holding the key of the row type `ty`, as declared, names: two
/// types of one name in two schemas are two types.
pub(super) fn type_key(ty: &str) -> String {
    let ty = crate::plpgsql::row_type_name(ty);
    alloc::format!("\0rowkey {}", ty.to_ascii_lowercase())
}

/// The key of the row type `ty`, as declared, names.
fn key_of(locals: &BTreeMap<String, Value<'_>>, ty: &str) -> Option<String> {
    match locals.get(&type_key(ty)) {
        Some(Value::Text(key)) => Some(String::from(&**key)),
        _ => None,
    }
}

/// Declare `name`: a `record` starts with no row, a variable of a composite
/// type as NULL. A variable of another type leaves an outer record of the
/// same name in place, since `r.f` still names that record's field.
pub(crate) fn declare(locals: &mut BTreeMap<String, Value<'_>>, name: &str, ty: &str) {
    if ty.trim().eq_ignore_ascii_case("record") {
        clear(locals, name);
        locals.insert(record_key(name), Value::Bool(false));
    } else if let Some(Value::Text(fields)) = locals.get(&composite_key(ty)) {
        let fields = String::from(&**fields);
        clear(locals, name);
        for f in fields.split('\n') {
            let field = f.split_once(' ').map_or(f, |(n, _)| n);
            locals.insert(alloc::format!("{}{field}", field_prefix(name)), Value::Null);
        }
        locals.insert(row_key(name), Value::text(String::from(ty.trim())));
    }
}

/// The fields of the composite-typed variable `name`, with their types.
fn row_fields(locals: &BTreeMap<String, Value<'_>>, name: &str) -> Option<Vec<(String, String)>> {
    let Some(Value::Text(ty)) = locals.get(&row_key(name)) else {
        return None;
    };
    let Some(Value::Text(fields)) = locals.get(&composite_key(ty)) else {
        return None;
    };
    let field = |f: &str| {
        f.split_once(' ')
            .map_or((f.into(), String::new()), |(n, t)| (n.into(), t.into()))
    };
    Some(fields.split('\n').map(field).collect())
}

/// Store `v` when `name` is a composite-typed variable or one's field:
/// the fields and the whole value change together. `v` comes back when
/// `name` is neither.
pub(crate) fn assign_row(
    locals: &mut BTreeMap<String, Value<'static>>,
    name: &str,
    v: Value<'static>,
) -> Result<Option<Value<'static>>, EvalError> {
    let name = name.to_ascii_lowercase();
    if let Some(fields) = row_fields(locals, &name) {
        whole_row(locals, name, &fields, v, true)?;
        return Ok(None);
    }
    if let Some((rec, field)) = name.split_once('.')
        && let Some(fields) = row_fields(locals, rec)
        && let Some((_, ty)) = fields.iter().find(|(f, _)| f == field)
    {
        let v = crate::plpgsql::types::coerce_field(ty, field, v)?;
        locals.insert(name.clone(), v);
        let row = compose(locals, rec, &fields);
        locals.insert(String::from(rec), row);
        return Ok(None);
    }
    // a `record`'s field changes the row it holds too
    if let Some((rec, field)) = name.split_once('.')
        && locals.contains_key(&record_key(rec))
        && let Some(Value::Composite(fs)) = locals.get_mut(rec)
        && let Some((_, cell)) = fs.iter_mut().find(|(f, _)| f.eq_ignore_ascii_case(field))
    {
        *cell = v.clone();
        return Ok(Some(v));
    }
    // a `record` given a row takes its fields and their names from it
    if locals.contains_key(&record_key(&name))
        && let Value::Composite(fs) = &v
    {
        let prefix = field_prefix(&name);
        locals.retain(|k, _| !k.starts_with(&prefix));
        for (f, cell) in fs {
            locals.insert(
                alloc::format!("{prefix}{}", f.to_ascii_lowercase()),
                cell.clone(),
            );
        }
        locals.insert(name.clone(), v);
        assigned(locals, &name);
        return Ok(None);
    }
    Ok(Some(v))
}

/// The fields of the row variable `name` given the row `v`, each fitted
/// to its modifier when `fit` says so.
fn whole_row(
    locals: &mut BTreeMap<String, Value<'static>>,
    name: String,
    fields: &[(String, String)],
    v: Value<'static>,
    fit: bool,
) -> Result<(), EvalError> {
    let cells = match v {
        Value::Null => None,
        Value::Composite(fs) => Some(fs.into_iter().map(|(_, v)| v).collect()),
        other => Some(record_literal(&other, fields.len())?),
    };
    let whole = cells.is_some();
    let mut cells = cells.unwrap_or_default().into_iter();
    for (f, ty) in fields {
        let v = cells.next().unwrap_or(Value::Null);
        let v = if fit {
            crate::plpgsql::types::coerce_field(ty, f, v)?
        } else {
            crate::plpgsql::types::coerce(ty.split('\t').next().unwrap_or(ty), v)?
        };
        locals.insert(alloc::format!("{name}.{f}"), v);
    }
    let row = if whole {
        compose(locals, &name, fields)
    } else {
        Value::Null
    };
    locals.insert(name, row);
    Ok(())
}

/// Where a field's type is a row type: its declaration holds the type's
/// key after this, which starts no type name.
pub(crate) const ROW_OF: char = '\u{1}';

/// The key of the row type `e` answers when it names a row variable, or a
/// field of one of a row type.
fn row_type_of(locals: &BTreeMap<String, Value<'_>>, e: &Expr) -> Option<String> {
    let Expr::Column(c) = e else { return None };
    let Some(rec) = &c.qualifier else {
        let Some(Value::Text(ty)) = locals.get(&row_key(&c.name)) else {
            return None;
        };
        return key_of(locals, ty);
    };
    let fields = row_fields(locals, &rec.to_ascii_lowercase())?;
    let (_, ty) = fields
        .iter()
        .find(|(f, _)| c.name.eq_ignore_ascii_case(f))?;
    ty.strip_prefix(ROW_OF).map(String::from)
}

/// Assign `v`, which `e` answered, to the local `name`: a row of a row
/// variable's own type is copied as it is, as PostgreSQL 18.6 does, any
/// other value as [`crate::plpgsql::set_local`] does.
pub(crate) fn assign(
    locals: &mut BTreeMap<String, Value<'static>>,
    name: &str,
    e: &Expr,
    v: Value<'static>,
) -> Result<(), EvalError> {
    let target = name.to_ascii_lowercase();
    if let Some(Value::Text(ty)) = locals.get(&row_key(&target))
        && let Some(key) = key_of(locals, ty)
        && row_type_of(locals, e) == Some(key)
        && let Some(fields) = row_fields(locals, &target)
    {
        return whole_row(locals, target, &fields, v, false);
    }
    crate::plpgsql::set_local(locals, name, v)
}

/// A row variable's initial value, which unlike an assignment's must
/// already be a row: PG refuses anything else, a record literal too.
pub(crate) fn init_row(
    locals: &mut BTreeMap<String, Value<'static>>,
    name: &str,
    v: Value<'static>,
) -> Result<Option<Value<'static>>, EvalError> {
    if row_fields(locals, &name.to_ascii_lowercase()).is_some()
        && !matches!(v, Value::Null | Value::Composite(_))
    {
        return Err(EvalError::Raised {
            sqlstate: alloc::borrow::Cow::Borrowed("42804"),
            message: String::from("cannot assign non-composite value to a record variable"),
        });
    }
    assign_row(locals, name, v)
}

fn compose(
    locals: &BTreeMap<String, Value<'static>>,
    rec: &str,
    fields: &[(String, String)],
) -> Value<'static> {
    let cell = |f: &str| {
        locals
            .get(&alloc::format!("{rec}.{f}"))
            .cloned()
            .unwrap_or(Value::Null)
    };
    Value::Composite(fields.iter().map(|(f, _)| (f.clone(), cell(f))).collect())
}

/// A value that is not a row, read as a record literal (`'(1,x)'`) of
/// `n` fields.
fn record_literal(v: &Value<'static>, n: usize) -> Result<Vec<Value<'static>>, EvalError> {
    let text = crate::eval::value_to_text(v);
    let cells = crate::eval::parse_record_text(&text);
    let why = match &cells {
        _ if !text.trim_start().starts_with('(') => "Missing left parenthesis.",
        None => "Unexpected end of input.",
        Some(c) if c.len() > n => "Too many columns.",
        Some(c) if c.len() < n => "Too few columns.",
        Some(c) => {
            return Ok(c
                .iter()
                .map(|c| c.clone().map_or(Value::Null, Value::text))
                .collect());
        }
    };
    let detail = alloc::format!("malformed record literal: \"{text}\"\nDETAIL:  {why}");
    Err(EvalError::TypeMismatch { detail })
}

fn field_prefix(name: &str) -> String {
    alloc::format!("{}.", name.to_ascii_lowercase())
}

/// The locals holding record `name`: its marker and its fields, for a
/// block that declares `name` again to put back on exit.
pub(crate) fn keys(locals: &BTreeMap<String, Value<'_>>, name: &str) -> Vec<String> {
    let prefix = field_prefix(name);
    let fields = locals.keys().filter(|k| k.starts_with(&prefix)).cloned();
    [record_key(name), row_key(name)]
        .into_iter()
        .chain(fields)
        .collect()
}

/// Forget record `name`: its marker and its fields.
pub(crate) fn clear(locals: &mut BTreeMap<String, Value<'_>>, name: &str) {
    let prefix = field_prefix(name);
    locals.retain(|k, _| !k.starts_with(&prefix));
    locals.remove(&record_key(name));
    locals.remove(&row_key(name));
}

/// A row was bound to `name`.
pub(crate) fn assigned(locals: &mut BTreeMap<String, Value<'_>>, name: &str) {
    if let Some(m) = locals.get_mut(&record_key(name)) {
        *m = Value::Bool(true);
    }
}

/// Bind one row to the loop or INTO variable `var`: a record holds the
/// row, a scalar variable its first cell, and each column also lands as
/// `var.<col>`, so a record's fields resolve. Fields of the previous row
/// are dropped first. An empty `row` reads as all NULL.
pub(crate) fn bind_row(
    locals: &mut BTreeMap<String, Value<'static>>,
    var: &str,
    col_names: &[String],
    row: alloc::vec::Vec<Value<'static>>,
) -> Result<(), EvalError> {
    // a row variable takes the columns by position; no row reads as NULL
    if row_fields(locals, &var.to_ascii_lowercase()).is_some() {
        let v = if row.is_empty() {
            Value::Null
        } else {
            Value::Composite(col_names.iter().cloned().zip(row).collect())
        };
        return assign_row(locals, var, v).map(|_| ());
    }
    let prefix = field_prefix(var);
    locals.retain(|k, _| !k.starts_with(&prefix));
    let cells: Vec<Value<'static>> = row
        .into_iter()
        .chain(core::iter::repeat(Value::Null))
        .take(col_names.len().max(1))
        .collect();
    for (cname, v) in col_names.iter().zip(&cells) {
        let key = alloc::format!("{prefix}{}", cname.to_ascii_lowercase());
        locals.insert(key, v.clone());
    }
    // a record holds the whole row, its fields NULL when there was none
    let whole = if locals.contains_key(&record_key(var)) {
        Value::Composite(col_names.iter().cloned().zip(cells).collect())
    } else {
        cells.into_iter().next().unwrap_or(Value::Null)
    };
    crate::plpgsql::set_local(locals, var, whole)?;
    assigned(locals, var);
    Ok(())
}

/// Why `rec.field` cannot be read or assigned, when `rec` is a record.
pub(crate) fn field_error(
    locals: &BTreeMap<String, Value<'_>>,
    rec: &str,
    field: &str,
) -> Option<EvalError> {
    // a row variable's shape is its type's, known before it holds a row
    let bound = match locals.get(&record_key(rec)) {
        Some(b) => matches!(b, Value::Bool(true)),
        None => locals.contains_key(&row_key(rec)),
    };
    if !bound && !locals.contains_key(&record_key(rec)) {
        return None;
    }
    let (rec, field) = (rec.to_ascii_lowercase(), field.to_ascii_lowercase());
    if locals.contains_key(&alloc::format!("{rec}.{field}")) {
        return None;
    }
    let detail = if bound {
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
