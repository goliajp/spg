//! The enum a call's value is of: `coalesce`'s, `max`'s and `min`'s
//! argument's, over a window too.

use spg_sql::ast::Expr;
use spg_storage::ColumnSchema;

pub(super) fn of<'e>(e: &'e Expr, columns: &'e [ColumnSchema]) -> Option<&'e str> {
    let (Expr::FunctionCall { name, args, .. } | Expr::WindowFunction { name, args, .. }) = e
    else {
        return None;
    };
    let keeps = ["coalesce", "max", "min"]
        .iter()
        .any(|n| name.eq_ignore_ascii_case(n));
    keeps.then(|| {
        args.iter()
            .find_map(|a| super::expr_enum_type_name(a, columns))
    })?
}
