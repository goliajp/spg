//! Which keys an index-order walk visits, in order.

use alloc::boxed::Box;

use spg_sql::ast::Expr;
use spg_storage::posting::PostingList;
use spg_storage::{ColumnSchema, Index, IndexKey, Table};

pub(super) type Walk<'a> = Box<dyn Iterator<Item = &'a PostingList> + 'a>;

/// The posting lists of `index` an ordered walk over `order_pos` reads:
/// a key prefix the statement binds, else the WHERE's bounds on the
/// order column, else the whole tree. The flag says whether rows with a
/// NULL key can still pass: no bound on the column is true of a NULL.
#[allow(clippy::too_many_arguments)]
pub(super) fn walk<'a>(
    index: &'a Index,
    table: &Table,
    prefix: Option<&'a [IndexKey]>,
    where_: Option<&Expr>,
    cols: &[ColumnSchema],
    alias: &str,
    mysql: bool,
    order_pos: usize,
    desc: bool,
) -> (Walk<'a>, bool) {
    if let Some(p) = prefix {
        let it: Option<Walk<'a>> = if desc {
            index
                .iter_prefix_desc(p)
                .map(|it| Box::new(it.map(|(_, l)| l)) as Walk<'a>)
        } else {
            index
                .iter_prefix_asc(p)
                .map(|it| Box::new(it.map(|(_, l)| l)) as Walk<'a>)
        };
        if let Some(it) = it {
            return (it, true);
        }
    } else if let Some((lo, hi)) = where_
        .filter(|_| table.index_key_follows_column(index))
        .and_then(|w| {
            crate::index_access::walk_bounds(w, cols, alias, mysql, table.db_collation(), order_pos)
        })
        && let Some(it) = index.iter_range(lo, hi, desc)
    {
        return (Box::new(it.map(|(_, l)| l)), false);
    }
    let all: Walk<'a> = if desc {
        Box::new(index.iter_desc().map(|(_, l)| l))
    } else {
        Box::new(index.iter_asc().map(|(_, l)| l))
    };
    (all, true)
}
