//! A block's DECLARE section run on entry: each local takes its initial
//! value, or NULL, in order. An error there names the declaration's line
//! in CONTEXT, `during statement block local variable initialization`.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;

use spg_sql::ast::PlPgSqlDeclare;
use spg_storage::{ColumnSchema, Row, Value};

use super::{SelectIntoResolver, Trace, TriggerError, eval_with_new_old_and_locals};
use crate::plpgsql::{alias_key, records, types};

#[allow(clippy::too_many_arguments)]
pub(super) fn init_locals_from_declarations(
    decls: &[PlPgSqlDeclare],
    locals: &mut BTreeMap<String, Value<'static>>,
    new_row: Option<&Row<'static>>,
    old_row: Option<&Row<'static>>,
    columns: &[ColumnSchema],
    table_name: &str,
    params: &[Value<'static>],
    default_text_search_config: Option<&str>,
    function_name: &str,
    subquery_resolver: Option<&SelectIntoResolver<'_>>,
    trace: Option<&Trace<'_>>,
) -> Result<(), TriggerError> {
    for d in decls {
        if let Some(t) = trace {
            t.note_declaration(d);
        }
        let v = if let Some(init) = &d.default {
            eval_with_new_old_and_locals(
                init,
                new_row,
                old_row,
                locals,
                columns,
                table_name,
                params,
                default_text_search_config,
                subquery_resolver,
            )
            .map_err(|cause| {
                let e = TriggerError::EvalFailed {
                    function: function_name.into(),
                    cause,
                };
                // a value that fails as it is read, not as it is converted
                // to the variable's type, says what PG parsed
                match trace {
                    Some(t) if !t.settled.replace(true) => {
                        super::diagnostics::with_query(e, d.default_text.as_slice())
                    }
                    _ => e,
                }
            })?
        } else {
            Value::Null
        };
        // a local of a built-in type holds a value of that type
        let declared = match &d.ty {
            spg_sql::ast::FunctionArgType::Typed(t) => format!("{t}"),
            spg_sql::ast::FunctionArgType::Raw(r) => r.clone(),
        };
        let v = match types::coerce(&declared, v) {
            Ok(Value::Null) if d.not_null => Err(types::null_refused(&d.name)),
            other => other,
        };
        let v = v.map_err(|cause| TriggerError::EvalFailed {
            function: function_name.into(),
            cause,
        })?;
        locals.remove(&alias_key(&d.name));
        records::declare(locals, &d.name, &declared);
        types::declare(locals, &d.name, &declared, d.not_null);
        types::declare_collation(locals, &d.name, &declared, d.collation.as_deref()).map_err(
            |cause| TriggerError::EvalFailed {
                function: function_name.into(),
                cause,
            },
        )?;
        let v = records::init_row(locals, &d.name, v).map_err(|cause| {
            let function = function_name.into();
            TriggerError::EvalFailed { function, cause }
        })?;
        if let Some(v) = v {
            locals.insert(d.name.clone(), v);
        }
    }
    Ok(())
}
