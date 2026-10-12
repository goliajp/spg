//! A CALL in a body whose procedure has OUT or INOUT parameters: their
//! values come back into the variables the CALL passed for them.

use super::*;

/// Run `call`, whose arguments were written as in `written`, when its
/// procedure answers values; `false` when it does not, for the caller to
/// run it as any statement.
pub(super) fn run_with_outputs(
    call: &spg_sql::ast::Statement,
    written: &spg_sql::ast::Statement,
    locals: &mut BTreeMap<String, Value<'static>>,
    ctx: &BodyCtx<'_>,
) -> Result<bool, TriggerError> {
    use spg_sql::ast::Statement as S;
    let (S::Call { name, .. }, S::Call { args, .. }) = (call, written) else {
        return Ok(false);
    };
    let (Some(run), Some(_)) = (ctx.for_query_resolver, ctx.write_resolver) else {
        return Ok(false);
    };
    let Some(slots) = crate::procedure::call_slots(locals, name) else {
        return Ok(false);
    };
    let targets = crate::procedure::writable_targets(args, &slots).map_err(|c| ctx.failed(c))?;
    let (_, rows) = run(call)?;
    let row = rows.into_iter().next().unwrap_or_default();
    for (target, v) in targets.iter().zip(row) {
        set_local(locals, target, v).map_err(|c| ctx.failed(c))?;
    }
    Ok(true)
}
