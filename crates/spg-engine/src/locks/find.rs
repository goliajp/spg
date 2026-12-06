//! Where a statement asks for row locks below its own top level.

use spg_sql::ast::{CteBody, Expr, Statement};

/// 9.2.0 — the strength of the first locking clause below the statement's
/// own top-level SELECT: in a CTE, a FROM subquery, a UNION arm or an
/// expression subquery. `stmt` is only read (the walkers take `&mut`).
pub(crate) fn nested_locking_strength(stmt: &mut Statement) -> Option<spg_sql::ast::LockStrength> {
    if let Statement::Explain(e) = stmt
        && e.executed_dml().is_some()
    {
        return nested_locking_strength(&mut e.inner);
    }
    let found = core::cell::Cell::new(None);
    let note = |s: &spg_sql::ast::SelectStatement| {
        if found.get().is_none() {
            found.set(first_lock(s));
        }
    };
    if let Statement::Select(s) = stmt {
        let top = s.locking.take();
        note(s);
        s.locking = top;
    }
    let mut on_expr = |e: &mut Expr| -> Result<(), crate::EngineError> {
        e.for_each_node_mut::<crate::EngineError>(&mut |_| Ok(()), &mut |sub| {
            if found.get().is_none() {
                found.set(deep_lock(sub));
            }
            Ok(())
        })
    };
    let _ = match stmt {
        Statement::Select(s) => crate::substitute::walk_select_exprs_mut(s, &mut on_expr),
        Statement::Insert(i) => crate::substitute::walk_insert_exprs_mut(i, &mut on_expr),
        Statement::Update(u) => crate::substitute::walk_update_exprs_mut(u, &mut on_expr),
        Statement::Delete(d) => crate::substitute::walk_delete_exprs_mut(d, &mut on_expr),
        Statement::Merge(m) => {
            if let Some(src) = m.source_select.as_deref_mut()
                && found.get().is_none()
            {
                found.set(deep_lock(src));
            }
            crate::substitute::walk_merge_exprs_mut(m, &mut on_expr)
        }
        _ => Ok(()),
    };
    found.get()
}

/// The first locking clause of `s`, below it, or in a subquery of any of
/// their expressions, at any depth.
pub(super) fn deep_lock(
    s: &mut spg_sql::ast::SelectStatement,
) -> Option<spg_sql::ast::LockStrength> {
    if let Some(l) = first_lock(s) {
        return Some(l);
    }
    let found = core::cell::Cell::new(None);
    let _ = crate::substitute::walk_select_exprs_mut(s, &mut |e| {
        e.for_each_node_mut::<crate::EngineError>(&mut |_| Ok(()), &mut |sub| {
            if found.get().is_none() {
                found.set(deep_lock(sub));
            }
            Ok(())
        })
    });
    found.get()
}

/// The first locking clause of `s` itself or below it (FROM subqueries,
/// UNION arms, CTEs).
fn first_lock(s: &spg_sql::ast::SelectStatement) -> Option<spg_sql::ast::LockStrength> {
    if let Some(l) = &s.locking {
        return Some(l.strength);
    }
    if let Some(f) = &s.from {
        for t in core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)) {
            if let Some(q) = t.lateral_subquery.as_deref()
                && let Some(l) = first_lock(q)
            {
                return Some(l);
            }
        }
    }
    s.unions
        .iter()
        .find_map(|(_, q)| first_lock(q))
        .or_else(|| {
            s.ctes.iter().find_map(|c| match &c.body {
                CteBody::Select(q) => first_lock(q),
                _ => None,
            })
        })
}
