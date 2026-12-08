//! The collation an expression has, as `pg_collation_for` names it, and
//! what a `COLLATE` naming nothing is told.

use spg_sql::ast::Expr;
use spg_storage::Value;

use super::{EvalContext, EvalError, find_column_pos, strings};

/// `pg_collation_for(e)`: the collation `e` derives, as a `regcollation`
/// names it; `default` when it derives none, and NULL for an untyped
/// literal, which has no collation at all.
#[inline(never)]
pub(super) fn collation_for(arg: &Expr, ctx: &EvalContext<'_>) -> Value<'static> {
    let shown = |written: &str| match ctx.engine.map(|e| e.collation_named(written)) {
        Some(Ok(crate::ddl::collations::Found::User(key))) => {
            ctx.engine.expect("found").collation_shown(&key)
        }
        _ => strings::pg_quote_ident(
            written
                .rsplit(spg_sql::namespace::SEP)
                .next()
                .unwrap_or(written),
        ),
    };
    let resolve = |c: &spg_sql::ast::ColumnName| -> Option<alloc::string::String> {
        let col = ctx.columns.get(find_column_pos(c, ctx)?)?;
        let user = col.collation_oid.and_then(|oid| {
            let engine = ctx.engine?;
            let key = engine
                .active_catalog()
                .object_for_oid(spg_storage::OidClass::Collation, oid)?;
            Some(engine.collation_shown(key))
        });
        user.or_else(|| {
            let n = crate::collate::column_implicit_collation(col)?;
            Some(if n == crate::collate_derive::ABSENT {
                n
            } else {
                shown(&n)
            })
        })
    };
    let made = |cat: &spg_storage::Catalog, kept: &str| match (cat.collation(kept), ctx.engine) {
        (Some(_), Some(engine)) => engine.collation_shown(kept),
        _ => shown(kept),
    };
    let domain = |n: &str| crate::ddl::domain_type::of_cast(ctx.catalog, n, &made);
    let derived = crate::collate_derive::derive_in(arg, &resolve, &domain);
    match (&derived, arg) {
        (crate::collate_derive::Derived::Explicit(n), _) => Value::text(shown(n)),
        (crate::collate_derive::Derived::Implicit(n), _) => Value::text(n.clone()),
        (crate::collate_derive::Derived::Absent, _) => Value::Null,
        (_, Expr::Literal(spg_sql::ast::Literal::String(_))) => Value::Null,
        _ => Value::text(alloc::string::String::from("\"default\"")),
    }
}

/// Whether `collation`, in an expression a body this release stored
/// evaluates, names no row of `pg_collation` and no collation a user made:
/// PostgreSQL 18.6 resolves the names in such a body when it runs, as it
/// resolves a client's.
#[inline(never)]
fn unlisted_in_new_body(collation: &str, ctx: &EvalContext<'_>) -> bool {
    use spg_sql::namespace::{SEP, bare_of, schema_of};
    if ctx.mysql_dialect || !crate::replay_mode::in_new_body() || crate::replay_mode::active() {
        return false;
    }
    let (schema, bare) = match collation.rsplit_once(SEP) {
        Some((s, b)) => (Some(s.rsplit_once(SEP).map_or(s, |(_, s)| s)), b),
        None => (None, collation),
    };
    if schema.is_none_or(|s| s == "pg_catalog") && crate::ddl::collations::builtin(bare).is_some() {
        return false;
    }
    // a trigger's expressions evaluate with no catalog: the statement's names table has them;
    // a bare name reaches only a collation in a schema of the caller's path
    let made = |cat: &spg_storage::Catalog, key: &str| {
        bare_of(key) == bare
            && match schema {
                Some(s) => schema_of(key) == s,
                None => cat
                    .effective_search_path()
                    .iter()
                    .any(|s| s == schema_of(key)),
            }
    };
    !(crate::collate::names::made(collation)
        || (ctx.catalog).is_some_and(|cat| cat.collations().any(|c| made(cat, &c.key))))
}

/// `COLLATE collation` over an expression: refused when it names nothing,
/// as PG refuses `SELECT 'a' COLLATE "nosuch"`; the dialect's own question
/// is the parser's.
#[inline(never)]
pub(super) fn known(collation: &str, ctx: &EvalContext<'_>) -> Result<(), EvalError> {
    if !crate::collate::is_known(collation) || unlisted_in_new_body(collation, ctx) {
        return Err(unknown_collation(collation, ctx));
    }
    Ok(())
}

/// A `COLLATE` naming nothing: its schema when that is what is missing.
#[inline(never)]
pub(super) fn unknown_collation(collation: &str, ctx: &EvalContext<'_>) -> EvalError {
    let schema = collation
        .split_once(spg_sql::namespace::SEP)
        .map(|(s, _)| s);
    let detail = match (schema, ctx.catalog) {
        (Some(s), Some(cat)) if !cat.schema_exists(s) => {
            alloc::format!("schema \"{s}\" does not exist")
        }
        _ => crate::collate::unknown_collation_text(collation, ctx.mysql_dialect),
    };
    EvalError::TypeMismatch { detail }
}
