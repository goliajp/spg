//! What PostgreSQL refuses in a SQL/JSON query call's DEFAULT behaviors
//! that the parser cannot tell.

use alloc::boxed::Box;

use spg_sql::ast::Expr;

use super::{Call, Kind, raised};

/// What PostgreSQL refuses in a call's DEFAULT behaviors that the parser
/// cannot tell, judged before the statement's aggregates and set-returning
/// calls are taken out of it.
pub(crate) fn refused(name: &str, args: &[Expr]) -> Option<crate::EngineError> {
    let Ok(c) = Call::of(
        match name {
            "__json_exists" => Kind::Exists,
            "__json_value" => Kind::Value,
            "__json_query" => Kind::Query,
            _ => return None,
        },
        args,
    ) else {
        return None;
    };
    [c.on_empty, c.on_error]
        .into_iter()
        .filter(|(kw, _)| *kw == "default")
        .find_map(|(_, d)| check_default(d).err())
}

/// An aggregate, a column or a set-returning call in a DEFAULT behavior,
/// a column's error pointing at it.
fn check_default(d: &Expr) -> Result<(), crate::EngineError> {
    let only =
        "can only specify a constant, non-aggregate function, or operator expression for DEFAULT";
    if let Expr::FunctionCall { name, .. } = d
        && crate::aggregate::is_aggregate_name(name)
    {
        return Err(crate::EngineError::Eval(raised("42804", only)));
    }
    let mut column = None;
    crate::describe::walk_expr(d, &mut |e| {
        if let (None, Expr::Column(c)) = (&column, e) {
            column = Some(c.token);
        }
    });
    if let Some(token) = column {
        let inner = raised(
            "42804",
            "DEFAULT expression must not contain column references",
        );
        return Err(crate::EngineError::At {
            token,
            inner: Box::new(crate::EngineError::Eval(inner)),
        });
    }
    if let Expr::FunctionCall { name, .. } = d
        && crate::table_fn_shape::is_set_call(name)
    {
        let inner = raised("42804", "DEFAULT expression must not return a set");
        return Err(crate::EngineError::Eval(inner));
    }
    Ok(())
}
