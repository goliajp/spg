//! The type a call of a routine no built-in table describes returns.

use spg_storage::Catalog;

use super::ExprShape;

/// The declared return type of a user aggregate or function, as a shape,
/// or a large-object function's, which no table describes; `None` without a
/// catalog, for no such routine, or for a type this build cannot map (the
/// select-item loop then names a TEXT column). `pg_catalog.f` is no user's.
pub(super) fn user_function_shape(
    name: &str,
    syntax: spg_sql::ast::CallSyntax,
    nargs: usize,
    cat: Option<&Catalog>,
) -> Option<ExprShape> {
    let (cat, user) = (cat?, syntax != spg_sql::ast::CallSyntax::Catalog);
    let declared = match (
        cat.aggregates_on_path(name).first(),
        cat.functions_on_path(name).first(),
    ) {
        (Some(a), _) if user => crate::system_catalog::aggregate_result(cat, a),
        (_, Some(f)) if user => f.returns.clone(),
        _ => crate::writing_calls::large_objects::returns(name, nargs)?.into(),
    };
    let declared = declared.trim();
    let lower = declared.to_ascii_lowercase();
    if lower.starts_with("setof") || lower.starts_with("table") {
        return None;
    }
    // a void column is never NULL: PG sends a zero-length value
    let ty = match lower.as_str() {
        "void" => spg_storage::DataType::Void,
        _ => crate::conversions::type_name_to_data_type(declared)?,
    };
    Some(ExprShape {
        name: spg_sql::namespace::bare_of(name).to_ascii_lowercase(),
        ty,
        nullable: ty != spg_storage::DataType::Void,
    })
}
