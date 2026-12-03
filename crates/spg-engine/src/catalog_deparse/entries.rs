//! The texts a stored expression is read back as: a predicate, in plain
//! or pretty form, a view's expression, a domain's CHECK.

use alloc::format;
use alloc::string::String;

use spg_sql::ast::Expr;
use spg_storage::{ColumnSchema, DataType};

use super::{Ctx, VALUE, render};

/// A generated column's expression as `pg_get_expr` prints it, over the
/// columns of its table `cols`: names as the search path shows them, then
/// deparsed as a CHECK is.
pub(crate) fn generated_text(
    src: &str,
    cols: &[ColumnSchema],
    cat: &spg_storage::Catalog,
) -> String {
    let shown = crate::ddl::stored_names::shown_for_path(src, cat, &[]);
    let src = shown.as_deref().unwrap_or(src);
    predicate_text(src, cols, None).unwrap_or_else(|| String::from(src))
}

/// The catalog form of a stored predicate (`None` unparsed); `qualify_in`: user objects qualified.
pub(crate) fn predicate_text(
    src: &str,
    cols: &[ColumnSchema],
    qualify_in: Option<&spg_storage::Catalog>,
) -> Option<String> {
    predicate_text_in(src, cols, qualify_in, false)
}

/// [`predicate_text`], in PostgreSQL's pretty form when `pretty`.
pub(crate) fn predicate_text_in(
    src: &str,
    cols: &[ColumnSchema],
    qualify_in: Option<&spg_storage::Catalog>,
    pretty: bool,
) -> Option<String> {
    predicate_text_view(src, cols, qualify_in, pretty, None)
}

/// [`predicate_text_in`] of a view over `view`'s relations, its subqueries laid out.
pub(crate) fn predicate_text_view(
    src: &str,
    cols: &[ColumnSchema],
    qualify_in: Option<&spg_storage::Catalog>,
    pretty: bool,
    view: Option<&spg_storage::Catalog>,
) -> Option<String> {
    let mut e = spg_sql::parser::parse_expression(src.trim()).ok()?;
    if let Some(cat) = qualify_in {
        crate::qualify::qualify_expr(&mut e, cat, &[], cols);
    }
    if matches!(e, Expr::Column(_)) {
        return Some(format!("{e}"));
    }
    let ctx = Ctx {
        cols,
        cat: qualify_in,
        pretty,
        domain: false,
        case_depth: core::cell::Cell::new(0),
        view,
    };
    Some(render(&e, &ctx))
}

/// [`predicate_text`] for a domain's CHECK, its column the keyword `VALUE`.
pub(crate) fn domain_check_text(
    src: &str,
    base: DataType,
    qualify_in: Option<&spg_storage::Catalog>,
) -> Option<String> {
    let value = [ColumnSchema::new(VALUE, base, true)];
    let mut e = spg_sql::parser::parse_expression(src.trim()).ok()?;
    if let Some(cat) = qualify_in {
        crate::qualify::qualify_expr(&mut e, cat, &[], &value);
    }
    let Ok(()) = e.for_each_node_mut::<core::convert::Infallible>(
        &mut |node| {
            if let Expr::Column(c) = node
                && c.qualifier.is_none()
                && c.name.eq_ignore_ascii_case(VALUE)
            {
                c.name = String::from(VALUE);
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
    let ctx = Ctx {
        cols: &value,
        cat: qualify_in,
        pretty: false,
        domain: true,
        case_depth: core::cell::Cell::new(0),
        view: None,
    };
    Some(render(&e, &ctx))
}
