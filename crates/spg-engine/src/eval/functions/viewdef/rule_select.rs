//! A rule action's SELECT as PostgreSQL lays it out: as a view's, save that
//! every column is qualified (the rule's `new` and `old` are relations of
//! the query too) and no `;` ends it.

use alloc::string::String;

use super::{
    locking_text, order_by_text, qualify_columns, row_count_text, select_text, set_operation_text,
    unique_aliases,
};

/// `body`, a SELECT, laid out; `quals` is the catalog when the path leaves
/// `public` out; an INSERT's source is a subquery, whose `?column?` goes
/// unwritten. `None` for a shape not laid out.
pub(crate) fn rule_select_text(
    body: &str,
    cat: &spg_storage::Catalog,
    quals: Option<&spg_storage::Catalog>,
    in_subquery: bool,
) -> Option<String> {
    let Ok(spg_sql::ast::Statement::Select(mut stmt)) =
        spg_sql::parser::parse_stored_statement(body)
    else {
        return None;
    };
    if !stmt.ctes.is_empty() {
        return None;
    }
    unique_aliases::unique_aliases(&mut stmt);
    qualify_columns::qualify_subqueries(&mut stmt, cat);
    // columns by the names written, before the path qualifies any relation
    if stmt.unions.is_empty() {
        qualify_columns::resolve_output_names(&mut stmt, cat);
        qualify_columns::qualify_columns(&mut stmt, cat);
    }
    match quals {
        Some(cat) => crate::qualify::qualify_select(&mut stmt, cat, &[]),
        None => crate::qualify::write_relations_for_path(&mut stmt, cat, false),
    }
    crate::ddl::ts_config_binding::write_configs_for_path(&mut stmt, cat);
    crate::ddl::view_routines::write_routines_for_path(&mut stmt, cat);
    let text = if stmt.unions.is_empty() {
        select_text(&stmt, Some(cat), quals, false, (None, in_subquery))
    } else {
        set_operation_text(&stmt, Some(cat), quals, false)
    }?;
    Some(alloc::format!(
        "{text}{}{}{}",
        order_by_text(&stmt),
        row_count_text(&stmt),
        locking_text(&stmt)
    ))
}
