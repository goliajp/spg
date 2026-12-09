//! Every function call a SELECT makes, at any depth: the calls in its
//! expressions, the functions its FROM items read, and those of the
//! statements nested in it. A view's body expanded into it is the view's,
//! not the statement's.

use spg_sql::ast::{CteBody, Expr, FromSlotRef, LimitExpr, SelectItem, SelectStatement, TableRef};

type Call<'f> = dyn FnMut(&str, &[Expr]) + 'f;

/// What a walk of a statement meets: a call, or any expression node.
pub(crate) enum Seen<'a> {
    Call(&'a str, &'a [Expr]),
    Node(&'a Expr),
}

type Visit<'f> = dyn for<'a> FnMut(Seen<'a>) + 'f;

pub(crate) fn each(s: &SelectStatement, f: &mut Call<'_>) {
    visit(s, &mut |x| {
        if let Seen::Call(name, args) = x {
            f(name, args);
        }
    });
}

fn visit(s: &SelectStatement, f: &mut Visit<'_>) {
    for cte in s.ctes.iter().filter(|c| c.view.is_none()) {
        if let CteBody::Select(b) = &cte.body {
            visit(b, f);
        }
    }
    for item in &s.items {
        if let SelectItem::Expr { expr, .. } = item {
            in_expr(expr, f);
        }
    }
    if let Some(from) = &s.from {
        in_item(&from.primary, f);
        for j in &from.joins {
            in_item(&j.table, f);
            j.on.iter().for_each(|on| in_expr(on, f));
        }
    }
    let grouped = s.group_by.iter().flatten();
    let ordered = s.order_by.iter().map(|o| &o.expr);
    let limits = [&s.limit, &s.offset].into_iter().flatten();
    let limits = limits.filter_map(|l| match l {
        LimitExpr::Expr(e) => Some(&**e),
        _ => None,
    });
    s.distinct_on
        .iter()
        .chain(&s.where_)
        .chain(grouped)
        .chain(&s.having)
        .chain(ordered)
        .chain(limits)
        .for_each(|e| in_expr(e, f));
    for (_, peer) in &s.unions {
        visit(peer, f);
    }
}

fn in_expr(e: &Expr, f: &mut Visit<'_>) {
    let f = core::cell::RefCell::new(f);
    let Ok(()) = e.for_each_node::<core::convert::Infallible>(
        &mut |n| {
            (*f.borrow_mut())(Seen::Node(n));
            if let Expr::FunctionCall { name, args, .. } = n {
                (*f.borrow_mut())(Seen::Call(name, args));
            }
            Ok(())
        },
        &mut |sub| {
            visit(sub, &mut **f.borrow_mut());
            Ok(())
        },
    );
}

fn in_item(t: &TableRef, f: &mut Visit<'_>) {
    let named = t.table_fn_call.iter().map(|c| (&c.0, &c.1));
    let zipped = t.rows_from.iter().flatten().map(|(n, args)| (n, args));
    for (name, args) in named.chain(zipped) {
        f(Seen::Call(name, args));
    }
    let Ok(()) = t.try_for_each_slot::<core::convert::Infallible>(&mut |slot| {
        match slot {
            FromSlotRef::Expr(e) => in_expr(e, f),
            FromSlotRef::Select(sub) => visit(sub, f),
        }
        Ok(())
    });
}

/// Every function call a statement of a routine body makes: a SELECT's, or
/// those in the expressions and queries of an INSERT, UPDATE, DELETE or
/// MERGE.
pub(crate) fn each_in_statement(s: &mut spg_sql::ast::Statement, f: &mut Call<'_>) {
    each_seen_in_statement(s, &mut |x| {
        if let Seen::Call(name, args) = x {
            f(name, args);
        }
    });
}

/// Every call and expression node a statement of a routine body holds, as
/// [`each_in_statement`] walks it.
pub(crate) fn each_seen_in_statement(s: &mut spg_sql::ast::Statement, f: &mut Visit<'_>) {
    use crate::substitute::{
        walk_delete_exprs_mut, walk_insert_exprs_mut, walk_merge_exprs_mut, walk_update_exprs_mut,
    };
    use spg_sql::ast::Statement;
    let mut on = |e: &mut Expr| {
        in_expr(e, f);
        Ok(())
    };
    let walked = match s {
        Statement::Select(sel) => {
            visit(sel, f);
            Ok(())
        }
        Statement::Insert(i) => walk_insert_exprs_mut(i, &mut on),
        Statement::Update(u) => walk_update_exprs_mut(u, &mut on),
        Statement::Delete(d) => walk_delete_exprs_mut(d, &mut on),
        Statement::Merge(m) => walk_merge_exprs_mut(m, &mut on),
        _ => Ok(()),
    };
    walked.expect("a walk whose every step succeeds");
}
