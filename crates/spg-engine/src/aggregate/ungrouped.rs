//! Which column of a grouped query is read outside its grouping: one the
//! select list, ORDER BY or HAVING reads itself, or one a subquery reads
//! from the grouped query's row.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, SelectItem, SelectStatement};
use spg_storage::ColumnSchema;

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
}

impl Scope {
    pub(super) fn of(s: &SelectStatement, cat: &spg_storage::Catalog) -> Self {
        let tables = s
            .from
            .iter()
            .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)))
            .map(|t| {
                t.alias
                    .clone()
                    .unwrap_or_else(|| spg_sql::namespace::bare_of(&t.name).into())
            })
            .collect();
        let columns = crate::subquery::inner_scope_column_names(s, cat);
        Self { tables, columns }
    }

    // a scope whose columns are not knowable supplies every bare name, so
    // nothing is refused on a guess
    pub(super) fn supplies(&self, c: &ColumnName) -> bool {
        match &c.qualifier {
            Some(q) => self.tables.iter().any(|t| t.eq_ignore_ascii_case(q)),
            None => self.columns.as_ref().is_none_or(|n| n.contains(&c.name)),
        }
    }
}

/// The first column a subquery in `e` reads from the grouped query's row
/// and `ungrouped` refuses: `select k, (select v) from t group by k`. A
/// subquery in an aggregate's argument reads the input rows, and may.
pub(super) fn subquery_ungrouped_column(
    e: &Expr,
    ungrouped: &dyn Fn(&ColumnName) -> bool,
    cat: &spg_storage::Catalog,
) -> Option<ColumnName> {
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
        .find_map(|s| in_select(s, &mut Vec::new(), ungrouped, cat))
}

fn in_select(
    s: &SelectStatement,
    scopes: &mut Vec<Scope>,
    ungrouped: &dyn Fn(&ColumnName) -> bool,
    cat: &spg_storage::Catalog,
) -> Option<ColumnName> {
    scopes.push(Scope::of(s, cat));
    let items = s.items.iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    let joins = s.from.iter().flat_map(|f| &f.joins);
    let found = items
        .chain(&s.where_)
        .chain(s.group_by.iter().flatten())
        .chain(&s.having)
        .chain(s.order_by.iter().map(|o| &o.expr))
        .chain(joins.clone().filter_map(|j| j.on.as_ref()))
        .find_map(|e| in_expr(e, scopes, ungrouped, cat))
        .or_else(|| {
            let from = s.from.iter().flat_map(|f| core::iter::once(&f.primary));
            from.chain(joins.map(|j| &j.table))
                .filter_map(|t| t.lateral_subquery.as_deref())
                .find_map(|body| in_select(body, scopes, ungrouped, cat))
        });
    scopes.pop();
    found.or_else(|| {
        s.unions
            .iter()
            .find_map(|(_, peer)| in_select(peer, scopes, ungrouped, cat))
    })
}

fn in_expr(
    e: &Expr,
    scopes: &mut Vec<Scope>,
    ungrouped: &dyn Fn(&ColumnName) -> bool,
    cat: &spg_storage::Catalog,
) -> Option<ColumnName> {
    let outer = |c: &ColumnName| !scopes.iter().any(|s| s.supplies(c));
    let mut e = e.clone();
    // an aggregate of the grouped query's columns alone is that query's own
    let _ = e.for_each_node_mut::<()>(
        &mut |n| {
            if is_aggregate_call(n) && reads_only(n, &outer, cat) {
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
            .find_map(|s| in_select(s, scopes, ungrouped, cat))
    })
}

/// `group_exprs` with every column a subquery in the list, ORDER BY or
/// HAVING reads from the grouped row. The grouping check lets through only
/// what the grouping covers or a grouped primary key determines, so as keys
/// they split no group, and the subquery reads them off the grouped row.
pub(super) fn with_subquery_columns(
    stmt: &SelectStatement,
    mut group_exprs: Vec<Expr>,
    cat: &spg_storage::Catalog,
) -> Vec<Expr> {
    let read = core::cell::RefCell::new(Vec::new());
    let note = |c: &ColumnName| {
        read.borrow_mut().push(Expr::Column(c.clone()));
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
        subquery_ungrouped_column(e, &note, cat);
    }
    group_exprs.extend(read.into_inner());
    group_exprs
}

/// The names FROM items of `stmt` are read whole by (`to_json(b)`), none
/// a column of the input also has: listed as input columns, so a whole
/// row outside an aggregate is refused as ungrouped, as `b.*`.
pub(super) fn whole_rows(
    stmt: &spg_sql::ast::SelectStatement,
    columns: &[ColumnSchema],
) -> Vec<ColumnSchema> {
    let Some(from) = &stmt.from else {
        return Vec::new();
    };
    let items = core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table));
    items
        .map(|t| {
            t.alias.clone().unwrap_or_else(|| {
                alloc::string::String::from(spg_sql::namespace::relname(&t.name))
            })
        })
        .filter(|n| !columns.iter().any(|c| c.name.eq_ignore_ascii_case(n)))
        .map(|n| ColumnSchema::new(n, spg_storage::DataType::Text, true))
        .collect()
}
