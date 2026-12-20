//! `d IS NULL` where MySQL finds the zero dates of a NOT NULL DATE or
//! DATETIME column by it: a condition of the WHERE itself, over a column of
//! a base table no outer join makes NULL. Measured on MySQL 9.7: under NOT
//! or OR, in a projection, in HAVING, ON or over a derived table it is NULL's
//! own test, as it is of a TIMESTAMP.

use spg_sql::ast::{BinOp, ColumnName, Cte, Expr, FromClause, JoinKind, TableRef};
use spg_storage::{Catalog, ColumnSchema, DataType, Value};

/// The conditions of `where_` over the tables of `from`.
pub(super) fn rewrite(where_: &mut Expr, from: &FromClause, cat: &Catalog, ctes: &[Cte]) {
    each_condition(where_, &mut |c| {
        let mut found = None;
        for (t, outer) in sides(from) {
            let Some(col) = column(t, c, cat, ctes) else {
                continue;
            };
            if found.replace(!outer && holds_zero(col)).is_some() {
                return false;
            }
        }
        found == Some(true)
    });
}

/// The conditions of the WHERE of an UPDATE or DELETE of one table.
pub(super) fn rewrite_target(where_: &mut Expr, cols: &[ColumnSchema]) {
    each_condition(where_, &mut |c| {
        crate::describe::columns::column(cols, c).is_some_and(holds_zero)
    });
}

/// Each `column IS NULL` joined by AND that `zero` names, as `column = zero`.
fn each_condition(e: &mut Expr, zero: &mut dyn FnMut(&ColumnName) -> bool) {
    let tested = match e {
        Expr::Binary {
            lhs,
            op: BinOp::And,
            rhs,
        } => {
            each_condition(lhs, zero);
            return each_condition(rhs, zero);
        }
        Expr::IsNull {
            expr,
            negated: false,
        } => expr,
        Expr::FunctionCall { name, args, .. } if name.eq_ignore_ascii_case("isnull") => {
            match args.first_mut() {
                Some(a) => a,
                None => return,
            }
        }
        _ => return,
    };
    let Expr::Column(c) = &*tested else {
        return;
    };
    if !zero(c) {
        return;
    }
    let lhs = alloc::boxed::Box::new(Expr::Column(c.clone()));
    *e = Expr::Binary {
        lhs,
        op: BinOp::Eq,
        rhs: alloc::boxed::Box::new(crate::zero_dates::written(Value::ZeroDate)),
    };
}

fn holds_zero(col: &ColumnSchema) -> bool {
    !col.nullable
        && !col.mysql_declared_timestamp
        && matches!(col.ty, DataType::Date | DataType::Timestamp)
}

/// Each table of `from`, and whether an outer join may make its row NULL.
fn sides(from: &FromClause) -> impl Iterator<Item = (&TableRef, bool)> {
    let after = |n: usize| {
        (from.joins.iter().skip(n)).any(|j| matches!(j.kind, JoinKind::Right | JoinKind::FullOuter))
    };
    let joined = from.joins.iter().enumerate().map(move |(n, j)| {
        let own = matches!(j.kind, JoinKind::Left | JoinKind::FullOuter);
        (&j.table, own || after(n + 1))
    });
    core::iter::once((&from.primary, after(0))).chain(joined)
}

/// The column of the base table `t` that `c` names.
fn column<'c>(
    t: &TableRef,
    c: &ColumnName,
    cat: &'c Catalog,
    ctes: &[Cte],
) -> Option<&'c ColumnSchema> {
    let name = t.alias.as_deref().unwrap_or(&t.name);
    let named = c
        .qualifier
        .as_deref()
        .is_none_or(|q| q.eq_ignore_ascii_case(name));
    let query = t.lateral_subquery.is_some()
        || !t.qualified && ctes.iter().any(|w| w.name.eq_ignore_ascii_case(&t.name));
    if !named || query {
        return None;
    }
    let cols = &cat.get_written(&t.name, t.qualified)?.schema().columns;
    cols.iter().find(|s| s.name.eq_ignore_ascii_case(&c.name))
}
