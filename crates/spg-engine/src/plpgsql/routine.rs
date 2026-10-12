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
) -> Result<spg_sql::ast::PlPgSqlBlock, EngineError> {
    use spg_sql::ast::{FunctionArgType, PlPgSqlBlock, PlPgSqlDeclare, PlPgSqlStmt};
    let body = spg_sql::parse_function_body(def.body.trim())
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
            });
        }
        for name in core::iter::once(alloc::format!("${}", i + 1)).chain(named) {
            declarations.push(PlPgSqlDeclare {
                name,
                ty: FunctionArgType::Raw(ty.clone()),
                default: Some(value.clone()),
                constant: false,
                not_null: false,
            });
        }
    }
    declarations.extend(aliases);
    Ok(PlPgSqlBlock {
        label: None,
        declarations,
        statements: alloc::vec![PlPgSqlStmt::new(spg_sql::ast::PlPgSqlStmtKind::Block(
            alloc::boxed::Box::new(body)
        ))],
        exception_handlers: Vec::new(),
    })
}

/// `f(integer, text)`: a routine as an error's CONTEXT line names it.
pub(crate) fn routine_label(def: &FunctionDef) -> String {
    alloc::format!(
        "{}({})",
        spg_sql::namespace::bare_of(&def.name),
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
    let v = super::types::coerce_for(locals, name, v)?;
    if let Some(Value::Text(other)) = locals.get(&alias_key(name)) {
        let other = String::from(&**other);
        locals.insert(other, v.clone());
    }
    locals.insert(name.into(), v);
    Ok(())
}
