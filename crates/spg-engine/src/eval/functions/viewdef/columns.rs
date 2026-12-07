use alloc::vec::Vec;

/// Every column the FROM's relations bring, for typing a constant.
pub(super) fn viewdef_columns(
    from: &spg_sql::ast::FromClause,
    cat: Option<&spg_storage::Catalog>,
) -> Vec<spg_storage::ColumnSchema> {
    let Some(cat) = cat else { return Vec::new() };
    let mut out: Vec<spg_storage::ColumnSchema> = Vec::new();
    // by the name as the body was bound (a written `public\0t` is stored as `t`),
    // so the empty search path pg_dump sets still finds it
    for r in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
        use spg_sql::namespace::{bare_of, is_qualified, qualified_key, schema_of};
        let key = qualified_key(schema_of(&r.name), bare_of(&r.name));
        if r.written_values && !r.lateral {
            if let Some(cols) = crate::describe::columns::item_columns(cat, r) {
                out.extend_from_slice(&cols);
            }
        } else if let Some(cols) = crate::select::rows_from::columns(r, cat) {
            out.extend(cols);
        } else if let Some(t) = cat.get_written(&key, r.qualified || is_qualified(&r.name)) {
            out.extend(t.schema().columns.iter().cloned());
        } else if let Some(cols) = builtin_columns(&r.name, cat) {
            out.extend(cols);
        }
    }
    out
}

/// A system catalog's or an `information_schema` view's own columns, the latter each typed as
/// the domain PostgreSQL declares it over.
fn builtin_columns(
    name: &str,
    cat: &spg_storage::Catalog,
) -> Option<Vec<spg_storage::ColumnSchema>> {
    // an information_schema view is bound as `__spg_info_<name>`, a catalog as `__spg_<name>`
    if let Some(view) = name.strip_prefix("__spg_info_") {
        return crate::system_catalog::information_schema_columns(view);
    }
    let catalog = name.strip_prefix("__spg_")?;
    crate::system_catalog::catalog_relation_columns(catalog, cat)
}
