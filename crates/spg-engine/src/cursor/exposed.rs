//! The rows a cursor's query reads through a view or a derived table are
//! the rows of the table beneath: each carries where it came from up to
//! the query, as PostgreSQL's planner pulls a simple subquery up into the
//! query reading it.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, SelectItem, SelectStatement, TableRef};

use super::current_of::Source;

/// Whether `s` stands for rows of what it reads one for one.
fn row_for_row(s: &SelectStatement) -> bool {
    !(s.distinct
        || !s.distinct_on.is_empty()
        || s.group_by.is_some()
        || s.group_by_all
        || s.having.is_some()
        || !s.unions.is_empty()
        || !s.ctes.is_empty()
        || crate::aggregate::uses_aggregate(s))
}

fn column(qualifier: &str, name: &str) -> Expr {
    Expr::Column(ColumnName {
        qualifier: Some(qualifier.into()),
        ..ColumnName::bare(String::from(name))
    })
}

/// Where a row of an updatable table read by a query is: its OID and
/// RowId as the query can read them, and the table.
pub(super) struct Exposed {
    pub(super) oid: Expr,
    pub(super) tid: Expr,
    pub(super) source: Source,
}

/// A view in `t`'s place becomes the query it is, under its name.
fn as_query(cat: &spg_storage::Catalog, t: &mut TableRef) -> bool {
    if t.lateral_subquery.is_some() || !t.names_a_relation() {
        return t.lateral_subquery.is_some();
    }
    let Some(view) = cat.view(&t.name) else {
        return false;
    };
    let Ok(spg_sql::ast::Statement::Select(mut body)) =
        spg_sql::parser::parse_stored_statement(&view.body)
    else {
        return false;
    };
    if view.older_release
        && crate::operand_types::constant_calls::keep_stored_query(&mut body, cat).is_err()
    {
        return false;
    }
    let shown =
        (t.alias.clone()).unwrap_or_else(|| String::from(spg_sql::namespace::relname(&t.name)));
    *t = TableRef {
        name: shown.clone(),
        alias: Some(shown),
        lateral_subquery: Some(Box::new(body)),
        unnest_column_aliases: view.columns.clone(),
        ..TableRef::default()
    };
    true
}

/// `s`'s `*` as the columns it reads, which the hidden columns of a
/// derived table would otherwise join; `false` when they are not known.
pub(crate) fn spell_out_stars(cat: &spg_storage::Catalog, s: &mut SelectStatement) -> bool {
    let Some(from) = &s.from else { return true };
    // a join that merges columns has a `*` of its own
    if from
        .joins
        .iter()
        .any(|j| j.natural || j.using_cols.is_some())
    {
        return false;
    }
    let refs: Vec<&TableRef> = core::iter::once(&from.primary)
        .chain(from.joins.iter().map(|j| &j.table))
        .collect();
    let mut each: Vec<(String, Vec<String>)> = Vec::new();
    for t in refs {
        let shown =
            (t.alias.clone()).unwrap_or_else(|| String::from(spg_sql::namespace::relname(&t.name)));
        let probe = SelectStatement {
            items: alloc::vec![SelectItem::Wildcard],
            from: Some(spg_sql::ast::FromClause {
                primary: t.clone(),
                joins: Vec::new(),
            }),
            ..SelectStatement::default()
        };
        let typing = crate::describe::Typing::Static;
        let cols = crate::describe::describe_select_columns(&probe, cat, typing, &[], 0);
        if cols.is_empty() {
            return false;
        }
        each.push((shown, cols.into_iter().map(|c| c.name).collect()));
    }
    let mut out = Vec::with_capacity(s.items.len());
    for it in s.items.drain(..) {
        let only = match &it {
            SelectItem::Wildcard => None,
            SelectItem::QualifiedWildcard(q) => Some(q.clone()),
            SelectItem::Expr { .. } => {
                out.push(it);
                continue;
            }
        };
        let of = each
            .iter()
            .filter(|(t, _)| only.as_ref().is_none_or(|q| q.eq_ignore_ascii_case(t)));
        for (t, cols) in of {
            out.extend(cols.iter().map(|c| SelectItem::Expr {
                expr: column(t, c),
                alias: Some(c.clone()),
            }));
        }
    }
    s.items = out;
    true
}

/// The updatable tables of `s`, each with where its row is read from;
/// `s` itself is changed to read that for each view or derived table.
/// `next` numbers the hidden columns.
pub(super) fn expose(
    cat: &spg_storage::Catalog,
    s: &mut SelectStatement,
    next: &mut usize,
) -> Vec<Exposed> {
    let Some(from) = &s.from else {
        return Vec::new();
    };
    if !row_for_row(s) || (s.locking.is_none() && !from.joins.is_empty()) {
        return Vec::new();
    }
    let locking = s.locking.clone();
    let covers = |shown: &str| {
        locking.as_ref().is_some_and(|l| {
            l.of_tables.is_empty() || l.of_tables.iter().any(|n| n.eq_ignore_ascii_case(shown))
        })
    };
    let mut derived = false;
    if let Some(from) = s.from.as_mut() {
        for t in
            core::iter::once(&mut from.primary).chain(from.joins.iter_mut().map(|j| &mut j.table))
        {
            derived |= as_query(cat, t);
        }
    }
    if derived && !spell_out_stars(cat, s) {
        return Vec::new();
    }
    let mut found = Vec::new();
    let Some(from) = s.from.as_mut() else {
        return found;
    };
    for t in core::iter::once(&mut from.primary).chain(from.joins.iter_mut().map(|j| &mut j.table))
    {
        let shown =
            (t.alias.clone()).unwrap_or_else(|| String::from(spg_sql::namespace::relname(&t.name)));
        let locked = covers(&shown);
        if locking.is_some() && !locked {
            continue;
        }
        if let Some(body) = t.lateral_subquery.as_deref_mut() {
            for inner in expose(cat, body, next) {
                let (o, d) = (format!("__cursor_oid{next}"), format!("__cursor_tid{next}"));
                *next += 1;
                body.items.push(SelectItem::Expr {
                    expr: inner.oid,
                    alias: Some(o.clone()),
                });
                body.items.push(SelectItem::Expr {
                    expr: inner.tid,
                    alias: Some(d.clone()),
                });
                let mut source = inner.source;
                source.locked |= locked;
                found.push(Exposed {
                    oid: column(&shown, &o),
                    tid: column(&shown, &d),
                    source,
                });
            }
            continue;
        }
        if !t.names_a_relation() {
            continue;
        }
        let Some(table) = cat.get_written(&t.name, t.qualified) else {
            continue;
        };
        let source = Source {
            table: super::opened::Opened::of(cat, table),
            locked,
        };
        found.push(Exposed {
            oid: column(&shown, "tableoid"),
            tid: column(&shown, "ctid"),
            source,
        });
    }
    found
}
