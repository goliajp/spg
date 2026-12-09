//! What a FROM item's whole row is a record of: its relation's row type,
//! or none for a derived table, a VALUES list or a CTE, whatever name it
//! goes by. The name alone does not say: `FROM (…) a` is no row of a type
//! `a`, `FROM t x` is a row of `t`.

use alloc::string::String;

use spg_sql::ast::{ColumnName, FromItemKind, SelectStatement};
use spg_storage::Catalog;

/// What a whole-row reference gives.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ItemRow {
    /// A row of the row type keyed so.
    Typed(String),
    /// A row of no type.
    Anonymous,
}

/// Whether `c`, unqualified in `sub` and no column of it, names a whole row
/// of no type: `sub`'s FROM item of the name that is a derived table, a
/// VALUES list, a CTE (of `sub` or of an enclosing statement) or a
/// statement's own table.
pub(crate) fn of_no_type(sub: &SelectStatement, c: &ColumnName, cat: &Catalog) -> bool {
    let own = crate::subquery::inner_scope_column_names(sub, cat);
    if c.qualifier.is_some() || own.is_some_and(|own| own.contains(&c.name)) {
        return false;
    }
    let untyped = |w: &str| relation(cat, w) == ItemRow::Anonymous;
    let Some((t, _, written)) = super::from_items(sub).find(|(_, name, _)| *name == c.name) else {
        return false;
    };
    match t.kind() {
        FromItemKind::Subquery => true,
        FromItemKind::Relation if crate::cte_namesakes::is_marked(&t.name) => false,
        FromItemKind::Relation => written.is_none_or(|w| untyped(&w)),
        _ => false,
    }
}

/// The row of the relation written `w`: a CTE the statement installed
/// under a relation's name is a statement's own table, of no type; a
/// temporary table, numbered as one too, is not. The relation's own row
/// type wins over a composite type of the same name earlier on the search
/// path: `FROM ct` reads the relation `ct`, never the type.
pub(super) fn relation(cat: &Catalog, w: &str) -> ItemRow {
    let temporary =
        |k: &str| crate::Engine::temp_session_of(spg_sql::namespace::bare_of(k)).is_some();
    match crate::system_catalog::row_types::row_type_key(cat, w) {
        Some(k) if cat.is_statement_table(&k) && !temporary(&k) => ItemRow::Anonymous,
        Some(k) => ItemRow::Typed(k),
        None => crate::record_array::source::named_row_type(cat, w)
            .map_or(ItemRow::Anonymous, ItemRow::Typed),
    }
}
