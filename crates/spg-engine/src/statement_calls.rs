//! Every function call a SELECT makes, at any depth: the calls in its
//! expressions, the functions its FROM items read, and those of the
//! statements nested in it. A view's body expanded into it is the view's,
//! not the statement's.

use spg_sql::ast::{CteBody, Expr, FromSlotRef, LimitExpr, SelectItem, SelectStatement, TableRef};

type Call<'f> = dyn FnMut(&str, &[Expr]) + 'f;

pub(crate) fn each(s: &SelectStatement, f: &mut Call<'_>) {
    for cte in s.ctes.iter().filter(|c| c.view.is_none()) {
        if let CteBody::Select(b) = &cte.body {
            each(b, f);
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
        each(peer, f);
    }
}

fn in_expr(e: &Expr, f: &mut Call<'_>) {
    let f = core::cell::RefCell::new(f);
    let Ok(()) = e.for_each_node::<core::convert::Infallible>(
        &mut |n| {
            if let Expr::FunctionCall { name, args, .. } = n {
                (*f.borrow_mut())(name, args);
            }
            Ok(())
        },
        &mut |sub| {
            each(sub, &mut **f.borrow_mut());
            Ok(())
        },
    );
}

fn in_item(t: &TableRef, f: &mut Call<'_>) {
    let named = t.table_fn_call.iter().map(|c| (&c.0, &c.1));
    let zipped = t.rows_from.iter().flatten().map(|(n, args)| (n, args));
    for (name, args) in named.chain(zipped) {
        f(name, args);
    }
    let Ok(()) = t.try_for_each_slot::<core::convert::Infallible>(&mut |slot| {
        match slot {
            FromSlotRef::Expr(e) => in_expr(e, f),
            FromSlotRef::Select(sub) => each(sub, f),
        }
        Ok(())
    });
}
