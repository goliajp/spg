//! The columns of a WITH query.

use alloc::vec::Vec;

use spg_sql::ast::{Cte, CteBody};
use spg_storage::{Catalog, ColumnSchema};

use super::{Typing, describe_select_columns, dml_returning_columns};

pub(crate) fn with_query_columns(
    cte: &Cte,
    catalog: &Catalog,
    typing: Typing,
    depth: usize,
) -> Option<Vec<ColumnSchema>> {
    // a data-modifying CTE is described by its RETURNING list, as the statement alone is
    let mut cols = match &cte.body {
        CteBody::Select(body) => describe_select_columns(body, catalog, typing, &[], depth + 1),
        CteBody::Insert(i) => {
            dml_returning_columns(&i.table, i.returning.as_ref()?, catalog, typing)
        }
        CteBody::Update(u) => {
            dml_returning_columns(&u.table, u.returning.as_ref()?, catalog, typing)
        }
        CteBody::Delete(d) => {
            dml_returning_columns(&d.table, d.returning.as_ref()?, catalog, typing)
        }
        // MERGE RETURNING may project merge_action() and both aliases; that shape has no
        // describe path yet, and a wrong answer here is worse than NoData.
        CteBody::Merge(_) => return None,
    };
    if cols.is_empty() {
        return None;
    }
    // `WITH name(a, b, c)` renames positionally.
    if cte.column_overrides.len() == cols.len() {
        for (slot, name) in cols.iter_mut().zip(&cte.column_overrides) {
            slot.name.clone_from(name);
        }
    }
    Some(cols)
}
