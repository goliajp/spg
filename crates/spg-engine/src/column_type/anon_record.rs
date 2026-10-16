//! The field types a client is told for an anonymous record, `ROW(...)`.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal};
use spg_storage::{Catalog, ColumnSchema, DataType, OidClass};

/// `unknown`, what a string or NULL constant stays inside a record.
const UNKNOWN: u32 = 705;
/// `record`, an anonymous record nested in another.
pub(crate) const RECORD: u32 = 2249;

/// Each field's type oid and value type, when `expr` is `ROW(...)`.
pub(super) fn fields(
    cat: Option<&Catalog>,
    expr: &Expr,
    cols: &[ColumnSchema],
) -> Option<Vec<(u32, DataType)>> {
    let Expr::FunctionCall { name, args, .. } = expr else {
        return None;
    };
    name.eq_ignore_ascii_case("row")
        .then(|| args.iter().map(|a| field(cat, a, cols)).collect())
}

fn field(cat: Option<&Catalog>, arg: &Expr, cols: &[ColumnSchema]) -> (u32, DataType) {
    match arg {
        Expr::Literal(Literal::String(_) | Literal::Null) => (UNKNOWN, DataType::Text),
        Expr::FunctionCall { name, .. } if name.eq_ignore_ascii_case("row") => {
            (RECORD, DataType::Text)
        }
        _ => {
            let user = super::projected_user_type(cat, arg, cols);
            let ty = user
                .stored_as
                .or_else(|| crate::describe::describe_expr_in(arg, cols, cat).map(|s| s.ty))
                .unwrap_or(DataType::Text);
            let key = user.enum_type.or(user.domain_type).or(user.composite_type);
            let oid = key
                .and_then(|k| cat?.oid_of(OidClass::Type, &k))
                .unwrap_or_else(|| {
                    u32::try_from(crate::system_catalog::pg_type_oid(ty)).unwrap_or(0)
                });
            (oid, ty)
        }
    }
}
