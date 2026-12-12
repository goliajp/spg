//! The expressions a table keeps (a column's default, a generated column,
//! a CHECK, an index's expression and predicate, and a domain's, a
//! policy's and a trigger's) name the user functions, types, operators and
//! collations the search path reached when they were made, as a view does
//! and as PostgreSQL 18.6 does: a later path, or a namesake made
//! in a schema ahead on it, changes nothing. They are stored bound to their
//! schemas, and shown bare where the session's path reaches the same one.

use spg_sql::ast::{
    AlterDomainAction, AlterTableTarget, ColumnDef, Expr, Statement, TableConstraint,
};
use spg_storage::{Catalog, ColumnSchema};

use super::{view_collations, view_operators, view_routines};

/// Bind what each expression `e` and its subqueries name.
pub(crate) fn bind_expr(e: &mut Expr, cat: &Catalog) {
    walk(e, &mut |n| {
        view_routines::bind_node(n, cat);
        view_operators::bind_node(n, cat, &[]);
        bind_collation(n, cat);
    });
}

/// A bare user collation name bound to the schema the path found it in.
fn bind_collation(n: &mut Expr, cat: &Catalog) {
    if let Expr::Collate { collation, .. } = n
        && !spg_sql::namespace::is_qualified(collation)
        && let Some(key) = view_collations::reached(cat, collation)
    {
        *collation = spg_sql::namespace::written_key(&key);
    }
}

/// Write each bound name of `e` bare where `cat`'s path reaches it, and
/// what an extension brings with its schema where the path does not;
/// `cols` are the columns `e` reads.
pub(crate) fn write_expr_for_path(e: &mut Expr, cat: &Catalog, cols: &[ColumnSchema]) {
    walk(e, &mut |n| {
        view_routines::write_node(n, cat);
        if let Expr::FunctionCall { name, args, .. } = n {
            crate::default_text::user_call_args::write_call(name, args, cols, cat);
        }
        view_operators::write_node(n, cat, cols);
        super::extension_names::write_node(n, cat, cols);
        if let Expr::Collate { collation, .. } = n {
            view_collations::write_collation_for_path(collation, cat);
        }
    });
}

fn walk(e: &mut Expr, f: &mut dyn FnMut(&mut Expr)) {
    let f = core::cell::RefCell::new(f);
    let Ok(()) = e.for_each_node_mut::<core::convert::Infallible>(
        &mut |n| {
            (*f.borrow_mut())(n);
            Ok(())
        },
        &mut |sub| {
            view_routines::each_node(sub, &mut |n| (*f.borrow_mut())(n));
            Ok(())
        },
    );
}

/// Bind the expressions a statement stores: a table's, an index's, a
/// domain's, a policy's and a trigger's WHEN.
pub(crate) fn bind_ddl(stmt: &mut Statement, cat: &Catalog) {
    let mut bind = |e: &mut Expr| bind_expr(e, cat);
    match stmt {
        Statement::CreateTable(s) => {
            for c in &mut s.columns {
                column(c, &mut bind);
            }
            for t in &mut s.table_constraints {
                constraint(t, &mut bind);
            }
        }
        Statement::AlterTable(s) => {
            for t in &mut s.targets {
                match t {
                    AlterTableTarget::AddColumn { column: c, .. } => column(c, &mut bind),
                    AlterTableTarget::ModifyColumn(c) => column(&mut c.definition, &mut bind),
                    AlterTableTarget::AddTableConstraint { constraint: t, .. } => {
                        constraint(t, &mut bind);
                    }
                    AlterTableTarget::AlterColumnSetDefault { default_expr, .. } => {
                        bind(default_expr);
                    }
                    _ => {}
                }
            }
        }
        Statement::CreateDomain(d) => {
            let value = domain_value(crate::conversions::column_type_to_data_type(d.base_type));
            for e in d.default.iter_mut().chain(d.checks.iter_mut()) {
                bind_shadowing_expr(e, &value, cat);
                bind(e);
            }
        }
        Statement::AlterDomain {
            name,
            action:
                AlterDomainAction::AddConstraint { check: e, .. } | AlterDomainAction::SetDefault(e),
        } => {
            let base = cat
                .typename_key(name)
                .and_then(|k| cat.domain_types().get(&k));
            if let Some(d) = base {
                bind_shadowing_expr(e, &domain_value(d.base_type), cat);
            }
            bind(e);
        }
        Statement::CreatePolicy(p) => {
            for e in p.using.iter_mut().chain(p.with_check.as_mut()) {
                bind(e);
            }
        }
        Statement::AlterPolicy(p) => {
            for e in p.using.iter_mut().chain(p.with_check.as_mut()) {
                bind(e);
            }
        }
        Statement::CreateTrigger(t) => {
            if let Some(e) = &mut t.when_condition {
                bind(e);
            }
        }
        Statement::CreateIndex(s) => {
            let exprs = s
                .expression
                .iter_mut()
                .chain(s.extra_expressions.iter_mut().flatten());
            for e in exprs.chain(s.partial_predicate.as_mut()) {
                bind(e);
            }
        }
        _ => {}
    }
}

/// A domain's `VALUE`, of its base type `ty`.
fn domain_value(ty: spg_storage::DataType) -> [ColumnSchema; 1] {
    [ColumnSchema::new("value", ty, true)]
}

/// Each call in `e` that reaches a user function by a name a built-in has
/// too, bound to it, its arguments typed by `cols`.
pub(crate) fn bind_shadowing_expr(e: &mut Expr, cols: &[ColumnSchema], cat: &Catalog) {
    walk(e, &mut |n| {
        if let Expr::FunctionCall { name, args, syntax } = n
            && syntax.is_written()
        {
            crate::default_text::user_call_args::bind_shadowing_call(name, args, cols, cat);
        }
    });
}

fn column(c: &mut ColumnDef, bind: &mut dyn FnMut(&mut Expr)) {
    let generated = c.generated_stored_expr.as_deref_mut();
    for e in c
        .default
        .iter_mut()
        .chain(c.check.as_mut())
        .chain(generated)
    {
        bind(e);
    }
}

fn constraint(t: &mut TableConstraint, bind: &mut dyn FnMut(&mut Expr)) {
    if let TableConstraint::Check { expr, .. } = t {
        bind(expr);
    }
}

/// Stored text `src`, in an older release's spelling or this one's, with
/// its bound names written for `cat`'s path.
pub(crate) fn stored_for_path<'a>(
    cat: &Catalog,
    src: &'a str,
    cols: &[ColumnSchema],
) -> alloc::borrow::Cow<'a, str> {
    let s = super::older_spelling::stored_text(cat, src);
    match shown_for_path(&s, cat, cols) {
        Some(shown) => alloc::borrow::Cow::Owned(shown),
        None => s,
    }
}

/// Stored text `src` with its bound names written for `cat`'s path, for a
/// renderer that reads it again; `None` when that changes nothing.
pub(crate) fn shown_for_path(
    src: &str,
    cat: &Catalog,
    cols: &[ColumnSchema],
) -> Option<alloc::string::String> {
    let mut e = spg_sql::parser::parse_expression(src).ok()?;
    let bound = e.clone();
    write_expr_for_path(&mut e, cat, cols);
    (e != bound).then(|| alloc::string::ToString::to_string(&e))
}

/// A domain's default as `pg_get_expr` writes it under the session's search path.
pub(crate) fn domain_default(
    cat: &Catalog,
    d: &spg_storage::DomainDef,
) -> Option<alloc::string::String> {
    let col = ColumnSchema::new("", d.base_type, true);
    let text = default_for_path(cat, &col, d.default.as_deref()?);
    Some(text.into_owned())
}

/// A default as `pg_get_expr` writes it under the session's search path:
/// a cast to a type made here at its end names that type bare where the
/// path finds that very type, else with its schema. Stored, the default
/// names the type as it was found when the column was made.
pub(crate) fn default_for_path<'t>(
    cat: &spg_storage::Catalog,
    col: &ColumnSchema,
    txt: &'t str,
) -> alloc::borrow::Cow<'t, str> {
    // what it was bound to, bare where the path reaches it; once, as the
    // deparse writes `public`'s objects bare again
    if let Ok(mut e) = spg_sql::parser::parse_expression(txt) {
        // a row cast's fields take their types from the row type
        if let spg_sql::ast::Expr::Cast { expr, .. } = &e
            && matches!(&**expr, spg_sql::ast::Expr::FunctionCall { name, .. } if name.eq_ignore_ascii_case("row"))
            && let Some(t) =
                crate::catalog_deparse::predicate_text_view(txt, &[], None, false, Some(cat))
        {
            return alloc::borrow::Cow::Owned(t);
        }
        // an older release kept a collated default as written, `'d' COLLATE c`,
        // which a restore would read as the column's own COLLATE
        let collated = matches!(e, spg_sql::ast::Expr::Collate { .. });
        let bound = e.clone();
        write_expr_for_path(&mut e, cat, &[]);
        if (collated || e != bound)
            && let Some(t) = crate::default_text::deparse_default(&e, col.ty)
        {
            return alloc::borrow::Cow::Owned(trailing_cast_for_path(cat, &t).into_owned());
        }
    }
    trailing_cast_for_path(cat, txt)
}

/// `txt` with a cast to a type made here at its end written for the path.
fn trailing_cast_for_path<'t>(
    cat: &spg_storage::Catalog,
    txt: &'t str,
) -> alloc::borrow::Cow<'t, str> {
    use spg_sql::namespace::{bare_of, schema_of, written_key_from_text};
    let Some((literal, named)) = txt.rsplit_once("::") else {
        return alloc::borrow::Cow::Borrowed(txt);
    };
    // an array of a type made here is held under the parser's `_array` name
    let (base, array) = (named
        .strip_suffix("[]")
        .or_else(|| named.strip_suffix("_array")))
    .map_or((named, ""), |b| (b, "[]"));
    if let Some(shown) = crate::system_catalog::extension_types::shown_for_written(cat, base) {
        return alloc::borrow::Cow::Owned(alloc::format!("{literal}::{shown}{array}"));
    }
    let key = written_key_from_text(base);
    let made = cat.enum_types().contains_key(&key)
        || cat.domain_types().contains_key(&key)
        || cat.composite_types().contains_key(&key)
        || cat.range_type_of(&key).is_some();
    if !made || base.contains(['(', ')', ' ', '[']) {
        return alloc::borrow::Cow::Borrowed(txt);
    }
    let q = crate::eval::strings::pg_quote_ident;
    let bare = bare_of(&key);
    let reached = crate::conversions::regtype_name_to_oid(bare).is_none()
        // the stored key is the type, in this database's own key form
        && cat.typename_key(bare).as_deref() == Some(cat.in_this_database(&key).as_ref());
    alloc::borrow::Cow::Owned(if reached {
        alloc::format!("{literal}::{}{array}", q(bare))
    } else {
        alloc::format!("{literal}::{}.{}{array}", q(schema_of(&key)), q(bare))
    })
}
