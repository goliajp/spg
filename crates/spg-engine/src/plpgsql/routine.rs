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
    for (i, ((name, ty), v)) in names
        .iter()
        .zip(crate::procedure::input_types(def))
        .zip(values)
        .enumerate()
    {
        let value = crate::substitute::value_to_literal_expr_permissive(v)?;
        let named = (!name.is_empty()).then(|| name.to_ascii_lowercase());
        for name in core::iter::once(alloc::format!("${}", i + 1)).chain(named) {
            declarations.push(PlPgSqlDeclare {
                name,
                ty: FunctionArgType::Raw(ty.clone()),
                default: Some(value.clone()),
            });
        }
    }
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
