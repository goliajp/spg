//! Which column of a grouped query is read outside its grouping: one the
//! select list, ORDER BY or HAVING reads itself, or one a subquery reads
//! from the grouped query's row.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, CteBody, Expr, SelectItem, SelectStatement, TableRef};
use spg_storage::ColumnSchema;

use crate::from_names::{Item, Level, Names, Place, With};

use super::outer_aggregates::{is_aggregate_call, reads_only};
use super::{column_is_key_determined, column_ref_is_input, is_aggregate_name};

/// v7.39 (round 620) — PG's strict GROUP BY rule, and the diagnosis it earns.
///
/// `SELECT id, count(*) FROM dc` answered `column "id" does not exist`. The
/// column plainly exists; what it is not is grouped. The message came out that
/// way because there was no rule at all — the grouped row carries only the
/// grouping keys and the aggregates, so the reference simply failed to resolve
/// at evaluation time, and the resolver said the only thing it knew. A user
/// reading it goes looking for a typo or a missing table.
///
/// Returns the first bare column reference that is a real input column, is not
/// covered by a grouping expression, and is not inside an aggregate. Variants
/// this walker does not descend into are left alone, so an uncovered nesting
/// keeps the old behaviour rather than inventing an error: under-reporting is
/// the status quo, over-reporting would break queries that run today.
pub(super) fn first_ungrouped_column<'a>(
    e: &'a Expr,
    group_exprs: &[Expr],
    columns: &[ColumnSchema],
    licensed: &[alloc::string::String],
) -> Option<&'a spg_sql::ast::ColumnName> {
    if group_exprs.iter().any(|g| g == e) {
        return None;
    }
    let rec = |x: &'a Expr| first_ungrouped_column(x, group_exprs, columns, licensed);
    match e {
        Expr::Column(c) => {
            (column_ref_is_input(c, columns) && !column_is_key_determined(c, licensed)).then_some(c)
        }
        // An aggregate's arguments are exactly what does not need grouping.
        Expr::FunctionCall { name, .. } if is_aggregate_name(&name.to_ascii_lowercase()) => None,
        Expr::AggregateOrdered { .. } => None,
        // A subquery carries its own scope and its own rules.
        Expr::ScalarSubquery(_) | Expr::Exists { .. } | Expr::InSubquery { .. } => None,
        Expr::FunctionCall { args, .. } => args.iter().find_map(rec),
        Expr::Binary { lhs, rhs, .. } => rec(lhs).or_else(|| rec(rhs)),
        Expr::Unary { expr, .. }
        | Expr::Cast { expr, .. }
        | Expr::IsNull { expr, .. }
        | Expr::BoolTest { expr, .. } => rec(expr),
        Expr::Like { expr, pattern, .. } => rec(expr).or_else(|| rec(pattern)),
        Expr::InList { expr, list, .. } => rec(expr).or_else(|| list.iter().find_map(rec)),
        // a release before 9.2.0 looked into none of these
        Expr::Array(_)
        | Expr::ArraySubscript { .. }
        | Expr::ArraySlice { .. }
        | Expr::AnyAll { .. }
        | Expr::Collate { .. }
        | Expr::FieldAccess { .. }
        | Expr::Extract { .. }
            if crate::replay_mode::older_release() =>
        {
            None
        }
        Expr::Array(items) => items.iter().find_map(rec),
        Expr::ArraySubscript { target, index } => rec(target).or_else(|| rec(index)),
        Expr::ArraySlice { target, lo, hi } => rec(target)
            .or_else(|| lo.as_deref().and_then(rec))
            .or_else(|| hi.as_deref().and_then(rec)),
        Expr::AnyAll { expr, array, .. } => rec(expr).or_else(|| rec(array)),
        Expr::Collate { expr, .. }
        | Expr::FieldAccess { base: expr, .. }
        | Expr::Extract { source: expr, .. } => rec(expr),
        Expr::Case {
            operand,
            branches,
            else_branch,
        } => operand
            .as_deref()
            .and_then(rec)
            .or_else(|| branches.iter().find_map(|(w, t)| rec(w).or_else(|| rec(t))))
            .or_else(|| else_branch.as_deref().and_then(rec)),
        _ => None,
    }
}

/// What a subquery's own FROM supplies: the names its tables answer to, and
/// its column names when they are knowable.
pub(super) struct Scope {
    tables: Vec<String>,
    columns: Option<BTreeSet<String>>,
    mysql: bool,
}

impl Scope {
    pub(super) fn of(s: &SelectStatement, names: Names<'_>) -> Self {
        let name = |t: &TableRef| {
            let written = spg_sql::namespace::bare_of(&t.name);
            t.alias.clone().unwrap_or_else(|| written.into())
        };
        let columns = crate::subquery::inner_scope_column_names(s, names.catalog);
        Self {
            tables: crate::from_names::tables(s).map(name).collect(),
            columns: columns.or_else(|| names.all_of(s)),
            mysql: names.mysql,
        }
    }

    // a scope whose columns are not knowable supplies every bare name, so
    // nothing is refused on a guess
    pub(super) fn supplies(&self, c: &ColumnName) -> bool {
        let folded = |n: &BTreeSet<String>| n.iter().any(|n| n.eq_ignore_ascii_case(&c.name));
        match &c.qualifier {
            Some(q) => self.tables.iter().any(|t| t.eq_ignore_ascii_case(q)),
            None if c.token.is_whole_row() => self.tables.contains(&c.name),
            None => (self.columns.as_ref())
                .is_none_or(|n| n.contains(&c.name) || self.mysql && folded(n)),
        }
    }
}

/// Whether the key `g` is computed with its subqueries. A release before
/// 9.2.0 ran none in a key: a row that reached one was refused, and one an
/// `OR` stopped short of it was not.
pub(super) fn key_reads_subquery(g: &Expr) -> bool {
    crate::expr_has_subquery(g) && !crate::replay_mode::older_release()
}

/// The first column a subquery in `e` reads from the grouped query's row
/// and `ungrouped` refuses: `select k, (select v) from t group by k`. A
/// subquery in an aggregate's argument reads the input rows, and may.
pub(super) fn subquery_ungrouped_column(
    e: &Expr,
    ungrouped: &dyn Fn(&ColumnName) -> bool,
    names: Names<'_>,
) -> Option<ColumnName> {
    // a release before 9.2.0 left it to the row that read it
    if crate::replay_mode::older_release() {
        return None;
    }
    let mut subs = Vec::new();
    let _ = e.clone().for_each_node_mut::<()>(
        &mut |n| {
            if is_aggregate_call(n) {
                *n = Expr::Literal(spg_sql::ast::Literal::Null);
            }
            Ok(())
        },
        &mut |s| {
            subs.push(s.clone());
            Ok(())
        },
    );
    // the walk takes the right-hand side first
    subs.iter()
        .rev()
        .find_map(|s| in_select(s, Place::default(), ungrouped, names))
}

/// The check of one subquery, which stands at `at`. A scope with a column
/// that cannot be listed supplies every bare name, so nothing is refused on
/// a guess.
fn in_select(
    s: &SelectStatement,
    at: Place<'_>,
    ungrouped: &dyn Fn(&ColumnName) -> bool,
    names: Names<'_>,
) -> Option<ColumnName> {
    let queries = &names.with(&s.ctes, at.with);
    let outer = Place {
        with: Some(&With {
            queries,
            outer: at.with,
        }),
        ..at
    };
    let tables: Vec<&TableRef> = crate::from_names::tables(s).collect();
    let from: Vec<Item> = (tables.iter()).map(|t| names.item(t, outer.with)).collect();
    let level = Some(&Level {
        from: &from,
        outer: at.level,
    });
    let here = Place { level, ..outer };
    let level = Some(&Level {
        from: &[names.outputs(&s.items)],
        outer: here.level,
    });
    let outputs = Place { level, ..outer };
    let having = if names.mysql { outputs } else { here };
    let items = s.items.iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    let joins = s.from.iter().flat_map(|f| &f.joins);
    let sorts = (s.order_by.iter().map(|o| &o.expr)).chain(&s.distinct_on);
    let own = (items.chain(&s.where_).map(|e| (e, here)))
        .chain((s.group_by.iter().flatten()).map(|e| (e, outputs)))
        .chain(s.having.iter().map(|e| (e, having)))
        .chain(sorts.map(|e| (e, outputs)))
        .chain(joins.filter_map(|j| j.on.as_ref()).map(|e| (e, here)));
    let mut bodies = tables.iter().enumerate().filter_map(|(i, t)| {
        let level = Some(&Level {
            from: &from[..i],
            outer: at.level,
        });
        let at = if t.lateral {
            Place { level, ..outer }
        } else {
            outer
        };
        in_select(t.lateral_subquery.as_deref()?, at, ungrouped, names)
    });
    let ctes = s.ctes.iter().filter_map(|c| match &c.body {
        CteBody::Select(body) => Some(body),
        _ => None,
    });
    let mut beside = ctes.chain(s.unions.iter().map(|(_, peer)| peer));
    own.chain(crate::from_call_args::all(s).map(|e| (e, here)))
        .find_map(|(e, at)| in_expr(e, at, ungrouped, names))
        .or_else(|| bodies.next())
        .or_else(|| beside.find_map(|s| in_select(s, outer, ungrouped, names)))
}

fn in_expr(
    e: &Expr,
    at: Place<'_>,
    ungrouped: &dyn Fn(&ColumnName) -> bool,
    names: Names<'_>,
) -> Option<ColumnName> {
    let outer = |c: &ColumnName| !at.may_supply(names, c);
    let mut e = e.clone();
    // an aggregate of the grouped query's columns alone is that query's own
    let _ = e.for_each_node_mut::<()>(
        &mut |n| {
            if is_aggregate_call(n) && reads_only(n, &outer, names) {
                *n = Expr::Literal(spg_sql::ast::Literal::Null);
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
    let mut found = Vec::new();
    let mut nested = Vec::new();
    let _ = e.for_each_node_mut::<()>(
        &mut |n| {
            if let Expr::Column(c) = n
                && outer(c)
                && ungrouped(c)
            {
                found.push(c.clone());
            }
            Ok(())
        },
        &mut |s| {
            nested.push(s.clone());
            Ok(())
        },
    );
    // leaves come out in reverse written order
    found.pop().or_else(|| {
        nested
            .iter()
            .rev()
            .find_map(|s| in_select(s, at, ungrouped, names))
    })
}

/// `group_exprs` with every column a subquery in the list, ORDER BY or
/// HAVING reads from the grouped row. The grouping check lets through only
/// what the grouping covers or a grouped primary key determines, so as keys
/// they split no group, and the subquery reads them off the grouped row.
pub(super) fn with_subquery_columns(
    stmt: &SelectStatement,
    mut group_exprs: Vec<Expr>,
    spell: &dyn Fn(&ColumnName) -> ColumnName,
    names: Names<'_>,
) -> Vec<Expr> {
    let read = core::cell::RefCell::new(Vec::new());
    let note = |c: &ColumnName| {
        read.borrow_mut().push(Expr::Column(spell(c)));
        false
    };
    let items = stmt.items.iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    for e in items
        .chain(stmt.order_by.iter().map(|o| &o.expr))
        .chain(&stmt.having)
    {
        subquery_ungrouped_column(e, &note, names);
    }
    group_exprs.extend(read.into_inner());
    group_exprs
}
