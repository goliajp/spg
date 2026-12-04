//! Ordered walks of a B-tree: whether one gives a column's order, and
//! the part of the tree it has to visit.

use alloc::vec::Vec;
use core::ops::Bound;

use spg_sql::ast::Expr;
use spg_storage::{ColumnSchema, DataType, IndexKey};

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
        && every_value_is_keyed(col.ty)
        && (super::collated_column(col, db_coll).is_some()
            || crate::collate::column_key_is_bytewise(col, mysql))
}

/// Does walking a composite B-tree give `col`'s order? A composite key is
/// a tuple of raw cells, which orders text by bytes: a column compared by a
/// locale came out `A, B, a` from an `(a, b)` index where PG gives `a, A, b`.
pub(crate) fn composite_order(col: &ColumnSchema, db_coll: &str, mysql: bool) -> bool {
    walk_gives_column_order(col, db_coll, mysql) && super::collated_column(col, db_coll).is_none()
}

/// Whether every non-NULL value a column of type `ty` holds has a B-tree
/// key. A value without one is not in the tree at all, so a walk never
/// reaches its row: an index on a composite, jsonb, array, float or inet
/// column made `ORDER BY` over it return only the NULL rows. The list is
/// the types whose stored values `IndexKey::from_value` keys; a type left
/// off it is sorted instead, which is slower but never short.
fn every_value_is_keyed(ty: DataType) -> bool {
    matches!(
        ty,
        DataType::SmallInt
            | DataType::Int
            | DataType::BigInt
            | DataType::Oid
            | DataType::Numeric { .. }
            | DataType::Text
            | DataType::Varchar(_)
            | DataType::Char(_)
            | DataType::Name
            | DataType::Bool
            | DataType::Bytes
            | DataType::Uuid
            | DataType::Date
            | DataType::Time
            | DataType::TimeTz
            | DataType::Timestamp
            | DataType::Timestamptz
            | DataType::Year
            | DataType::Money
    )
}

/// The B-tree an ORDER BY key on column `pos` can walk for its order: the
/// column's own (or a composite leading on it, when its keys order alike) when the key's `COLLATE`, if
/// any, orders as the column does; otherwise a filled single-column index
/// whose key declares a collation that orders as the `COLLATE` asks. `None`
/// when no index gives that order, which leaves the sort.
pub(crate) fn order_walk_index<'t>(
    table: &'t spg_storage::Table,
    pos: usize,
    written: Option<&str>,
) -> Option<&'t spg_storage::Index> {
    use spg_storage::{IndexKind, collations_order_alike as alike};
    let col = table.schema().columns.get(pos)?;
    let db = table.db_collation();
    let column = crate::collate::column_implicit_collation(col);
    let column = column.as_deref().unwrap_or(db);
    let asked = written.map(|w| crate::collate::names::performed(w).into_owned());
    let asked = asked.map(|w| {
        if w.eq_ignore_ascii_case("default") {
            db.into()
        } else {
            w
        }
    });
    match asked {
        Some(w) if !alike(&w, column) => table.indices().iter().find(|i| {
            i.column_position == pos
                && i.partial_predicate.is_none()
                && !table.index_key_follows_column(i)
                && table.index_collation(i).is_some_and(|k| alike(k, &w))
                && table.expr_index_is_complete(&i.name)
        }),
        _ => (table.index_on(pos))
            .filter(|i| matches!(i.kind, IndexKind::BTree(_)) && i.partial_predicate.is_none())
            .or_else(|| {
                table.indices().iter().find(|i| {
                    matches!(i.kind, IndexKind::BTreeMulti(_))
                        && i.column_position == pos
                        && super::collated_column(col, db).is_none()
                        && !i.has_expression_part()
                        && i.partial_predicate.is_none()
                })
            }),
    }
}
