//! A plpgsql routine's body as the interpreter runs it.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{FunctionDef, Value};

use crate::EngineError;

/// A plpgsql routine's body inside an outer block that declares each
/// argument as the local `$n`, and as its name too.
pub(crate) fn with_arguments(
    def: &FunctionDef,
    values: Vec<Value<'static>>,
    path: crate::fn_body::reading::Path<'_>,
) -> Result<spg_sql::ast::PlPgSqlBlock, EngineError> {
    use spg_sql::ast::{FunctionArgType, PlPgSqlBlock, PlPgSqlDeclare, PlPgSqlStmt};
    crate::fn_body::nul_refused(def, |sqlstate, message| EngineError::Raised {
        sqlstate,
        message,
    })?;
    let body = crate::fn_body::reading::parse_plpgsql(def.body.trim_end(), def, path)
        .map_err(|e| EngineError::Unsupported(alloc::format!("{e}")))?;
    let names =
        spg_storage::function_arg_names(&spg_storage::signature::input_args(&def.args_repr));
    let mut declarations = Vec::new();
    let mut aliases = Vec::new();
    for (i, ((name, ty), v)) in names
        .iter()
        .zip(crate::procedure::input_types(def))
        .zip(values)
        .enumerate()
    {
        let value = crate::substitute::value_to_literal_expr_permissive(v)?;
        let named = (!name.is_empty()).then(|| name.to_ascii_lowercase());
        for (k, other) in alias_pairs(i, named.as_deref()) {
            aliases.push(PlPgSqlDeclare {
                name: k,
                ty: FunctionArgType::Raw("text".into()),
                default: Some(spg_sql::ast::Expr::Literal(spg_sql::ast::Literal::String(
                    other,
                ))),
                constant: false,
                not_null: false,
                collation: None,
                line: 0,
                default_text: None,
            });
        }
        for name in core::iter::once(alloc::format!("${}", i + 1)).chain(named) {
            declarations.push(PlPgSqlDeclare {
                name,
                ty: FunctionArgType::Raw(ty.clone()),
                default: Some(value.clone()),
                constant: false,
                not_null: false,
                collation: None,
                line: 0,
                default_text: None,
            });
        }
    }
    // an OUT parameter is a variable the body sets, NULL until it does; an
    // INOUT one is declared above with its argument
    let mut outs = out_params(def);
    outs.extend(table_columns(def));
    for (name, ty, _) in outs.iter().filter(|o| !o.2) {
        declarations.push(PlPgSqlDeclare {
            name: name.clone(),
            ty: FunctionArgType::Raw(ty.clone()),
            default: None,
            constant: false,
            not_null: false,
            collation: None,
            line: 0,
            default_text: None,
        });
    }
    if !outs.is_empty() {
        let names: Vec<&str> = outs.iter().map(|o| o.0.as_str()).collect();
        aliases.push(PlPgSqlDeclare {
            name: String::from(OUTS),
            ty: FunctionArgType::Raw("text".into()),
            default: Some(spg_sql::ast::Expr::Literal(spg_sql::ast::Literal::String(
                names.join(","),
            ))),
            constant: false,
            not_null: false,
            collation: None,
            line: 0,
            default_text: None,
        });
    }
    declarations.extend(aliases);
    Ok(PlPgSqlBlock {
        // the function's name labels its outermost block, as on PG
        label: Some(spg_sql::namespace::bare_of(&def.name).to_ascii_lowercase()),
        declarations,
        statements: alloc::vec![PlPgSqlStmt::new(spg_sql::ast::PlPgSqlStmtKind::Block(
            alloc::boxed::Box::new(body)
        ))],
        exception_handlers: Vec::new(),
    })
}

/// A trigger function's body, under a block declaring `vars` (`tg_event`,
/// `tg_tag`) as text variables.
pub(crate) fn with_variables(
    def: &FunctionDef,
    vars: &[(&str, &str)],
    path: crate::fn_body::reading::Path<'_>,
) -> Result<spg_sql::ast::PlPgSqlBlock, EngineError> {
    use spg_sql::ast::{Expr, FunctionArgType, Literal, PlPgSqlBlock, PlPgSqlDeclare, PlPgSqlStmt};
    crate::fn_body::nul_refused(def, |sqlstate, message| EngineError::Raised {
        sqlstate,
        message,
    })?;
    let body = crate::fn_body::reading::parse_plpgsql(def.body.trim_end(), def, path)
        .map_err(|e| EngineError::Unsupported(alloc::format!("{e}")))?;
    let declarations = vars
        .iter()
        .map(|(name, value)| PlPgSqlDeclare {
            name: String::from(*name),
            ty: FunctionArgType::Raw("text".into()),
            default: Some(Expr::Literal(Literal::String(String::from(*value)))),
            constant: false,
            not_null: false,
            collation: None,
            line: 0,
            default_text: None,
        })
        .collect();
    Ok(PlPgSqlBlock {
        label: Some(spg_sql::namespace::bare_of(&def.name).to_ascii_lowercase()),
        declarations,
        statements: alloc::vec![PlPgSqlStmt::new(spg_sql::ast::PlPgSqlStmtKind::Block(
            alloc::boxed::Box::new(body)
        ))],
        exception_handlers: Vec::new(),
    })
}

/// `f(integer, text)`: a routine as an error's CONTEXT line names it.
pub(crate) fn routine_label(def: &FunctionDef) -> String {
    // PG qualifies a routine its search path does not find; public's is
    // the one the default path finds
    let schema = spg_sql::namespace::schema_of(&def.name);
    let qualified = if schema.is_empty() || schema == "public" {
        String::from(spg_sql::namespace::bare_of(&def.name))
    } else {
        spg_sql::namespace::display_key(&def.name)
    };
    alloc::format!(
        "{}({})",
        qualified,
        crate::system_catalog::canonical_arg_types(&spg_storage::signature::input_args(
            &def.args_repr
        ))
    )
}

/// The local naming the other spelling of a variable: argument n is both
/// `$n` and its name, one variable under two names.
pub(crate) fn alias_key(name: &str) -> String {
    alloc::format!("\0alias {name}")
}

/// The alias locals of the `i`-th argument (from 0), when it has a name.
pub(crate) fn alias_pairs(i: usize, name: Option<&str>) -> Vec<(String, String)> {
    let Some(name) = name else {
        return Vec::new();
    };
    let positional = alloc::format!("${}", i + 1);
    alloc::vec![
        (alias_key(&positional), name.into()),
        (alias_key(name), positional),
    ]
}

/// Assign the local `name`, converted to its declared type, and its other
/// spelling when it has one.
pub(crate) fn set_local(
    locals: &mut alloc::collections::BTreeMap<String, Value<'static>>,
    name: &str,
    v: Value<'static>,
) -> Result<(), crate::eval::EvalError> {
    if let Some((label, var)) = name.split_once('.')
        && let Some(key) = super::labels::resolve(locals, label, var)
    {
        return set_local(locals, &key, v);
    }
    let Some(v) = super::records::assign_row(locals, name, v)? else {
        return Ok(());
    };
    let v = super::types::coerce_for(locals, name, v)?;
    if let Some(Value::Text(other)) = locals.get(&alias_key(name)) {
        let other = String::from(&**other);
        locals.insert(other, v.clone());
    }
    locals.insert(name.into(), v);
    Ok(())
}

/// The local naming a routine's OUT parameters, comma-separated.
const OUTS: &str = "\0outs";

/// The OUT and INOUT parameters of `def`, in order: name, type, and
/// whether it is INOUT.
pub(crate) fn out_params(def: &FunctionDef) -> Vec<(String, String, bool)> {
    let inner = def.args_repr.trim();
    let inner = inner
        .strip_prefix('(')
        .and_then(|i| i.strip_suffix(')'))
        .unwrap_or(inner);
    // a stored argument list keeps no type modifiers, so no commas but
    // the separators
    let parts: Vec<&str> = inner.split(',').collect();
    parts
        .iter()
        .filter_map(|p| {
            let mut words = p.split_whitespace();
            let mode = words.next()?.to_ascii_lowercase();
            let inout = mode == "inout";
            if mode != "out" && !inout {
                return None;
            }
            let name = words.next()?.to_ascii_lowercase();
            let ty: Vec<&str> = words.collect();
            Some((name, ty.join(" "), inout))
        })
        .collect()
}

/// The columns of `RETURNS TABLE (…)`, which the body sets as OUT
/// parameters.
fn table_columns(def: &FunctionDef) -> Vec<(String, String, bool)> {
    let r = def.returns.trim();
    let Some(cols) = r
        .get(..6)
        .filter(|h| h.eq_ignore_ascii_case("table("))
        .and_then(|_| r[6..].strip_suffix(')'))
    else {
        return Vec::new();
    };
    let column = |c: &str| {
        let (name, ty) = c.trim().split_once(' ')?;
        Some((name.to_ascii_lowercase(), String::from(ty.trim()), false))
    };
    cols.split(',').filter_map(column).collect()
}

/// The values of a routine's OUT parameters, a row `RETURN NEXT;` returns.
pub(crate) fn out_row(
    locals: &alloc::collections::BTreeMap<String, Value<'static>>,
) -> Vec<Value<'static>> {
    let Some(Value::Text(names)) = locals.get(OUTS) else {
        return Vec::new();
    };
    let value = |n: &str| locals.get(n).cloned().unwrap_or(Value::Null);
    names.split(',').map(value).collect()
}

/// A routine with OUT parameters returns them, when its body ends or
/// RETURNs nothing: one as itself, more as a row of them by name.
pub(crate) fn out_value(
    locals: &alloc::collections::BTreeMap<String, Value<'static>>,
) -> Option<Value<'static>> {
    let Some(Value::Text(names)) = locals.get(OUTS) else {
        return None;
    };
    let value = |n: &str| locals.get(n).cloned().unwrap_or(Value::Null);
    let names: Vec<&str> = names.split(',').collect();
    Some(match names.as_slice() {
        [one] => value(one),
        many => Value::Composite(many.iter().map(|n| (String::from(*n), value(n))).collect()),
    })
}

/// A body's row as the routine returns it: named after its OUT parameters
/// and cast to their types, or cast to the composite type it returns.
pub(crate) fn row_value(
    def: &FunctionDef,
    cat: &spg_storage::Catalog,
    values: Vec<Value<'static>>,
) -> Result<Value<'static>, crate::eval::EvalError> {
    let outs = out_params(def);
    if !outs.is_empty() {
        let mut fields = Vec::with_capacity(outs.len());
        for ((name, ty, _), v) in outs.into_iter().zip(values) {
            let target = crate::eval::declared_return_cast_target(&ty);
            fields.push((name, crate::eval::cast::cast_value(v, target)?));
        }
        return Ok(Value::Composite(fields));
    }
    let fields = values
        .into_iter()
        .enumerate()
        .map(|(i, v)| (alloc::format!("f{}", i + 1), v))
        .collect();
    let row = Value::Composite(fields);
    super::as_composite(cat, &def.returns, row.clone()).unwrap_or(Ok(row))
}

/// A plpgsql function's body, inside a block declaring its arguments with
/// their types, read in `engine`'s session.
pub(crate) fn call_block(
    engine: &crate::Engine,
    def: &FunctionDef,
    args: &[Value<'static>],
) -> Result<spg_sql::ast::PlPgSqlBlock, crate::eval::EvalError> {
    let path = crate::fn_body::reading::Path::Session(engine);
    let mut block = with_arguments(def, args.to_vec(), path).map_err(|e| {
        let detail = alloc::format!("function {:?} body does not parse: {e}", def.name);
        crate::eval::EvalError::TypeMismatch { detail }
    })?;
    engine.with_session_facts(Some(def), &mut block);
    Ok(block)
}
