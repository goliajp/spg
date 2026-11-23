//! A FROM item that calls a user function, described by what the function
//! is declared to return.

use alloc::vec::Vec;

use spg_storage::{ColumnSchema, DataType};

/// A user function's FROM item by what it is declared to return: a row
/// type's fields, else one column of the type, named for the item.
pub(super) fn columns(
    cat: &spg_storage::Catalog,
    t: &spg_sql::ast::TableRef,
    fname: &str,
    returns: &str,
) -> Option<Vec<ColumnSchema>> {
    let r = returns.trim();
    let ty = r.strip_prefix("SETOF ").unwrap_or(r).trim();
    if let Some(comp) = crate::plpgsql::row_types::stored_row_type(cat, ty) {
        let field = |((n, ty), user): (&(alloc::string::String, DataType), &Option<_>)| {
            let mut c = ColumnSchema::new(n.clone(), *ty, true);
            c.user_composite_type.clone_from(user);
            c
        };
        return Some(
            comp.fields
                .iter()
                .zip(&comp.field_user_types)
                .map(field)
                .collect(),
        );
    }
    let dt = crate::conversions::type_name_to_data_type(ty)?;
    let name = (t.unnest_column_aliases.first().cloned())
        .or_else(|| t.alias.clone())
        .unwrap_or_else(|| alloc::string::String::from(fname));
    Some(alloc::vec![ColumnSchema::new(name, dt, true)])
}
