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

fn composite_key(ty: &str) -> String {
    let bare = spg_sql::namespace::bare_of(ty.trim());
    alloc::format!("\0composite {}", bare.to_ascii_lowercase())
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

/// Hidden declarations naming the fields of each composite type `body`
/// mentions, which the interpreter has no catalog to look up.
pub(crate) fn composite_types(
    cat: &spg_storage::Catalog,
    body: &spg_sql::ast::PlPgSqlBlock,
) -> Vec<spg_sql::ast::PlPgSqlDeclare> {
    use spg_sql::ast::{FunctionArgType, Literal, PlPgSqlDeclare};
    let text = alloc::string::ToString::to_string(body).to_ascii_lowercase();
    let mut out = Vec::new();
    for (key, comp) in cat.composite_types() {
        if !text.contains(&spg_sql::namespace::bare_of(key).to_ascii_lowercase()) {
            continue;
        }
        let fields: Vec<String> = comp
            .fields
            .iter()
            .enumerate()
            .map(|(i, (n, t))| match comp.field_user_types.get(i) {
                Some(Some(_)) => n.to_ascii_lowercase(),
                _ => alloc::format!(
                    "{} {}",
                    n.to_ascii_lowercase(),
                    crate::conversions::pg_type_name_for_error(*t)
                ),
            })
            .collect();
        out.push(PlPgSqlDeclare {
            name: composite_key(key),
            ty: FunctionArgType::Raw("text".into()),
            default: Some(Expr::Literal(Literal::String(fields.join("\n")))),
            constant: false,
            not_null: false,
        });
    }
    out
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
        let cells = match v {
            Value::Null => None,
            Value::Composite(fs) => Some(fs.into_iter().map(|(_, v)| v).collect()),
            other => Some(record_literal(&other, fields.len())?),
        };
        let whole = cells.is_some();
        let mut cells = cells.unwrap_or_default().into_iter();
        for (f, ty) in &fields {
            let v = crate::plpgsql::types::coerce(ty, cells.next().unwrap_or(Value::Null))?;
            locals.insert(alloc::format!("{name}.{f}"), v);
        }
        let row = if whole {
            compose(locals, &name, &fields)
        } else {
            Value::Null
        };
        locals.insert(name, row);
        return Ok(None);
    }
    if let Some((rec, field)) = name.split_once('.')
        && let Some(fields) = row_fields(locals, rec)
        && let Some((_, ty)) = fields.iter().find(|(f, _)| f == field)
    {
        let v = crate::plpgsql::types::coerce(ty, v)?;
        locals.insert(name.clone(), v);
        let row = compose(locals, rec, &fields);
        locals.insert(String::from(rec), row);
        return Ok(None);
    }
    Ok(Some(v))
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
