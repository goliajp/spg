//! `pg_typeof(t)` over a whole-row reference names the relation's row
//! type on PostgreSQL, under an alias too (`FROM t tt`); a subquery's or a CTE's row is a `record`.
//! Each SELECT a statement runs notes its items here for the thread, and the
//! call looks the alias up. A name given two meanings is left to the value.

use alloc::string::String;
#[cfg(feature = "std")]
use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal, SelectStatement};
use spg_storage::Value;

use crate::eval::{EvalContext, EvalError};

mod item_row;
pub(crate) use item_row::ItemRow;

#[cfg(feature = "std")]
extern crate std;

/// A name and how its relation was written; `None` for a CTE, a derived table or two meanings.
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

/// Each FROM item of `s` by its name, and the relation as written.
fn from_items(
    s: &SelectStatement,
) -> impl Iterator<Item = (&spg_sql::ast::TableRef, &str, Option<String>)> {
    let from = s.from.iter();
    let items =
        from.flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)));
    // an expanded view's CTE: the view was noted before it expanded
    items
        .filter(|t| !t.name.starts_with("__spg_view_"))
        .map(|t| {
            let bare = spg_sql::namespace::bare_of(&t.name);
            let cte = s.ctes.iter().any(|c| c.name == t.name)
                || spg_sql::namespace::is_statement_name(&t.name);
            let written = (t.names_a_relation() && !cte).then(|| {
                if t.qualified && !spg_sql::namespace::is_qualified(&t.name) {
                    // `public.t`, whose key leaves the schema out
                    alloc::format!("public.{}", t.name)
                } else if t.qualified {
                    spg_sql::namespace::display_key(&t.name)
                } else {
                    String::from(bare)
                }
            });
            (t, t.alias.as_deref().unwrap_or(bare), written)
        })
}

/// Note the FROM items of a SELECT about to run.
pub(crate) fn note_from(s: &SelectStatement) {
    for (_, name, written) in from_items(s) {
        note(name, written);
    }
}

/// The row type each FROM item of `s` has as a whole row, by the name it
/// goes by: its relation's, or `record`.
pub(crate) fn from_row_types(
    s: &SelectStatement,
    cat: &spg_storage::Catalog,
) -> alloc::vec::Vec<(String, String)> {
    use spg_sql::ast::FromItemKind as K;
    // a function's item may be its value: only a relation's or a subquery's is a row here
    let a_row = |t: &spg_sql::ast::TableRef| match t.kind() {
        K::Relation => !crate::cte_namesakes::is_marked(&t.name),
        // a correlated call is held as `SELECT * FROM` it
        K::Subquery => t
            .lateral_subquery
            .as_deref()
            .and_then(|q| q.from.as_ref())
            .is_none_or(|f| f.primary.kind() == K::Relation || f.primary.kind() == K::Subquery),
        _ => false,
    };
    from_items(s)
        .filter(|(t, ..)| a_row(t))
        .filter_map(|(_, name, written)| Some((String::from(name), type_named(cat, written)?)))
        .collect()
}

/// The row type a relation written `written` has, or `record` for none.
fn type_named(cat: &spg_storage::Catalog, written: Option<String>) -> Option<String> {
    let Some(w) = written else {
        return Some(String::from("record"));
    };
    if w.starts_with("__spg_")
        && let Some((_, name)) = crate::system_catalog::builtin_relations::catalog_row_type(&w)
    {
        return Some(name);
    }
    let oid = crate::system_catalog::row_types::row_type_oid(cat, &w)?;
    crate::system_catalog::row_types::row_type_name(cat, oid)
}

/// The type the sentence naming a call no function takes gives an argument
/// whose value does not tell it: `unknown` for a bare string literal, the
/// row type for a FROM item's whole row.
pub(crate) fn untyped(a: &Expr, ctx: &EvalContext<'_>) -> Option<String> {
    if crate::eval::is_unknown_string_literal(a) {
        return Some(String::from("unknown"));
    }
    arg_type(a, ctx)
}

/// The type a call's argument has when it is a FROM item's whole row.
fn arg_type(a: &Expr, ctx: &EvalContext<'_>) -> Option<String> {
    let Expr::Column(c) = a else {
        return None;
    };
    let not_a_column = matches!(
        crate::eval::locate_column(c, ctx),
        Ok(None) | Err(EvalError::ColumnNotFound { .. })
    );
    if c.qualifier.is_some() || !not_a_column {
        return None;
    }
    noted_type(ctx.catalog?, &c.name)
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

/// The row type of the noted item `name`: its relation's, or `record`.
#[cfg(feature = "std")]
fn noted_type(cat: &spg_storage::Catalog, name: &str) -> Option<String> {
    let written = SCOPE.with(|s| Some(s.borrow().iter().find(|(n, _)| n == name)?.1.clone()))?;
    type_named(cat, written)
}

#[cfg(not(feature = "std"))]
fn noted_type(_cat: &spg_storage::Catalog, _name: &str) -> Option<String> {
    None
}

/// The table or view a FROM item named `name` reads, as it was written.
pub(crate) fn relation_of(name: &str) -> Option<String> {
    written(name)
}

/// The row type key of the whole row the FROM item named `name` gives,
/// by the item rather than by the name: its relation's, or empty for a
/// derived table's, a VALUES list's, a CTE's, a function's, or a name the
/// statement gives two items.
pub(crate) fn whole_row_key(cat: Option<&spg_storage::Catalog>, name: &str) -> String {
    match (cat, written(name)) {
        (Some(cat), Some(w)) => match item_row::relation(cat, &w) {
            ItemRow::Typed(key) => key,
            ItemRow::Anonymous => String::new(),
        },
        _ => String::new(),
    }
}

/// `pg_typeof(<item>)` when the item is a table or view the statement
/// reads and no column takes the name, or an `ARRAY[…]` of such items
/// (its row type's array type); `None` otherwise. A string or NULL
/// literal stays `unknown` under a COLLATE clause.
pub(crate) fn answer(args: &[Expr], ctx: &EvalContext<'_>) -> Option<Value<'static>> {
    if let [arg @ Expr::Collate { .. }] = args
        && untyped_under_collate(arg)
    {
        return Some(Value::RegType(705, "unknown".into()));
    }
    let cat = ctx.catalog?;
    match args {
        [Expr::Column(c)] => row_type(cat, &whole_row(c, ctx)?, false),
        [Expr::Array(items)] => row_type(cat, &same_rows(items, ctx)?, true),
        // an element of one is the row type
        [Expr::ArraySubscript { target, .. }] => {
            let Expr::Array(items) = &**target else {
                return None;
            };
            row_type(cat, &same_rows(items, ctx)?, false)
        }
        _ => None,
    }
}

/// An unknown collation is left to the evaluation, which refuses it.
fn untyped_under_collate(e: &Expr) -> bool {
    match e {
        Expr::Collate {
            expr, collation, ..
        } => crate::collate::is_known(collation) && untyped_under_collate(expr),
        _ => matches!(e, Expr::Literal(Literal::String(_) | Literal::Null)),
    }
}

/// The row type of the relation written `written`, or its array type.
fn row_type(cat: &spg_storage::Catalog, written: &str, array: bool) -> Option<Value<'static>> {
    use crate::system_catalog::row_types::{row_type_key, row_type_name, row_type_oid};
    // a system catalog's row type is built in, not that of the relation it is materialised as
    let built_in = crate::system_catalog::builtin_relations::catalog_row_type;
    let (oid, name) = match (
        written
            .starts_with("__spg_")
            .then(|| built_in(written))
            .flatten(),
        row_type_oid(cat, written),
    ) {
        (Some(built), _) => built,
        (None, Some(oid)) => (oid, row_type_name(cat, oid)?),
        (None, None) => built_in(written)?,
    };
    if !array {
        return Some(Value::RegType(oid, name.into()));
    }
    let name = alloc::format!("{name}[]");
    let oid = match row_type_key(cat, written) {
        Some(key) => i64::from(cat.array_type_oid(&key)?),
        None => crate::system_catalog::builtin_types::oid_of(&name)?,
    };
    Some(Value::RegType(oid, name.into()))
}

/// The relation every item of `ARRAY[…]` names as a whole row, when they all name the same one.
fn same_rows(items: &[Expr], ctx: &EvalContext<'_>) -> Option<String> {
    let mut rows = items.iter().map(|e| match e {
        Expr::Column(c) => whole_row(c, ctx),
        _ => None,
    });
    let first = rows.next()??;
    rows.all(|r| r.as_ref() == Some(&first)).then_some(first)
}

/// The relation `c` names as a whole row, as written: an unqualified name
/// no column takes (an outer query's item, or one written `s.t`, is none).
pub(crate) fn whole_row(c: &spg_sql::ast::ColumnName, ctx: &EvalContext<'_>) -> Option<String> {
    if c.qualifier.is_some() {
        return None;
    }
    matches!(
        crate::eval::locate_column(c, ctx),
        Ok(None) | Err(EvalError::ColumnNotFound { .. })
    )
    .then(|| written(&c.name))
    .flatten()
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
        } if composite(cat, n) => return Some(spg_sql::namespace::display_key(n)),
        Expr::Cast {
            target: spg_sql::ast::CastTarget::Named(n),
            ..
        } => spg_sql::namespace::display_key(n),
        // a CTE's or a derived table's row, here or in an enclosing statement, under any name
        Expr::Column(c) if item_row::of_no_type(sub, c, cat) => return None,
        // a column of the subquery's own has its own type, written with its item's name too
        Expr::Column(c)
            if c.qualifier.as_ref().map_or_else(
                || {
                    crate::subquery::inner_scope_column_names(sub, cat)
                        .is_none_or(|own| own.contains(&c.name))
                },
                |q| from_items(sub).any(|(_, name, _)| name == q),
            ) =>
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
    let relation = crate::system_catalog::row_types::row_type_oid(cat, &written).is_some();
    (relation || composite(cat, &written)).then_some(written)
}

/// Whether `n`, a cast's target, names a composite type, resolved as the
/// cast resolves it.
fn composite(cat: &spg_storage::Catalog, n: &str) -> bool {
    let key = (cat.cast_target_key(n))
        .or_else(|| spg_sql::namespace::is_qualified(n).then(|| String::from(n)))
        .or_else(|| cat.path_key(n));
    key.is_some_and(|k| cat.composite_types().contains_key(&k))
}
