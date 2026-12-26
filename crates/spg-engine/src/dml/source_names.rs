//! The names an `UPDATE … FROM` or a `DELETE … USING` wrote its sources by.
//! The list is kept beside the subqueries it was lowered to, and columns
//! written without a source's name are looked up through it.

use alloc::collections::BTreeSet;
use alloc::string::String;

use spg_sql::ast::{SelectStatement, UpdateFromSources};

/// The relations the list reads.
pub(super) fn collect(src: Option<&UpdateFromSources>, into: &mut BTreeSet<String>) {
    let Some(src) = src else {
        return;
    };
    let list = SelectStatement {
        from: Some(src.from.clone()),
        where_: src.sub_where.clone(),
        ..SelectStatement::default()
    };
    crate::acl::collect_read_tables(&list, into);
}
