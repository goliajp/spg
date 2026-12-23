//! A plpgsql function run where there is a catalog but no engine: an
//! index key is computed while the table is borrowed for writing. A body
//! of assignments, branches and loops over its arguments needs nothing
//! else; its queries read a copy of the catalog.

use alloc::format;

use spg_storage::{FunctionDef, Value};

use crate::eval::{EvalContext, EvalError};

pub(crate) fn call(
    def: &FunctionDef,
    args: &[Value<'static>],
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let Some(cat) = ctx.catalog else {
        return Err(EvalError::TypeMismatch {
            detail: format!(
                "function {:?}: a multi-statement plpgsql body needs the catalog",
                def.name
            ),
        });
    };
    let mut block = super::with_arguments(
        def,
        args.to_vec(),
        crate::fn_body::reading::Path::Catalog(Some(cat)),
    )
    .map_err(|e| EvalError::TypeMismatch {
        detail: format!("function {:?} body does not parse: {e}", def.name),
    })?;
    super::with_catalog_facts(cat, Some(def), None, &mut block);
    let reader = crate::trigger_reads::TriggerReader::over(cat);
    let one = |s: &spg_sql::ast::Statement| reader.select_into(&def.name, s);
    let all = |s: &spg_sql::ast::Statement| reader.for_query(&def.name, s);
    let label = super::routine_label(def);
    let refuse = |s: &_, calls: usize| reader.engine().refuse_executed_position(s, calls);
    let trace = crate::triggers::Trace {
        two_positions: Some(&refuse),
        ..crate::triggers::Trace::new(&label)
    };
    let _stored = crate::replay_mode::running_stored(def.older_release);
    let out = crate::triggers::call_plpgsql_scalar_live(
        &def.name,
        &block,
        (&[], args),
        None,
        Some(&one),
        Some(&all),
        None,
        None,
        (None, Some(&trace)),
    )
    .map_err(super::errors::into_eval_error)?;
    crate::writing_calls::scalar_result(cat, def, out)
}
