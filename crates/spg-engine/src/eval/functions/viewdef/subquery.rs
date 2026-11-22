//! A subquery of a view's expression, laid out as a query of its own.

use alloc::string::String;

/// A subquery of a view's expression laid out as a query of its own, from
/// ` SELECT` on and without the `;`, a `?column?` left unwritten.
pub(crate) fn sub_select_text(
    s: &spg_sql::ast::SelectStatement,
    cat: &spg_storage::Catalog,
    qualify_in: Option<&spg_storage::Catalog>,
    pretty: bool,
) -> Option<String> {
    let mut stmt = s.clone();
    if !stmt.unions.is_empty() || !stmt.ctes.is_empty() {
        return None;
    }
    super::qualify_columns::resolve_output_names(&mut stmt, cat);
    let text = super::select_text(&stmt, Some(cat), qualify_in, pretty, (None, true))?;
    Some(alloc::format!(
        "{text}{}{}",
        super::order_by_text(&stmt),
        super::row_count_text(&stmt)
    ))
}
