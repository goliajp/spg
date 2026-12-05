//! `a ~ p`, `a ~* p` and `a SIMILAR TO p` on a char(n) operand match its
//! padded value, as PostgreSQL 18.6's bpchar operators do: `'ab'::char(4) ~
//! 'ab  $'` is true. A call takes text, which a char(n) argument reaches
//! with its padding stripped, so the dispatch's stripping stays right for
//! `regexp_like(c, p)` and for a char(n) pattern.

use alloc::vec::Vec;

use spg_sql::ast::{CallSyntax, Expr};
use spg_storage::{Row, Value};

use super::{EvalContext, EvalError};

/// Whether a call is one of those operators under the PostgreSQL dialect,
/// SIMILAR TO however a stored view spells it; MySQL strips a CHAR's
/// padding when it reads the value.
pub(super) fn keeps_padding(name: &str, syntax: CallSyntax, ctx: &EvalContext<'_>) -> bool {
    let operator = matches!(syntax, CallSyntax::Operator | CallSyntax::NegatedOperator);
    !ctx.mysql_dialect && (name == "__similar_to" || (operator && name == "regexp_like"))
}

/// `name` over `args` with a char(n) first operand kept padded.
#[inline(never)]
pub(super) fn call(
    name: &str,
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    if let Some(what) = super::collation_use::needed_by(name) {
        super::collation_use::check(what, args, ctx)?;
    }
    let mut vals = Vec::with_capacity(args.len());
    for (i, a) in args.iter().enumerate() {
        vals.push(match super::eval_expr(a, row, ctx)? {
            Value::BpChar(s) if i == 0 => Value::text(s.into_owned()),
            v => v,
        });
    }
    super::functions::apply_function(name, &vals, &super::case_rules::for_call(name, args, ctx))
        .map_err(|e| super::name_the_call_pg_s_way(e, name, args, ctx))
}
