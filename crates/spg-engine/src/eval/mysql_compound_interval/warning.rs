use spg_sql::ast::{BinOp, CallSyntax, CastTarget, Expr, Literal, pretty_expr_mysql};
use spg_sql::mysql_interval::CompoundUnit;
use spg_storage::Value;

use crate::eval::{
    EvalContext, compiled, format_date, format_time, format_timestamp, mysql_operands,
};

pub(super) fn warn_malformed(
    op: BinOp,
    base: (&Expr, &Value<'_>),
    interval: &Expr,
    unit: CompoundUnit,
    ctx: &EvalContext<'_>,
) {
    if ctx.typing_only {
        return;
    }
    let mut value = base.1.clone().into_owned();
    if mysql_operands::coerce_interval_base(&mut value) {
        return;
    }
    match value {
        Value::Timestamp(_) | Value::Timestamptz(_) => {}
        Value::Date(_) if unit.has_clock() => {}
        Value::Time(_) if unit.has_calendar() => {}
        _ => return,
    }
    let Expr::FunctionCall { args, syntax, .. } = interval else {
        unreachable!("the compound unit comes from the interval constructor");
    };
    let (base_cast, quantity_parameter) = match syntax {
        CallSyntax::MysqlCompoundInterval {
            base_cast,
            quantity_parameter,
        } => (*base_cast, *quantity_parameter),
        _ => (None, false),
    };
    let base = if let (Some(cast), Expr::Cast { expr, .. }) = (base_cast, base.0) {
        alloc::format!("cast({} as {})", pretty_expr_mysql(expr), cast.type_name())
    } else {
        warning_operand(base.0, Some(&value), ctx)
    };
    let quantity = if quantity_parameter {
        alloc::borrow::Cow::Borrowed("?")
    } else {
        alloc::borrow::Cow::Owned(warning_operand(&args[0], None, ctx))
    };
    crate::mysql_truncation::note_warning(
        6527,
        &alloc::format!(
            "DATETIME value is out of range in '({base} {op} interval {quantity} {})'",
            unit.name()
        ),
    );
}

fn warning_operand(
    expr: &Expr,
    value: Option<&Value<'_>>,
    ctx: &EvalContext<'_>,
) -> alloc::string::String {
    match (expr, value) {
        (
            Expr::Literal(Literal::Timestamp { .. })
            | Expr::Cast {
                target: CastTarget::Timestamp,
                ..
            },
            Some(Value::Timestamp(micros)),
        ) if compiled::constant_expr(expr) => {
            alloc::format!("TIMESTAMP'{}'", format_timestamp(*micros))
        }
        (
            Expr::Literal(Literal::Date { .. })
            | Expr::Cast {
                target: CastTarget::Date,
                ..
            },
            Some(Value::Date(days)),
        ) if compiled::constant_expr(expr) => {
            alloc::format!("DATE'{}'", format_date(*days))
        }
        (_, Some(Value::Time(time))) if compiled::constant_expr(expr) => {
            alloc::format!("TIME'{}'", format_time(*time))
        }
        (Expr::Column(c), _)
            if let Some(table) = c.qualifier.as_deref().or(ctx.table_alias)
                && let Some(engine) = ctx.engine =>
        {
            use crate::show::column_text::name as mysql_quote;
            let db = mysql_quote(&engine.mysql_schema_name());
            let table = mysql_quote(table);
            let col = mysql_quote(&c.name);
            alloc::format!("{db}.{table}.{col}")
        }
        _ => pretty_expr_mysql(expr),
    }
}
