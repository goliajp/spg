//! A function in a view's FROM as PostgreSQL 18.6's deparse writes it: the
//! call, `WITH ORDINALITY` where written, and its alias with every column
//! named (`generate_series(1, 3) g(g)`, `jsonb_each(…) e(key, value)`), a
//! call that reads an earlier item `LATERAL`.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, TableRef};
use spg_storage::Catalog;

/// Whether `r` is a function item [`text`] writes, one whose columns are
/// known by name (a user's function is not, yet).
pub(super) fn is_function_item(r: &TableRef) -> bool {
    crate::table_fn_shape::function_item(r)
        .is_some_and(|(f, _)| crate::table_fn_shape::item_columns(f).is_some())
}

/// `r` written as PostgreSQL writes a function item; `None` for another item.
pub(super) fn text(
    r: &TableRef,
    cat: &Catalog,
    qualify_in: Option<&Catalog>,
    pretty: bool,
) -> Option<String> {
    let (item, lateral) = crate::table_fn_shape::function_item(r)?;
    let (name, mut args) = if let Some(args) = item.written_string_to_table_args() {
        let name = "string_to_table";
        (
            String::from(name),
            super::rows_from::literal_casts(name, args),
        )
    } else {
        crate::table_fn_shape::call(item)?
    };
    // a constant the each family reads is of its one parameter's type
    let param = match name.to_ascii_lowercase().as_str() {
        "jsonb_each" | "jsonb_each_text" => Some(spg_sql::ast::CastTarget::Jsonb),
        "json_each" | "json_each_text" => Some(spg_sql::ast::CastTarget::Json),
        _ => None,
    };
    if let (Some(target), [arg @ Expr::Literal(spg_sql::ast::Literal::String(_))]) =
        (param, args.as_mut_slice())
    {
        *arg = Expr::Cast {
            expr: alloc::boxed::Box::new(arg.clone()),
            target,
        };
    }
    let call_expr = Expr::FunctionCall {
        name: name.clone(),
        args,
        syntax: spg_sql::ast::CallSyntax::Written,
    };
    let src = alloc::format!("{call_expr}");
    let shown =
        crate::catalog_deparse::predicate_text_view(&src, &[], qualify_in, pretty, Some(cat))?;
    let alias = item
        .alias
        .clone()
        .unwrap_or_else(|| String::from(spg_sql::namespace::bare_of(&name)));
    let columns = crate::table_fn_shape::item_columns_in(cat, item)?;
    let mut quoted: Vec<String> = columns
        .iter()
        .map(|c| spg_sql::keywords::quote(c))
        .collect();
    // a column definition list keeps its types
    for (q, (_, ty)) in quoted.iter_mut().zip(&item.column_defs) {
        q.push(' ');
        q.push_str(&crate::catalog_deparse::casts::canonical(ty));
    }
    Some(alloc::format!(
        "{}{shown}{} {}({})",
        if lateral { "LATERAL " } else { "" },
        if item.with_ordinality {
            " WITH ORDINALITY"
        } else {
            ""
        },
        spg_sql::keywords::quote(&alias),
        quoted.join(", ")
    ))
}
