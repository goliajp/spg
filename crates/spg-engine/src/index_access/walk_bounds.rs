//! Ordered walks of a B-tree: whether one gives a column's order, and
//! the part of the tree it has to visit.

use alloc::vec::Vec;
use core::ops::Bound;

use spg_sql::ast::Expr;
use spg_storage::{ColumnSchema, IndexKey};

/// The bounds the WHERE's top-level conjuncts put on column `col`, in the
/// key space of that column's single-column B-tree, or `None` when they
/// put none. Every other conjunct still runs on the rows the walk yields,
/// so these only narrow it; a NULL key satisfies none of them.
pub(crate) fn walk_bounds(
    where_expr: &Expr,
    schema_cols: &[ColumnSchema],
    table_alias: &str,
    mysql: bool,
    db_coll: &str,
    col: usize,
) -> Option<(Bound<IndexKey>, Bound<IndexKey>)> {
    let mut out = Vec::new();
    super::collect_range_bounds(
        where_expr,
        schema_cols,
        table_alias,
        &mut out,
        mysql,
        db_coll,
    );
    out.into_iter()
        .find(|(c, ..)| *c == col)
        .map(|(_, lo, hi)| (lo, hi))
}

/// Does walking `col`'s B-tree give the order an ORDER BY on `col` asks
/// for? Its keys sort by bytes, or by ICU sort key for a locale-collated
/// column. An enum sorts by its declaration order, which neither is:
/// `ORDER BY m LIMIT 5` over `('sad', 'ok', 'happy', 'aaa')` returned
/// `aaa` first.
pub(crate) fn walk_gives_column_order(col: &ColumnSchema, db_coll: &str, mysql: bool) -> bool {
    col.user_enum_type.is_none()
        && (super::collated_column(col, db_coll).is_some()
            || crate::collate::column_key_is_bytewise(col, mysql))
}
