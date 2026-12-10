//! The names an INSERT's, UPDATE's, DELETE's and MERGE's own levels reach.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    Expr, FromClause, MergeAction, MergeStatement, OnConflictAction, SelectItem, SelectStatement,
    TableRef,
};

use spg_sql::namespace::{is_qualified, relname};
use spg_storage::shown_relname;

use super::{
    Scope, Scopes, add, add_alias, add_from, add_target, ctes, expr, from_slots, items, select,
};

/// The values of a VALUES list that may hold a query.
pub(super) fn values(rows: &mut [Vec<Expr>]) -> impl Iterator<Item = &mut Expr> {
    (rows.iter_mut().flatten()).filter(|e| !matches!(e, Expr::Literal(_) | Expr::Placeholder(_)))
}

pub(super) fn insert(i: &mut spg_sql::ast::InsertStatement, scopes: &mut Scopes<'_>) {
    let with = scopes.ctes.len();
    ctes(&mut i.ctes, scopes);
    if let Some(src) = &mut i.select_source {
        select(src, scopes);
    }
    for e in values(&mut i.rows) {
        expr(e, scopes);
    }
    let mut level = Scope::new();
    add_target(&mut level, (&i.table, i.table_qualified), i.alias.as_ref());
    scopes.levels.push(level);
    if let Some(r) = &mut i.returning {
        items(r, scopes);
    }
    if let Some(oc) = &mut i.on_conflict
        && let OnConflictAction::Update {
            assignments,
            where_,
        } = &mut oc.action
    {
        for e in assignments.iter_mut().map(|(_, e)| e).chain(where_) {
            expr(e, scopes);
        }
    }
    scopes.levels.pop();
    scopes.ctes.truncate(with);
}

pub(super) fn update(u: &mut spg_sql::ast::UpdateStatement, scopes: &mut Scopes<'_>) {
    let with = scopes.ctes.len();
    ctes(&mut u.ctes, scopes);
    let mut level = Scope::new();
    add_target(&mut level, (&u.table, u.table_qualified), u.alias.as_ref());
    if let Some(f) = &mut u.from_sources {
        add_from(&mut level, &mut f.from);
    }
    scopes.levels.push(level);
    if let Some(f) = &mut u.from_sources {
        from_slots(&mut f.from, scopes);
        if let Some(w) = &mut f.sub_where {
            expr(w, scopes);
        }
    }
    for (_, e) in &mut u.assignments {
        expr(e, scopes);
    }
    if let Some(w) = &mut u.where_ {
        expr(w, scopes);
    }
    if let Some(r) = &mut u.returning {
        items(r, scopes);
    }
    scopes.levels.pop();
    scopes.ctes.truncate(with);
}

pub(super) fn delete(d: &mut spg_sql::ast::DeleteStatement, scopes: &mut Scopes<'_>) {
    let with = scopes.ctes.len();
    ctes(&mut d.ctes, scopes);
    let mut level = Scope::new();
    add_target(&mut level, (&d.table, d.table_qualified), d.alias.as_ref());
    if let Some(u) = &mut d.using {
        add_from(&mut level, &mut u.from);
    }
    scopes.levels.push(level);
    if let Some(u) = &mut d.using {
        from_slots(&mut u.from, scopes);
        if let Some(w) = &mut u.sub_where {
            expr(w, scopes);
        }
    }
    if let Some(w) = &mut d.where_ {
        expr(w, scopes);
    }
    if let Some(r) = &mut d.returning {
        items(r, scopes);
    }
    scopes.levels.pop();
    scopes.ctes.truncate(with);
}

/// `SELECT * FROM name`, how a MERGE reads the view it names as its source.
fn read_whole(name: String) -> SelectStatement {
    let from = TableRef {
        qualified: is_qualified(&name),
        name,
        ..TableRef::default()
    };
    SelectStatement {
        items: alloc::vec![SelectItem::Wildcard],
        from: Some(FromClause {
            primary: from,
            joins: Vec::new(),
        }),
        ..SelectStatement::default()
    }
}

/// A MERGE names its two relations by their own names, which become their
/// aliases, not by their keys.
pub(super) fn merge(m: &mut MergeStatement, scopes: &mut Scopes<'_>) {
    let with = scopes.ctes.len();
    ctes(&mut m.ctes, scopes);
    let mut level = Scope::new();
    for (alias, relation) in [
        (&mut m.target_alias, &m.target),
        (&mut m.source_alias, &m.source),
    ] {
        match alias {
            Some(a) => add_alias(&mut level, a, relation),
            // an unaliased subquery has no name
            None if relation.is_empty() => {}
            None => {
                let name = String::from(shown_relname(relation));
                add(&mut level, name.clone(), None, Some(relation.clone()));
                *alias = Some(name);
            }
        }
    }
    if m.source_select.is_none() && !m.ctes.iter().any(|c| c.name == m.source) {
        // a routine's body has a temporary view's key, which no path finds
        let shown = match shown_relname(&m.source) {
            own if own != relname(&m.source) => own,
            _ => &m.source,
        };
        if scopes.cat.has_view(shown) {
            let mut read = read_whole(scopes.cat.view_key(shown));
            // a temporary view is read by its key: a table has its name
            if let Some(f) = read.from.as_mut().filter(|f| f.primary.name != shown) {
                f.primary.qualified = true;
            }
            m.source_select = Some(Box::new(read));
            m.source.clear();
        }
    }
    if let Some(src) = &mut m.source_select {
        select(src, scopes);
    }
    // a WHEN clause does not see every row
    scopes.item_named.set(true);
    scopes.levels.push(level);
    expr(&mut m.on, scopes);
    for clause in &mut m.clauses {
        if let Some(c) = &mut clause.condition {
            expr(c, scopes);
        }
        match &mut clause.action {
            MergeAction::Insert { values, .. } => values.iter_mut().for_each(|v| expr(v, scopes)),
            MergeAction::Update { assignments } => {
                (assignments.iter_mut()).for_each(|(_, v)| expr(v, scopes));
            }
            MergeAction::Delete | MergeAction::DoNothing => {}
        }
    }
    if let Some(r) = &mut m.returning {
        items(r, scopes);
    }
    scopes.levels.pop();
    scopes.ctes.truncate(with);
}
