//! The element type `unnest` of a user type's array gives in the select list.

use spg_storage::{Catalog, ColumnSchema};

/// The user type an element of `unnest(c)` is, `c` a column of an array of
/// an enum, a domain or a range type: named on the slot column `col` that
/// holds the elements, as the array column names it.
pub(crate) fn unnested(
    node: &spg_sql::ast::Expr,
    columns: &[ColumnSchema],
    cat: Option<&Catalog>,
    col: &mut ColumnSchema,
) {
    let spg_sql::ast::Expr::FunctionCall { name, args, .. } = node else {
        return;
    };
    // an element of an array of rows is a row of the array's row type
    use crate::column_type::anon_record::{Of, of};
    if name.eq_ignore_ascii_case("unnest")
        && let Some((Of::Type(key), false)) = of(cat, node, columns)
    {
        col.user_composite_type = Some(key);
        return;
    }
    let [spg_sql::ast::Expr::Column(c)] = args.as_slice() else {
        return;
    };
    let Some(src) = columns.iter().find(|s| s.name == c.name) else {
        return;
    };
    if !name.eq_ignore_ascii_case("unnest")
        || cat
            .and_then(|cat| super::column_user_type(cat, src))
            .is_none_or(|(_, array)| !array)
    {
        return;
    }
    col.user_enum_type.clone_from(&src.user_enum_type);
    col.user_domain_type.clone_from(&src.user_domain_type);
    col.user_range_type.clone_from(&src.user_range_type);
}
