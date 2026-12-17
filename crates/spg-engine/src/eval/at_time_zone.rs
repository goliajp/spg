//! `x AT TIME ZONE zone`, PostgreSQL's `timezone(zone, x)`. An instant (a
//! timestamptz, an untyped literal; a date, at the session's midnight, in
//! `timezone_pg`)
//! becomes the wall clock the zone shows then; a wall clock (a timestamp)
//! becomes the instant the zone means by it.

use spg_sql::ast::{CallSyntax, CastTarget, Expr, Literal};
use spg_storage::{DataType, Row, Value};

use super::{EvalContext, EvalError, eval_expr};

/// The call evaluated from its expressions, or `None` for another call or
/// an input read from its value (a date, a time, a timetz) or by a user
/// function.
pub(crate) fn call(
    name: &str,
    syntax: CallSyntax,
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Option<Value<'static>>, EvalError> {
    if args.len() != 2
        || !name.eq_ignore_ascii_case("timezone")
        || super::functions::user_first::picks_user(name, syntax, args, ctx)
    {
        return Ok(None);
    }
    let untyped = super::is_unknown_string_literal(&args[1]);
    let ty = crate::describe::describe_expr_type(&args[1], ctx.columns);
    let instant = match ty {
        _ if untyped => true,
        Some(DataType::Timestamptz) => true,
        Some(DataType::Timestamp) => false,
        Some(DataType::Text) => {
            let zone = eval_expr(&args[0], row, ctx)?;
            return Err(no_text_overload(syntax, &args[0], &zone));
        }
        _ => return Ok(None),
    };
    let zone = eval_expr(&args[0], row, ctx)?;
    let src = if untyped {
        let cast = Expr::Cast {
            expr: alloc::boxed::Box::new(args[1].clone()),
            target: CastTarget::Timestamptz,
        };
        eval_expr(&cast, row, ctx)?
    } else {
        eval_expr(&args[1], row, ctx)?
    };
    shift(&zone, &src, instant, ctx).map(Some)
}

/// `src` read in `zone`: an instant's wall clock there, or the instant
/// a wall clock there names.
pub(crate) fn shift(
    zone: &Value<'_>,
    src: &Value<'_>,
    instant: bool,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let t = match src {
        Value::Timestamp(t) => *t,
        Value::Null => return Ok(Value::Null),
        other => {
            crate::zero_dates::refuse(core::slice::from_ref(other))?;
            return Err(EvalError::TypeMismatch {
                detail: alloc::format!(
                    "timezone() needs DATE or TIMESTAMP, got {}",
                    crate::conversions::pg_type_name_for_error_opt(other.data_type())
                ),
            });
        }
    };
    if t == i64::MAX || t == i64::MIN {
        return Ok(Value::Timestamp(t));
    }
    if let Value::Text(z) = zone
        && !instant
        && super::datetime::resolve_zone_offset(z.trim()).is_none()
    {
        let z = z.trim();
        let at = ctx.zone_wall_to_utc(z, i128::from(t));
        return super::zone_wall::made_instant(
            at,
            alloc::format!("time zone \"{z}\" not recognized"),
        );
    }
    let Some(east) = east_of(zone, t, ctx)? else {
        return Ok(Value::Null);
    };
    let east = if instant { east } else { -east };
    super::zone_wall::made_instant(
        super::zone_wall::instant(i128::from(t) + i128::from(east)),
        alloc::string::String::new(),
    )
}

/// How far east of Greenwich `zone` is at the instant `at`, or `None` for
/// a NULL zone.
pub(crate) fn east_of(
    zone: &Value<'_>,
    at: i64,
    ctx: &EvalContext<'_>,
) -> Result<Option<i64>, EvalError> {
    Ok(Some(match zone {
        Value::Null => return Ok(None),
        // an interval is east of Greenwich
        Value::Interval {
            months,
            days,
            micros,
            ..
        } => {
            if *months != 0 || *days != 0 {
                return Err(EvalError::TypeMismatch {
                    detail: alloc::format!(
                        "interval time zone \"{}\" must not include months or days",
                        super::value_to_text(zone)
                    ),
                });
            }
            *micros
        }
        Value::Text(z) => {
            let z = z.trim();
            ctx.zone_offset_at(z, at).ok_or_else(|| unknown_zone(z))?
        }
        other => {
            return Err(EvalError::TypeMismatch {
                detail: alloc::format!(
                    "timezone() zone must be text, got {}",
                    crate::conversions::pg_type_name_for_error_opt(other.data_type())
                ),
            });
        }
    }))
}

fn unknown_zone(z: &str) -> EvalError {
    EvalError::TypeMismatch {
        detail: alloc::format!("time zone \"{z}\" not recognized"),
    }
}

/// A text has no `timezone` overload: PG resolves none.
fn no_text_overload(syntax: CallSyntax, zone: &Expr, value: &Value<'_>) -> EvalError {
    let zone_ty = if matches!(zone, Expr::Literal(Literal::String(_))) {
        alloc::string::String::from("unknown")
    } else {
        crate::conversions::pg_type_name_for_error_opt(value.data_type())
    };
    let schema = match syntax {
        CallSyntax::Catalog | CallSyntax::Sql => "pg_catalog.",
        _ => "",
    };
    EvalError::TypeMismatch {
        detail: alloc::format!(
            "function {schema}timezone({zone_ty}, text) does not exist{}",
            super::NO_FUNCTION_HINT
        ),
    }
}
