//! The rename a plain SELECT marks its schema-qualified references to its
//! WITH queries' namesakes with: it reaches what `collect_read_tables` finds.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    CteBody, DeleteStatement, Expr, InsertStatement, MergeAction, MergeStatement, OnConflictAction,
    SelectItem, SelectStatement, TableRef, UpdateStatement,
};

fn rename_rel_in_table_ref(t: &mut TableRef, old: &str, new: &str) {
    if let Some(sub) = &mut t.lateral_subquery {
        rename_rel_in_select(sub, old, new);
        return;
    }
    if !t.names_a_relation() {
        // The synthetic sources aren't tables, but their argument
        // expressions may carry subqueries that read the name.
        if let Some(e) = &mut t.unnest_expr {
            rename_rel_in_expr(e, old, new);
        }
        let rows_from = t.rows_from.iter_mut().flatten().flat_map(|(_, a)| a);
        for a in t.generate_series_args.iter_mut().flatten().chain(rows_from) {
            rename_rel_in_expr(a, old, new);
        }
        if let Some((_, e)) = &mut t.jsonb_each_text_arg {
            rename_rel_in_expr(e, old, new);
        }
        if let Some(b) = &mut t.table_fn_call {
            for a in &mut b.1 {
                rename_rel_in_expr(a, old, new);
            }
        }
        return;
    }
    // a name written with its schema means the relation, never a CTE
    if t.qualified {
        super::mark(t, old);
        return;
    }
    if t.name.eq_ignore_ascii_case(old) {
        // Keep the user-visible alias: an unaliased table ref is referred
        // to by its name in column qualifiers, which must keep resolving.
        if t.alias.is_none() {
            t.alias = Some(t.name.clone());
        }
        t.name = new.into();
    }
}

fn rename_rel_in_expr(e: &mut Expr, old: &str, new: &str) {
    crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| match n {
        Expr::ScalarSubquery(s) => {
            rename_rel_in_select(s, old, new);
            true
        }
        Expr::Exists { subquery, .. } => {
            rename_rel_in_select(subquery, old, new);
            true
        }
        Expr::InSubquery { expr, subquery, .. } => {
            rename_rel_in_expr(expr, old, new);
            rename_rel_in_select(subquery, old, new);
            true
        }
        Expr::RowInSubquery { row, subquery, .. } | Expr::RowCmpSubquery { row, subquery, .. } => {
            for x in row {
                rename_rel_in_expr(x, old, new);
            }
            rename_rel_in_select(subquery, old, new);
            true
        }
        _ => false,
    });
}

pub(super) fn rename_rel_in_select(s: &mut SelectStatement, old: &str, new: &str) {
    // A nested WITH redefining the name owns it for this whole subtree.
    if s.ctes.iter().any(|c| c.name.eq_ignore_ascii_case(old)) {
        return;
    }
    for cte in &mut s.ctes {
        rename_rel_in_cte_body(&mut cte.body, old, new);
    }
    if let Some(from) = &mut s.from {
        rename_rel_in_table_ref(&mut from.primary, old, new);
        for j in &mut from.joins {
            rename_rel_in_table_ref(&mut j.table, old, new);
            if let Some(on) = &mut j.on {
                rename_rel_in_expr(on, old, new);
            }
        }
    }
    for item in &mut s.items {
        if let SelectItem::Expr { expr, .. } = item {
            rename_rel_in_expr(expr, old, new);
        }
    }
    if let Some(w) = &mut s.where_ {
        rename_rel_in_expr(w, old, new);
    }
    if let Some(h) = &mut s.having {
        rename_rel_in_expr(h, old, new);
    }
    if let Some(gs) = &mut s.group_by {
        for g in gs {
            rename_rel_in_expr(g, old, new);
        }
    }
    for o in &mut s.order_by {
        rename_rel_in_expr(&mut o.expr, old, new);
    }
    for (_, peer) in &mut s.unions {
        rename_rel_in_select(peer, old, new);
    }
}

fn rename_rel_in_returning(items: &mut Option<Vec<SelectItem>>, old: &str, new: &str) {
    if let Some(items) = items {
        for it in items.iter_mut() {
            if let SelectItem::Expr { expr, .. } = it {
                rename_rel_in_expr(expr, old, new);
            }
        }
    }
}

fn rename_rel_in_insert(i: &mut InsertStatement, old: &str, new: &str) {
    // `i.table` is the DML target — never renamed.
    for row in &mut i.rows {
        for e in row {
            rename_rel_in_expr(e, old, new);
        }
    }
    if let Some(src) = &mut i.select_source {
        rename_rel_in_select(src, old, new);
    }
    if let Some(oc) = &mut i.on_conflict
        && let OnConflictAction::Update {
            assignments,
            where_,
        } = &mut oc.action
    {
        for (_, e) in assignments {
            rename_rel_in_expr(e, old, new);
        }
        if let Some(w) = where_ {
            rename_rel_in_expr(w, old, new);
        }
    }
    rename_rel_in_returning(&mut i.returning, old, new);
}

fn rename_rel_in_update(u: &mut UpdateStatement, old: &str, new: &str) {
    for (_, e) in &mut u.assignments {
        rename_rel_in_expr(e, old, new);
    }
    if let Some(w) = &mut u.where_ {
        rename_rel_in_expr(w, old, new);
    }
    rename_rel_in_returning(&mut u.returning, old, new);
}

fn rename_rel_in_delete(d: &mut DeleteStatement, old: &str, new: &str) {
    if let Some(w) = &mut d.where_ {
        rename_rel_in_expr(w, old, new);
    }
    rename_rel_in_returning(&mut d.returning, old, new);
}

fn rename_rel_in_merge(m: &mut MergeStatement, old: &str, new: &str) {
    // `m.target` is the DML target — never renamed. The SOURCE is a read.
    if let Some(src) = &mut m.source_select {
        rename_rel_in_select(src, old, new);
    } else if m.source.eq_ignore_ascii_case(old) {
        if m.source_alias.is_none() {
            m.source_alias = Some(String::from(m.source_name()));
        }
        m.source = new.into();
    }
    rename_rel_in_expr(&mut m.on, old, new);
    for cl in &mut m.clauses {
        if let Some(c) = &mut cl.condition {
            rename_rel_in_expr(c, old, new);
        }
        match &mut cl.action {
            MergeAction::Insert { values, .. } => {
                for v in values {
                    rename_rel_in_expr(v, old, new);
                }
            }
            MergeAction::Update { assignments } => {
                for (_, e) in assignments {
                    rename_rel_in_expr(e, old, new);
                }
            }
            MergeAction::Delete | MergeAction::DoNothing => {}
        }
    }
    rename_rel_in_returning(&mut m.returning, old, new);
}

fn rename_rel_in_cte_body(body: &mut CteBody, old: &str, new: &str) {
    match body {
        CteBody::Select(s) => rename_rel_in_select(s, old, new),
        CteBody::Insert(b) => rename_rel_in_insert(b, old, new),
        CteBody::Update(b) => rename_rel_in_update(b, old, new),
        CteBody::Delete(b) => rename_rel_in_delete(b, old, new),
        CteBody::Merge(b) => rename_rel_in_merge(b, old, new),
    }
}
