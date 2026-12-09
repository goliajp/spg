//! The names a deparse writes: bare when the session's search_path finds the
//! object by that name, qualified when not (always, under pg_dump's empty path).

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use spg_sql::namespace::{SEP, bare_of, schema_of};

use spg_sql::ast::{
    CastTarget, Cte, CteBody, Expr, FromSlot, LimitExpr, Literal, SelectItem, SelectStatement,
    TableRef,
};
use spg_storage::Catalog;

mod public_names;
mod rendered;
pub(crate) use rendered::render_qualified_expr;

use crate::ddl::collations::written_collation;

/// Whether no `search_path` entry names `public`, directly or as `$user`.
pub(crate) fn public_hidden(search_path: Option<&str>, session_user: &str) -> bool {
    let path = search_path.unwrap_or("\"$user\", public");
    !crate::acl::schema_gate::path::entries(path)
        .iter()
        .any(|e| e == "public" || (e == "$user" && session_user == "public"))
}

/// A key as SQL names it: another schema's object always with its schema,
/// `public`'s with `public.` when `hidden`.
pub(crate) fn user_object_name(name: &str, hidden: bool) -> String {
    // a created database's key holds the database, which no name is written with
    let name = &match spg_sql::namespace::database_of(name) {
        Some(_) => spg_sql::namespace::qualified_key(schema_of(name), bare_of(name)),
        None => String::from(name),
    };
    if hidden || spg_sql::namespace::is_qualified(name) {
        alloc::format!("{}.{}", schema_of(name), bare_of(name))
    } else {
        String::from(name)
    }
}

/// Qualify every user object a SELECT names (relations, functions, cast
/// types, `'…'::regclass` literals); a CTE name stays bare.
pub(crate) fn qualify_select(s: &mut SelectStatement, cat: &Catalog, outer_ctes: &[String]) {
    let mut ctes: Vec<String> = s.ctes.iter().map(|c| c.name.clone()).collect();
    ctes.extend(outer_ctes.iter().cloned());
    for cte in &mut s.ctes {
        if let CteBody::Select(body) = &mut cte.body {
            qualify_select(body, cat, &ctes);
        }
    }
    for item in &mut s.items {
        if let SelectItem::Expr { expr, .. } = item {
            qualify_expr(expr, cat, &ctes, &[]);
        }
    }
    if let Some(from) = &mut s.from {
        qualify_table_ref(&mut from.primary, cat, &ctes);
        for j in &mut from.joins {
            qualify_table_ref(&mut j.table, cat, &ctes);
            if let Some(on) = &mut j.on {
                qualify_expr(on, cat, &ctes, &[]);
            }
        }
    }
    for e in s
        .where_
        .iter_mut()
        .chain(s.having.iter_mut())
        .chain(s.group_by.iter_mut().flatten())
        .chain(s.order_by.iter_mut().map(|o| &mut o.expr))
    {
        qualify_expr(e, cat, &ctes, &[]);
    }
    for o in &mut s.order_by {
        o.collation = o
            .collation
            .take()
            .map(|c| written_collation(cat, &c).unwrap_or(c));
    }
    for (_, peer) in &mut s.unions {
        qualify_select(peer, cat, &ctes);
    }
}

fn qualify_table_ref(t: &mut TableRef, cat: &Catalog, ctes: &[String]) {
    if let Some(sub) = &mut t.lateral_subquery {
        qualify_select(sub, cat, ctes);
        return;
    }
    if !is_plain_relation_ref(t) || ctes.contains(&t.name) {
        return;
    }
    // 9.0.2 (C9) — through the one rule, which knows the relation's OWN
    // schema. Prefixing `public.` onto whatever name was stored wrote
    // `public.sa.t` for a relation in `sa` — not a name at all — and
    // that is what `pg_dump` read back (sentori, measured on 9.0.1).
    if let Some(written) = written_relation_name(cat, &t.name, t.qualified, true) {
        t.name = written;
    } else if is_relation(cat, &t.name) {
        t.name = alloc::format!("{}{SEP}{}", schema_of(&t.name), bare_of(&t.name));
    }
}

pub(crate) fn is_plain_relation_ref(t: &TableRef) -> bool {
    use spg_sql::ast::FromItemKind as K;
    let call = matches!(t.kind(), K::Unnest | K::GenerateSeries | K::TableFn);
    !call
        && !matches!(
            t.kind(),
            K::Subquery | K::RowsFrom | K::JsonTable | K::XmlTable
        )
}

/// The stored key a relation reference names: exactly the written one when a
/// schema was written, else what the session's path reaches.
pub(crate) fn stored_relation_key(cat: &Catalog, name: &str, qualified: bool) -> Option<String> {
    if let Some(t) = cat.get_written(name, qualified) {
        return Some(t.schema().name.clone());
    }
    // A serial column's sequence is synthesised on demand and is in no
    // registry until the first insert needs it; it is still a relation.
    let implicit: Vec<String> = crate::sequence::implicit_sequences(cat)
        .into_iter()
        .map(|d| d.name)
        .collect();
    let exact = qualified || spg_sql::namespace::is_qualified(name);
    if exact {
        // keyed with the database a created one carries
        let key = cat.in_this_database(name);
        let key = key.as_ref();
        if cat.views_all().contains_key(key)
            || cat.materialized_views().contains_key(key)
            || cat.sequences_all().contains_key(key)
            || implicit.iter().any(|k| k == key)
        {
            return Some(String::from(key));
        }
        return None;
    }
    if let Some(k) = path_order(cat)
        .into_iter()
        .map(|s| spg_sql::namespace::qualified_key(&s, name))
        .find(|k| implicit.contains(k))
    {
        return Some(k);
    }
    if let Some(v) = cat.view(name) {
        return Some(v.name.clone());
    }
    if cat.materialized_views().contains_key(name) {
        return Some(String::from(name));
    }
    // A sequence: the key the path reaches it by.
    cat.path_key(name)
        .filter(|k| cat.sequences_all().contains_key(k))
}

/// The schemas a bare name is looked for in, in order; a session that
/// never set a path looks in `public`.
fn path_order(cat: &Catalog) -> Vec<String> {
    cat.effective_search_path()
}

/// How a deparse writes a relation: bare when the session's path reaches it
/// by that name, else by its schema (`public` too when `public_hidden`, the
/// empty path pg_dump runs under); `None` for no relation.
pub(crate) fn written_relation_name(
    cat: &Catalog,
    name: &str,
    qualified: bool,
    public_hidden: bool,
) -> Option<String> {
    let key = stored_relation_key(cat, name, qualified)?;
    let bare = String::from(cat.listed_name(&key)?);
    let schema = cat.listed_schema(&key);
    let in_public = schema == spg_sql::namespace::PUBLIC;
    // What a client writing the bare name reaches: the catalog's own path
    // walk, or — for a serial's sequence, which is in no registry until
    // it is first used — the first schema on the path that has one.
    let path_reaches = cat.path_key(&bare).as_deref() == Some(key.as_str())
        || (cat.path_key(&bare).is_none()
            && path_order(cat)
                .into_iter()
                .map(|s| {
                    cat.in_this_database(&spg_sql::namespace::qualified_key(&s, &bare))
                        .into_owned()
                })
                .find(|k| {
                    crate::sequence::implicit_sequences(cat)
                        .iter()
                        .any(|d| &d.name == k)
                })
                .as_deref()
                == Some(key.as_str()));
    let reached = path_reaches && !(in_public && public_hidden);
    Some(if reached {
        bare
    } else if in_public {
        alloc::format!("public{SEP}{bare}")
    } else {
        key
    })
}

/// Each WITH query with the names it may use: those before it, or every one
/// of the list, its own included, after RECURSIVE. `scope` ends with all.
pub(crate) fn for_each_cte_scope(
    ctes: &mut [Cte],
    scope: &mut Vec<String>,
    mut f: impl FnMut(&mut Cte, &[String]),
) {
    let recursive = ctes.iter().any(|c| c.recursive);
    if recursive {
        scope.extend(ctes.iter().map(|c| c.name.clone()));
    }
    for c in ctes {
        f(c, scope);
        if !recursive {
            scope.push(c.name.clone());
        }
    }
}

/// Every relation reference a SELECT makes, subqueries and CTE bodies
/// included, with the CTE names in scope at that reference.
pub(crate) fn for_each_relation_ref(
    s: &mut SelectStatement,
    outer_ctes: &[String],
    f: &mut dyn FnMut(&mut TableRef, &[String]),
) {
    let mut ctes = outer_ctes.to_vec();
    for_each_cte_scope(&mut s.ctes, &mut ctes, |cte, scope| {
        if let CteBody::Select(body) = &mut cte.body {
            for_each_relation_ref(body, scope, f);
        }
    });
    let mut in_expr = |e: &mut Expr, f: &mut dyn FnMut(&mut TableRef, &[String])| {
        let Ok(()) =
            e.for_each_node_mut::<core::convert::Infallible>(&mut |_| Ok(()), &mut |sub| {
                for_each_relation_ref(sub, &ctes, f);
                Ok(())
            });
    };
    for item in &mut s.items {
        if let SelectItem::Expr { expr, .. } = item {
            in_expr(expr, f);
        }
    }
    if let Some(from) = &mut s.from {
        let mut refs: Vec<&mut TableRef> = alloc::vec![&mut from.primary];
        for j in &mut from.joins {
            if let Some(on) = &mut j.on {
                in_expr(on, f);
            }
            refs.push(&mut j.table);
        }
        for t in refs {
            let is_cte = !t.qualified && ctes.contains(&t.name);
            if t.lateral_subquery.is_none() && is_plain_relation_ref(t) && !is_cte {
                f(t, &ctes);
            }
            let Ok(()) = t.try_for_each_slot_mut::<core::convert::Infallible>(&mut |slot| {
                match slot {
                    FromSlot::Select(sub) => for_each_relation_ref(sub, &ctes, f),
                    FromSlot::Expr(e) => in_expr(e, f),
                }
                Ok(())
            });
        }
    }
    for e in s
        .where_
        .iter_mut()
        .chain(s.having.iter_mut())
        .chain(s.group_by.iter_mut().flatten())
        .chain(s.order_by.iter_mut().map(|o| &mut o.expr))
        .chain(&mut s.distinct_on)
    {
        in_expr(e, f);
    }
    for count in [&mut s.limit, &mut s.offset].into_iter().flatten() {
        if let LimitExpr::Expr(e) = count {
            in_expr(e, f);
        }
    }
    for (_, peer) in &mut s.unions {
        for_each_relation_ref(peer, &ctes, f);
    }
}

/// Bind a view body's relation names when the view is created, as
/// PostgreSQL does, so the view reads the same relations under any
/// reader's `search_path`.
pub(crate) fn bind_relations(s: &mut SelectStatement, cat: &Catalog) {
    for_each_relation_ref(s, &[], &mut |t, _| {
        if let Some(key) = stored_relation_key(cat, &t.name, t.qualified) {
            t.name = key;
            t.qualified = true;
        }
    });
}

/// Each relation of a bound body written as the session's path needs it, the
/// deparse half of [`bind_relations`] (`FROM t` under the default path).
pub(crate) fn write_relations_for_path(
    s: &mut SelectStatement,
    cat: &Catalog,
    public_hidden: bool,
) {
    for_each_relation_ref(s, &[], &mut |t, ctes| {
        let written = written_relation_name(cat, &t.name, t.qualified, public_hidden);
        // a WITH query of that name would take it
        if let Some(written) = written.filter(|w| !ctes.contains(w)) {
            t.name = written;
            t.qualified = false;
        }
    });
}

/// Qualify the user objects an expression over `cols` names; `true` when anything changed.
pub(crate) fn qualify_expr(
    e: &mut Expr,
    cat: &Catalog,
    ctes: &[String],
    cols: &[spg_storage::ColumnSchema],
) -> bool {
    let changed = core::cell::Cell::new(false);
    let Ok(()) = e.for_each_node_mut::<core::convert::Infallible>(
        &mut |node| {
            match node {
                Expr::FunctionCall { name, args, .. }
                    if !spg_sql::namespace::is_qualified(name) =>
                {
                    if let Some(w) = public_names::called(cat, name, args, cols) {
                        *name = w;
                        changed.set(true);
                    }
                }
                Expr::Collate { collation, .. } => {
                    if let Some(w) = written_collation(cat, collation) {
                        *collation = w;
                        changed.set(true);
                    }
                }
                Expr::Cast {
                    target: CastTarget::Named(ty),
                    ..
                } if !spg_sql::namespace::is_qualified(ty) => {
                    if let Some(w) = public_names::user_type(cat, ty) {
                        *ty = w;
                        changed.set(true);
                    }
                }
                Expr::Cast {
                    expr,
                    target: CastTarget::RegClass,
                } => {
                    // 9.0.2 (C9) — through the one rule, which knows the
                    // relation's OWN schema; prefixing `public.` named a
                    // sequence that does not exist for a serial in `sa`.
                    if let Expr::Literal(Literal::String(rel)) = expr.as_mut()
                        && let Some(w) = written_regclass_literal(cat, rel, true)
                        && w != *rel
                    {
                        *rel = w;
                        changed.set(true);
                    }
                }
                _ => {}
            }
            Ok(())
        },
        &mut |sub| {
            qualify_select(sub, cat, ctes);
            changed.set(true);
            Ok(())
        },
    );
    changed.get()
}

/// 9.0.2 (C9) — a `'…'::regclass` literal written the way the session's
/// path needs it, by [`written_relation_name`]'s rule.
fn written_regclass_literal(cat: &Catalog, rel: &str, public_hidden: bool) -> Option<String> {
    let (key, qualified) = crate::sequence::names::key_in_text(rel);
    // stored text names its relation by key when the path no longer does
    let written = written_relation_name(cat, &key, qualified, public_hidden)
        .or_else(|| written_relation_name(cat, &key, true, public_hidden))?;
    Some(spg_sql::keywords::quote_key(&written))
}

/// A `::regclass` literal's relation written by its own schema's visibility
/// (`nextval('zz.s_id_seq'::regclass)` until `zz` is on the path); `true`
/// when anything changed.
pub(crate) fn write_regclass_for_path(e: &mut Expr, cat: &Catalog) -> bool {
    let changed = core::cell::Cell::new(false);
    let Ok(()) = e.for_each_node_mut::<core::convert::Infallible>(
        &mut |node| {
            if let Expr::Cast {
                expr,
                target: CastTarget::RegClass,
            } = node
                && let Expr::Literal(Literal::String(rel)) = expr.as_mut()
                && let Some(w) = written_regclass_literal(cat, rel, false)
                && w != *rel
            {
                *rel = w;
                changed.set(true);
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
    changed.get()
}

fn is_relation(cat: &Catalog, name: &str) -> bool {
    cat.get(name).is_some()
        || cat.has_view(name)
        || cat.has_sequence(name)
        || crate::sequence::implicit_sequences(cat)
            .iter()
            .any(|d| d.name == name)
}
