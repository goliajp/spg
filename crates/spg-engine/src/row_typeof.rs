//! `pg_typeof(t)` over a whole-row reference names the relation's row
//! type on PostgreSQL, under an alias too (`FROM t tt`); a subquery's or
//! a CTE's row is a `record`.
//!
//! The evaluator sees an alias, not the FROM item behind it, so each
//! SELECT a statement runs notes its items here for the thread, and the
//! call looks the alias up. A name two items of the statement give
//! different meanings is left unanswered: the call then reads the value,
//! which says `record`.

use alloc::string::String;
#[cfg(feature = "std")]
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectStatement};
use spg_storage::Value;

use crate::eval::{EvalContext, EvalError};

#[cfg(feature = "std")]
extern crate std;

/// A name, and how the relation it stands for was written; `None` for a
/// CTE or a derived table, or a name given two meanings.
#[cfg(feature = "std")]
type Scope = Vec<(String, Option<String>)>;

#[cfg(feature = "std")]
std::thread_local! {
    static SCOPE: core::cell::RefCell<Scope> = const { core::cell::RefCell::new(Vec::new()) };
}

/// Forget the last statement's items.
pub(crate) fn clear() {
    #[cfg(feature = "std")]
    SCOPE.with(|s| s.borrow_mut().clear());
}

/// Note the FROM items of a SELECT about to run.
pub(crate) fn note_from(s: &SelectStatement) {
    let Some(from) = &s.from else {
        return;
    };
    for t in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
        // an expanded view's CTE: the view was noted before it expanded
        if t.name.starts_with("__spg_view_") {
            continue;
        }
        let bare = spg_sql::namespace::bare_of(&t.name);
        let cte = s.ctes.iter().any(|c| c.name == t.name);
        let written = (t.names_a_relation() && !cte).then(|| {
            if t.qualified {
                spg_sql::namespace::display_key(&t.name)
            } else {
                String::from(bare)
            }
        });
        note(t.alias.as_deref().unwrap_or(bare), written);
    }
}

#[cfg(feature = "std")]
fn note(name: &str, written: Option<String>) {
    SCOPE.with(|s| {
        let mut s = s.borrow_mut();
        match s.iter_mut().find(|(n, _)| n == name) {
            Some((_, w)) if *w != written => *w = None,
            Some(_) => {}
            None => s.push((String::from(name), written)),
        }
    });
}

#[cfg(not(feature = "std"))]
fn note(_name: &str, _written: Option<String>) {}

#[cfg(feature = "std")]
fn written(name: &str) -> Option<String> {
    SCOPE.with(|s| s.borrow().iter().find(|(n, _)| n == name)?.1.clone())
}

#[cfg(not(feature = "std"))]
fn written(_name: &str) -> Option<String> {
    None
}

/// The table or view a FROM item named `name` reads, as it was written.
pub(crate) fn relation_of(name: &str) -> Option<String> {
    written(name)
}

/// `pg_typeof(<item>)` when the item is a table or view the statement
/// reads and no column takes the name; `None` otherwise.
pub(crate) fn answer(args: &[Expr], ctx: &EvalContext<'_>) -> Option<Value<'static>> {
    let [Expr::Column(c)] = args else {
        return None;
    };
    if c.qualifier.is_some() {
        return None;
    }
    // an outer query's item, or one written `s.t`, is no column here either
    let whole_row = matches!(
        crate::eval::locate_column(c, ctx),
        Ok(None) | Err(EvalError::ColumnNotFound { .. })
    );
    if !whole_row {
        return None;
    }
    let cat = ctx.catalog?;
    let oid = crate::system_catalog::row_types::row_type_oid(cat, &written(&c.name)?)?;
    let name = crate::system_catalog::row_types::row_type_name(cat, oid)?;
    Some(Value::RegType(oid, name.into()))
}

/// The relation, as written, whose row the one thing a scalar subquery
/// selects is: cast to its row type, or named as a whole row.
pub(crate) fn subquery_row(sub: &SelectStatement, cat: &spg_storage::Catalog) -> Option<String> {
    let [spg_sql::ast::SelectItem::Expr { expr, .. }] = sub.items.as_slice() else {
        return None;
    };
    let written = match expr {
        Expr::Cast {
            target: spg_sql::ast::CastTarget::Named(n),
            ..
        } => spg_sql::namespace::display_key(n),
        // a column of the subquery's own has its own type
        Expr::Column(c)
            if c.qualifier.is_none()
                && crate::subquery::inner_scope_column_names(sub, cat)
                    .is_none_or(|own| own.contains(&c.name.to_ascii_lowercase())) =>
        {
            let typing = crate::describe_sample::Typing::Static;
            let cols = crate::describe::describe_select_columns(sub, cat, typing, &[], 0);
            spg_sql::namespace::display_key(cols.first()?.user_composite_type.as_deref()?)
        }
        Expr::Column(c) if c.qualifier.is_none() => {
            // the subquery's own item of the name first, then the outer ones
            let own = sub
                .from
                .iter()
                .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)));
            let bare =
                |t: &spg_sql::ast::TableRef| String::from(spg_sql::namespace::bare_of(&t.name));
            match own
                .into_iter()
                .find(|t| t.alias.clone().unwrap_or_else(|| bare(t)) == c.name)
            {
                Some(t) if t.names_a_relation() && t.qualified => {
                    spg_sql::namespace::display_key(&t.name)
                }
                Some(t) if t.names_a_relation() => bare(t),
                Some(_) => return None,
                None => written(&c.name)?,
            }
        }
        _ => return None,
    };
    crate::system_catalog::row_types::row_type_oid(cat, &written).map(|_| written)
}
