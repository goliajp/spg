use alloc::vec::Vec;

use spg_sql::ast::{
    CastTarget, Expr, FromClause, FromSlotRef, JoinKind, SelectItem, SelectStatement, Statement,
    TableRef,
};

use super::hex_truths::is_mark;

pub(super) fn marked(expr: &Expr) -> bool {
    matches!(expr, Expr::Cast { target: CastTarget::Named(note), .. } if is_mark(note))
}

pub(super) fn local(expr: &Expr) -> bool {
    expr.for_each_node(
        &mut |e| if marked(e) { Err(()) } else { Ok(()) },
        &mut |_| Ok(()),
    )
    .is_err()
}

pub(crate) fn contains(expr: &Expr) -> bool {
    let mut search = Search {
        pending: Vec::new(),
        all: true,
    };
    search.expression(expr, true) || search.query_blocks()
}

struct Search<'a> {
    pending: Vec<&'a SelectStatement>,
    all: bool,
}

impl<'a> Search<'a> {
    fn expression(&mut self, expr: &'a Expr, scan_marks: bool) -> bool {
        if !scan_marks {
            let _: Result<(), ()> = expr.for_each_subquery(&mut |child| {
                self.pending.push(child);
                Ok(())
            });
            return false;
        }
        expr.for_each_node(
            &mut |e| if marked(e) { Err(()) } else { Ok(()) },
            &mut |child| {
                self.pending.push(child);
                Ok(())
            },
        )
        .is_err()
    }

    fn items(&mut self, items: &'a [SelectItem]) -> bool {
        items.iter().any(
            |item| matches!(item, SelectItem::Expr { expr, .. } if self.expression(expr, self.all)),
        )
    }

    fn scan_from(&mut self, from: &'a FromClause) -> bool {
        self.table(&from.primary)
            || from.joins.iter().any(|join| {
                join.on.as_ref().is_some_and(|on| self.expression(on, true))
                    || self.table(&join.table)
            })
    }

    fn table(&mut self, table: &'a TableRef) -> bool {
        table
            .try_for_each_slot(&mut |slot| match slot {
                FromSlotRef::Select(child) => {
                    self.pending.push(child);
                    Ok(())
                }
                FromSlotRef::Expr(expr) => {
                    if self.expression(expr, self.all) {
                        Err(())
                    } else {
                        Ok(())
                    }
                }
            })
            .is_err()
    }

    fn ctes(&mut self, ctes: &'a [spg_sql::ast::Cte]) {
        self.pending
            .extend(ctes.iter().filter_map(|c| c.body.as_select()));
    }

    fn query_blocks(&mut self) -> bool {
        while let Some(query) = self.pending.pop() {
            self.ctes(&query.ctes);
            self.pending
                .extend(query.unions.iter().map(|(_, peer)| peer));
            if query
                .where_
                .iter()
                .chain(&query.having)
                .any(|e| self.expression(e, true))
                || query.from.iter().any(|from| self.scan_from(from))
                || self.items(&query.items)
                || query
                    .group_by
                    .iter()
                    .flatten()
                    .chain(query.order_by.iter().map(|o| &o.expr))
                    .chain(&query.distinct_on)
                    .chain(&query.window_check_exprs)
                    .chain(query.limit.iter().chain(&query.offset).filter_map(
                        |count| match count {
                            spg_sql::ast::LimitExpr::Expr(expr) => Some(expr.as_ref()),
                            _ => None,
                        },
                    ))
                    .any(|e| self.expression(e, self.all))
            {
                return true;
            }
        }
        false
    }

    fn statement(&mut self, mut stmt: &'a Statement) -> bool {
        while let Statement::Explain(e) = stmt {
            stmt = &e.inner;
        }
        match stmt {
            Statement::Select(query) => self.pending.push(query),
            Statement::CreateMaterializedView(m) if m.as_plain_table => self.pending.push(&m.body),
            Statement::Insert(i) => {
                self.pending.extend(i.select_source.iter().map(|s| &**s));
                self.ctes(&i.ctes);
            }
            Statement::Update(u) => {
                self.ctes(&u.ctes);
                return u.where_.iter().any(|e| self.expression(e, true))
                    || u.from_sources.iter().any(|f| self.scan_from(&f.from))
                    || u.assignments.iter().any(|(_, e)| self.expression(e, false))
                    || self.items(u.returning.as_deref().unwrap_or_default())
                    || self.query_blocks();
            }
            Statement::Delete(d) => {
                self.ctes(&d.ctes);
                return d.where_.iter().any(|e| self.expression(e, true))
                    || d.using.iter().any(|f| self.scan_from(&f.from))
                    || self.items(d.returning.as_deref().unwrap_or_default())
                    || self.query_blocks();
            }
            _ => return false,
        }
        self.query_blocks()
    }
}

pub(crate) fn candidate(stmt: &Statement) -> bool {
    Search {
        pending: Vec::new(),
        all: false,
    }
    .statement(stmt)
}

/// Keep the written ON scopes and constant conjuncts until their conditions are read.
pub(crate) fn leading_join_conditions(query: &SelectStatement) -> bool {
    let Some(from) = &query.from else {
        return false;
    };
    from.joins
        .iter()
        .take_while(|join| matches!(join.kind, JoinKind::Inner))
        .filter_map(|join| join.on.as_ref())
        .any(|on| {
            let mut search = Search {
                pending: Vec::new(),
                all: false,
            };
            search.expression(on, true) || search.query_blocks()
        })
}

/// A pull-up would combine conditions that are read in separate blocks.
pub(crate) fn derived_conditions(query: &SelectStatement, source: &TableRef) -> bool {
    source.lateral_subquery.as_ref().is_some_and(|inner| {
        inner
            .where_
            .iter()
            .chain(&query.where_)
            .chain(&query.having)
            .any(local)
    })
}

#[cfg(test)]
mod tests;
