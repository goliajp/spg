//! The order `min` and `max` compare their argument in, as an aggregate
//! and over a window alike: an enum's member order, else the collation
//! the argument derives.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::{Catalog, ColumnSchema};

use super::schema_col;

/// The collation `min(arg)` / `max(arg)` compares under: derived as an
/// ORDER BY key's is (`min(x || '')` compares under `x`'s collation), the
/// database's when nothing declares one, and `ABSENT` when two
/// collations conflict.
pub(super) fn collation(
    arg: &Expr,
    schema_cols: &[ColumnSchema],
    catalog: Option<&Catalog>,
    db_collation: Option<&str>,
) -> Option<String> {
    let column = |c: &_| {
        schema_col(schema_cols, c).and_then(|sc| crate::collate_identity::of_column(sc, catalog))
    };
    let domain = crate::ddl::domain_type::cast_to(catalog);
    let derived = crate::collate_derive::derive_in(arg, &column, &domain);
    // nothing lends the argument a collation: comparing two values is refused
    if derived.is_absent() {
        return Some(String::from(crate::collate_derive::ABSENT));
    }
    // a `name` COLUMN takes no database collation: its type's own is `C`.
    // A cast to `name` does not suppress it, as PostgreSQL derives a
    // collation from the inputs and carries it through a cast.
    let arg_is_c = match arg {
        Expr::Column(c) => {
            schema_col(schema_cols, c).is_some_and(|sc| crate::collate::type_collates_as_c(&sc.ty))
        }
        _ => false,
    };
    derived
        .name()
        .map(|n| String::from(crate::collate_identity::performed(n)))
        .or_else(|| (!arg_is_c).then(|| db_collation.map(String::from))?)
        .filter(|n| crate::collate::is_supported(n))
}

/// Over a window, `min` or `max`'s argument's enum labels and collation,
/// which the frame compares values under.
pub(crate) fn of_window_arg(
    arg: &Expr,
    ctx: &crate::eval::EvalContext<'_>,
) -> (Option<Vec<String>>, Option<String>) {
    let labels =
        crate::eval::expr_enum_labels(arg, ctx.columns, ctx.catalog).map(<[String]>::to_vec);
    let db = (ctx.catalog.map(Catalog::db_collation)).filter(|d| !crate::collate::is_byte_wise(d));
    (labels, collation(arg, ctx.columns, ctx.catalog, db))
}
