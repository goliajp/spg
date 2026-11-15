//! A call that passes its variadic arguments as an array (`f(VARIADIC
//! ARRAY[…])`): the array is cast to the variadic parameter's type where
//! its own element type is another, as PostgreSQL's deparse writes it
//! (`VARIADIC (ARRAY[b])::numeric[]`); its elements are the array's own.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr};
use spg_storage::{Catalog, ColumnSchema};

/// The call's `VARIADIC ARRAY[…]` cast where its type is not the
/// parameter's; `false` when the call has no such argument.
pub(crate) fn convert(name: &str, args: &mut [Expr], cols: &[ColumnSchema], cat: &Catalog) -> bool {
    let fixed = args.len().saturating_sub(1);
    let Some(Expr::Variadic(inner)) = args.last_mut() else {
        return false;
    };
    let Expr::Array(elems) = &**inner else {
        return true;
    };
    let takers: Vec<_> = (cat.functions_on_path(name).into_iter())
        .filter(|f| crate::routine_defaults::variadic(f))
        .filter(|f| spg_storage::signature::identity_types(&f.args_repr).len() == fixed + 1)
        .collect();
    let [def] = takers.as_slice() else {
        return true;
    };
    let declared = spg_storage::signature::identity_types(&def.args_repr);
    let Some(param) = declared.last().filter(|t| t.ends_with("[]")) else {
        return true;
    };
    let want = crate::conversions::type_name_to_data_type(param.trim_end_matches("[]"));
    let own = crate::catalog_deparse::element_type(elems, cols);
    if own.as_ref().map(core::mem::discriminant) != want.as_ref().map(core::mem::discriminant) {
        let array = core::mem::replace(&mut **inner, Expr::Array(Vec::new()));
        **inner = Expr::Cast {
            expr: Box::new(array),
            target: CastTarget::Named(String::from(param)),
        };
    }
    true
}
