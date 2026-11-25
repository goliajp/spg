//! The collation a select item's output column has, as a view's
//! `pg_attribute.attcollation` reports it: what the expression derives from
//! the columns it reads and the domains it casts to, a column's own for a
//! column. A collation made here is carried by its OID, as two of them may be
//! performed by the same name. Under MySQL an expression has none.

use alloc::string::{String, ToString};

use spg_sql::ast::Expr;
use spg_storage::{Catalog, ColumnSchema};

/// What stands for a made collation's OID while a derivation runs.
const MADE: char = '\u{1}';

pub(super) fn of(
    expr: &Expr,
    cols: &[ColumnSchema],
    cat: &Catalog,
    typing: crate::describe_sample::Typing,
) -> (Option<String>, Option<u32>) {
    let mysql = matches!(
        typing,
        crate::describe_sample::Typing::Evaluated(crate::describe_sample::Dialect::MySql)
    );
    if mysql {
        return (None, None);
    }
    let own = |c: &spg_sql::ast::ColumnName| {
        let col = super::columns::column(cols, c)?;
        match col.collation_oid {
            Some(oid) => Some(alloc::format!("{MADE}{oid}")),
            None => col.collation_name.clone(),
        }
    };
    let cast_to = crate::ddl::domain_type::cast_to(Some(cat));
    let derived = crate::collate_derive::derive_in(expr, &own, &cast_to);
    let Some(name) = derived.name() else {
        return (None, None);
    };
    match name.strip_prefix(MADE).and_then(|o| o.parse::<u32>().ok()) {
        Some(oid) => {
            let made = cols.iter().find(|c| c.collation_oid == Some(oid));
            (made.and_then(|c| c.collation_name.clone()), Some(oid))
        }
        None => (Some(name.to_string()), None),
    }
}
