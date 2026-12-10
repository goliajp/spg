//! The types a prepared statement's result has, as `pg_prepared_statements`
//! reports them.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Statement;
use spg_storage::ColumnSchema;

/// The result columns' types as regtype names, a bare `$n` by the type it
/// was declared with; none for a statement that returns no rows (an INSERT
/// without RETURNING).
pub(crate) fn result_types(
    body: &Statement,
    result: &[ColumnSchema],
    declared: &[String],
) -> Option<Vec<(i64, String)>> {
    let returns = match body {
        Statement::Select(_) => true,
        Statement::Insert(i) => i.returning.is_some(),
        Statement::Update(u) => u.returning.is_some(),
        Statement::Delete(d) => d.returning.is_some(),
        _ => !result.is_empty(),
    };
    // the declared type of an output that is a parameter itself
    let parameter = |i: usize| {
        use spg_sql::ast::{Expr, SelectItem};
        let Statement::Select(s) = body else {
            return None;
        };
        let Some(SelectItem::Expr {
            expr: Expr::Placeholder(n),
            ..
        }) = s.items.get(i)
        else {
            return None;
        };
        let name = declared.get(usize::from(*n).checked_sub(1)?)?;
        crate::conversions::type_name_to_data_type(name)
    };
    returns.then(|| {
        (result.iter().enumerate())
            .map(|(i, c)| {
                let ty = parameter(i).unwrap_or(c.ty);
                let oid = crate::system_catalog::pg_type_oid(ty);
                let name = crate::conversions::regtype_oid_to_name(oid).map_or_else(
                    || crate::conversions::pg_type_name_for_error(ty),
                    String::from,
                );
                (oid, name)
            })
            .collect()
    })
}
