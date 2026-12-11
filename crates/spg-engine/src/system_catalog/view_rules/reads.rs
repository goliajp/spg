//! What a view's query reads, as PostgreSQL records it against the view's
//! rule: each column of a relation a reference reaches, scoped as the
//! query resolves it, or the relation alone when none of its columns is.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    Expr, InsertStatement, OnConflictAction, OnConflictClause, SelectItem, SelectStatement,
    Statement, TableRef,
};
use spg_storage::Catalog;

use crate::system_catalog::relation_oid;

/// A relation one level of the query reads, under the name it is read by.
#[derive(Clone)]
struct Read {
    oid: i64,
    name: String,
    columns: Vec<(String, i32)>,
}

/// Every relation the query reads, and the `(relation, attnum)` pairs its
/// references reach.
pub(in crate::system_catalog) struct Reads {
    pub(in crate::system_catalog) relations: BTreeSet<i64>,
    pub(in crate::system_catalog) columns: BTreeSet<(i64, i32)>,
}

pub(in crate::system_catalog) fn reads(cat: &Catalog, sel: &SelectStatement) -> Reads {
    let mut out = Reads {
        relations: BTreeSet::new(),
        columns: BTreeSet::new(),
    };
    level(cat, sel, &[], &mut out);
    out
}

fn from_items(sel: &SelectStatement) -> impl Iterator<Item = &TableRef> {
    sel.from
        .iter()
        .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)))
}

/// One SELECT: its own FROM items, then its references, innermost scope
/// first; subqueries and union branches are levels of their own.
fn level(cat: &Catalog, sel: &SelectStatement, outer: &[&[Read]], out: &mut Reads) {
    for cte in &sel.ctes {
        if let spg_sql::ast::CteBody::Select(body) = &cte.body {
            level(cat, body, outer, out);
        }
    }
    let here = listed(cat, from_items(sel), &sel.ctes, outer, out);
    let mut scopes: Vec<&[Read]> = alloc::vec![&here];
    scopes.extend_from_slice(outer);
    for item in &sel.items {
        match item {
            SelectItem::Wildcard => {
                for r in &here {
                    out.columns
                        .extend(r.columns.iter().map(|(_, n)| (r.oid, *n)));
                }
            }
            SelectItem::QualifiedWildcard(q) => {
                for r in here.iter().filter(|r| r.name.eq_ignore_ascii_case(q)) {
                    out.columns
                        .extend(r.columns.iter().map(|(_, n)| (r.oid, *n)));
                }
            }
            SelectItem::Expr { .. } => {}
        }
    }
    let exprs = sel
        .items
        .iter()
        .filter_map(|i| match i {
            SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        })
        .chain(sel.where_.iter())
        .chain(sel.having.iter())
        .chain(sel.group_by.iter().flatten())
        .chain(sel.order_by.iter().map(|o| &o.expr))
        .chain(sel.distinct_on.iter())
        .chain(
            sel.from
                .iter()
                .flat_map(|f| f.joins.iter().filter_map(|j| j.on.as_ref())),
        );
    bind_all(cat, exprs, &scopes, out);
    for (_, branch) in &sel.unions {
        level(cat, branch, outer, out);
    }
}

/// The relations a FROM list names, each under the name it is read by;
/// a lateral subquery is a level of its own.
fn listed<'t>(
    cat: &Catalog,
    items: impl Iterator<Item = &'t TableRef>,
    ctes: &[spg_sql::ast::Cte],
    outer: &[&[Read]],
    out: &mut Reads,
) -> Vec<Read> {
    let mut here = Vec::new();
    for t in items {
        if let Some(sub) = &t.lateral_subquery {
            level(cat, sub, outer, out);
            continue;
        }
        if !t.names_a_relation() || ctes.iter().any(|c| c.name == t.name) {
            continue;
        }
        let Some(read) = read_of(cat, &t.name, t.alias.as_deref(), out) else {
            continue;
        };
        here.push(read);
    }
    here
}

/// Relation `name`, read under `alias` or its own name.
fn read_of(cat: &Catalog, name: &str, alias: Option<&str>, out: &mut Reads) -> Option<Read> {
    let oid = relation_oid(cat, name)?;
    out.relations.insert(oid);
    let key = super::super::relation_oids::relation_key_for_oid(cat, oid).unwrap_or_default();
    Some(Read {
        oid,
        name: String::from(alias.unwrap_or_else(|| spg_sql::namespace::relname(name))),
        columns: super::relation_attnums(cat, &key),
    })
}

/// Bind every column reference of `exprs` in `scopes`, then read each
/// subquery inside them as a level under those scopes.
fn bind_all<'e>(
    cat: &Catalog,
    exprs: impl Iterator<Item = &'e Expr>,
    scopes: &[&[Read]],
    out: &mut Reads,
) {
    let mut subs: Vec<SelectStatement> = Vec::new();
    for e in exprs {
        let mut e = e.clone();
        let _ = e.for_each_node_mut::<()>(
            &mut |n| {
                if let Expr::Column(c) = n {
                    bind(scopes, c.qualifier.as_deref(), &c.name, &mut out.columns);
                }
                Ok(())
            },
            &mut |s| {
                subs.push(s.clone());
                Ok(())
            },
        );
    }
    for s in &subs {
        level(cat, s, scopes, out);
    }
}

/// The column a reference reaches: in the innermost scope that has it.
fn bind(scopes: &[&[Read]], q: Option<&str>, name: &str, out: &mut BTreeSet<(i64, i32)>) {
    for scope in scopes {
        let hits: Vec<(i64, i32)> = scope
            .iter()
            .filter(|r| q.is_none_or(|q| r.name.eq_ignore_ascii_case(q)))
            .filter_map(|r| {
                r.columns
                    .iter()
                    .find(|(c, _)| c.eq_ignore_ascii_case(name))
                    .map(|(_, n)| (r.oid, *n))
            })
            .collect();
        if !hits.is_empty() {
            out.extend(hits);
            return;
        }
    }
}

/// What an INSERT, UPDATE or DELETE reads, as PostgreSQL records it against
/// a routine body: each column of the target it writes or a reference
/// reaches, the relations its FROM or USING lists, and each subquery's.
pub(in crate::system_catalog) fn dml_reads(cat: &Catalog, stmt: &Statement) -> Option<Reads> {
    let mut out = Reads {
        relations: BTreeSet::new(),
        columns: BTreeSet::new(),
    };
    let (ctes, table, alias) = match stmt {
        Statement::Insert(i) => (&i.ctes, &i.table, i.alias.as_deref()),
        Statement::Update(u) => (&u.ctes, &u.table, u.alias.as_deref()),
        Statement::Delete(d) => (&d.ctes, &d.table, d.alias.as_deref()),
        _ => return None,
    };
    for cte in ctes {
        if let spg_sql::ast::CteBody::Select(body) = &cte.body {
            level(cat, body, &[], &mut out);
        }
    }
    let target = read_of(cat, table, alias, &mut out)?;
    let written = |names: &mut dyn Iterator<Item = &String>, out: &mut Reads| {
        for name in names {
            // `c.f = …` and `c[1] = …` write column `c`
            let col = name.split(['.', '[']).next().unwrap_or(name);
            let hit = target
                .columns
                .iter()
                .find(|(c, _)| c.eq_ignore_ascii_case(col));
            out.columns.extend(hit.map(|(_, n)| (target.oid, *n)));
        }
    };
    let (returning, scope) = match stmt {
        Statement::Insert(i) => {
            insert_columns(cat, i, &target, &mut out);
            if let Some(OnConflictClause {
                action:
                    OnConflictAction::Update {
                        assignments,
                        where_,
                    },
                ..
            }) = &i.on_conflict
            {
                written(&mut assignments.iter().map(|(c, _)| c), &mut out);
                let excluded = read_of(cat, table, Some("excluded"), &mut out)?;
                let scope = [target.clone(), excluded];
                let exprs = assignments.iter().map(|(_, e)| e).chain(where_.iter());
                bind_all(cat, exprs, &[&scope], &mut out);
            }
            (&i.returning, alloc::vec![target.clone()])
        }
        Statement::Update(u) => {
            let from = u.from_sources.as_deref();
            let written_dml = from.and_then(|f| f.written.as_deref());
            let assignments = written_dml.map_or(&u.assignments, |w| &w.assignments);
            written(&mut assignments.iter().map(|(c, _)| c), &mut out);
            let where_ = from.map_or(u.where_.as_ref(), |f| f.sub_where.as_ref());
            let exprs = assignments.iter().map(|(_, e)| e).chain(where_);
            let here = scoped(cat, &target, from, exprs, &mut out);
            (written_dml.map_or(&u.returning, |w| &w.returning), here)
        }
        Statement::Delete(d) => {
            let using = d.using.as_deref();
            let where_ = using.map_or(d.where_.as_ref(), |f| f.sub_where.as_ref());
            let here = scoped(cat, &target, using, where_.into_iter(), &mut out);
            (&d.returning, here)
        }
        _ => return None,
    };
    returned(cat, returning.iter().flatten(), scope, &target, &mut out);
    Some(out)
}

/// The columns an INSERT writes, named or by position, and what its
/// VALUES or SELECT reads.
fn insert_columns(cat: &Catalog, i: &InsertStatement, target: &Read, out: &mut Reads) {
    let width = match &i.select_source {
        Some(sel)
            if sel
                .items
                .iter()
                .any(|it| !matches!(it, SelectItem::Expr { .. })) =>
        {
            target.columns.len()
        }
        Some(sel) => sel.items.len(),
        None => i.rows.first().map_or(0, Vec::len),
    };
    match &i.columns {
        Some(names) => {
            for name in names {
                let col = name.split(['.', '[']).next().unwrap_or(name);
                let hit = target
                    .columns
                    .iter()
                    .find(|(c, _)| c.eq_ignore_ascii_case(col));
                out.columns.extend(hit.map(|(_, n)| (target.oid, *n)));
            }
        }
        None => out
            .columns
            .extend((target.columns.iter().take(width)).map(|(_, n)| (target.oid, *n))),
    }
    if let Some(sel) = &i.select_source {
        level(cat, sel, &[], out);
    }
    bind_all(cat, i.rows.iter().flatten(), &[], out);
}

/// What a RETURNING list reads in `scope`, the target and the relations
/// a FROM or USING list names; `old` and `new` name the target.
fn returned<'i>(
    cat: &Catalog,
    items: impl Iterator<Item = &'i SelectItem>,
    mut scope: Vec<Read>,
    target: &Read,
    out: &mut Reads,
) {
    for name in ["old", "new"] {
        let mut r = target.clone();
        r.name = String::from(name);
        scope.push(r);
    }
    for item in items {
        let q = match item {
            SelectItem::Expr { expr, .. } => {
                bind_all(cat, core::iter::once(expr), &[&scope], out);
                continue;
            }
            SelectItem::Wildcard => None,
            SelectItem::QualifiedWildcard(q) => Some(q),
        };
        for r in scope
            .iter()
            .filter(|r| q.is_none_or(|q| r.name.eq_ignore_ascii_case(q)))
        {
            out.columns
                .extend(r.columns.iter().map(|(_, n)| (r.oid, *n)));
        }
    }
}

/// Bind `exprs` against the target and the relations `from` lists, which
/// are returned with the target as the statement's scope.
fn scoped<'e>(
    cat: &Catalog,
    target: &Read,
    from: Option<&spg_sql::ast::UpdateFromSources>,
    exprs: impl Iterator<Item = &'e Expr>,
    out: &mut Reads,
) -> Vec<Read> {
    let mut here = alloc::vec![target.clone()];
    if let Some(f) = from {
        let items = core::iter::once(&f.from.primary).chain(f.from.joins.iter().map(|j| &j.table));
        here.extend(listed(cat, items, &[], &[], out));
        let ons = f.from.joins.iter().filter_map(|j| j.on.as_ref());
        bind_all(cat, ons, &[&here], out);
    }
    bind_all(cat, exprs, &[&here], out);
    here
}
