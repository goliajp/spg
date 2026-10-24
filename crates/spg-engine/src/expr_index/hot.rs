//! Which UPDATE is PostgreSQL's heap-only one: it changes no column an
//! index reads, and the version it replaces enters no index built after.

use alloc::vec::Vec;
use spg_storage::{Table, Value};

/// The columns an index of `table` reads, by key, INCLUDE, expression or
/// predicate: an UPDATE that changes none of them is PostgreSQL's
/// heap-only one, whose replaced version no new index keys.
pub(crate) fn indexed_columns(table: &Table) -> Vec<usize> {
    let schema = table.schema();
    let mut cols = Vec::new();
    for idx in table.indices() {
        // an expression index is anchored on a column it need not read
        if idx.expression.is_none() {
            cols.push(idx.column_position);
        }
        cols.extend(&idx.extra_column_positions);
        cols.extend(&idx.included_columns);
        let sources = (idx.expression.iter())
            .chain(idx.extra_expressions.iter().flatten())
            .chain(&idx.partial_predicate);
        for src in sources {
            let e =
                spg_sql::parser::parse_expression(src).expect("a stored index expression parses");
            crate::describe::walk_expr(&e, &mut |n| {
                if let spg_sql::ast::Expr::Column(c) = n
                    && let Some(p) = schema.column_position(&c.name)
                {
                    cols.push(p);
                }
            });
        }
    }
    cols
}

/// Whether an UPDATE from `old` to `new` leaves every one of `indexed` as it was.
pub(crate) fn heap_only(indexed: &[usize], old: &[Value<'_>], new: &[Value<'_>]) -> bool {
    indexed.iter().all(|&c| old.get(c) == new.get(c))
}
