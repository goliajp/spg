//! The type a call of a routine no built-in table describes returns.

use spg_sql::ast::{CallSyntax, Expr};
use spg_storage::{Catalog, ColumnSchema};

use super::ExprShape;

/// The shape of the call `e`.
pub(super) fn call_shape(
    e: &Expr,
    cols: &[ColumnSchema],
    cat: Option<&Catalog>,
) -> Option<ExprShape> {
    let Expr::FunctionCall { name, args, syntax } = e else {
        return None;
    };
    reached_user_shape(name, *syntax, args, cols, cat)
        .or_else(|| {
            let mut sh = super::function_return_shape(name, args, cols, cat)?;
            if sh.name == "?column?" {
                sh.name = super::pg_select_item_name(e, cols);
            }
            Some(sh)
        })
        // a call the map does not know is a user function, typed by its
        // declared return type at any depth (`f() + 1`)
        .or_else(|| user_function_shape(name, *syntax, args.len(), cat))
}

/// The shape of a call whose arguments' declared types reach a user
/// function, a built-in of its name or another overload there or not.
fn reached_user_shape(
    name: &str,
    syntax: CallSyntax,
    args: &[Expr],
    cols: &[ColumnSchema],
    cat: Option<&Catalog>,
) -> Option<ExprShape> {
    let cat = cat.filter(|_| syntax == CallSyntax::Written)?;
    let def = crate::default_text::user_call_args::reached_over(cat, name, args, cols)?;
    declared_shape(name, &def.returns)
}

/// Whether a call in `e` reaches a user function by its arguments'
/// declared types.
pub(super) fn calls_user_function(e: &Expr, cols: &[ColumnSchema], cat: &Catalog) -> bool {
    let mut found = false;
    super::walk_expr(e, &mut |n| {
        if let Expr::FunctionCall { name, args, syntax } = n {
            found = found
                || *syntax == CallSyntax::Written
                    && crate::default_text::user_call_args::reached_over(cat, name, args, cols)
                        .is_some();
        }
    });
    found
}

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
    declared_shape(name, &declared)
}

pub(super) fn declared_shape(name: &str, declared: &str) -> Option<ExprShape> {
    let declared = declared.trim();
    let lower = declared.to_ascii_lowercase();
    // in a target list a set of a scalar type is a column of that type
    if let Some(elem) = lower.strip_prefix("setof ") {
        return declared_shape(name, &declared[declared.len() - elem.len()..]);
    }
    if lower.starts_with("table") {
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
