//! A view's names, read in the database the view is in. MySQL resolves a
//! table a view's body names without a database in the view's own
//! database, whichever one the session reading it is on: from database
//! `vb`, `select * from va.v` reads `va.t`, not `vb.t`.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CteBody, Expr, SelectItem, SelectStatement, Statement, TableRef};
use spg_storage::{Catalog, ViewDef};

/// The stored body of `view`, its tables named as [`qualify`] does in one a
/// MySQL session made. It is stored as written back out, `'\x62'::bytea`
/// for `X'62'`, which only the stored form reads.
pub(crate) fn body(view: &ViewDef, cat: &Catalog) -> Option<SelectStatement> {
    let Ok(Statement::Select(mut body)) = spg_sql::parser::parse_stored_statement(&view.body)
    else {
        return None;
    };
    qualify(&mut body, &view.name, cat, view.mysql_made);
    Some(body)
}

/// `body`, the view keyed `view`, with each table it names without a
/// database named in the view's (in the session's own, that names the same),
/// in a MySQL session; PostgreSQL's stored body names its schemas.
pub(crate) fn qualify(body: &mut SelectStatement, view: &str, cat: &Catalog, mysql: bool) {
    if !mysql {
        return;
    }
    let own = spg_sql::namespace::database_of(view)
        .filter(|d| !d.is_empty())
        .or(cat.home_database());
    let Some(db) = own.map(String::from) else {
        return;
    };
    select(body, &db, &[]);
}

fn select(s: &mut SelectStatement, db: &str, outer: &[String]) {
    let mut ctes: Vec<String> = outer.to_vec();
    ctes.extend(s.ctes.iter().map(|c| c.name.clone()));
    for c in &mut s.ctes {
        if let CteBody::Select(body) = &mut c.body {
            select(body, db, &ctes);
        }
    }
    if let Some(from) = &mut s.from {
        table(&mut from.primary, db, &ctes);
        for j in &mut from.joins {
            table(&mut j.table, db, &ctes);
            if let Some(on) = &mut j.on {
                exprs(on, db, &ctes);
            }
        }
    }
    for item in &mut s.items {
        if let SelectItem::Expr { expr, .. } = item {
            exprs(expr, db, &ctes);
        }
    }
    let clauses = s.where_.iter_mut().chain(s.having.iter_mut());
    for e in clauses.chain(s.group_by.iter_mut().flatten()) {
        exprs(e, db, &ctes);
    }
    for o in &mut s.order_by {
        exprs(&mut o.expr, db, &ctes);
    }
    for (_, u) in &mut s.unions {
        select(u, db, &ctes);
    }
}

fn table(t: &mut TableRef, db: &str, ctes: &[String]) {
    if let Some(sub) = &mut t.lateral_subquery {
        select(sub, db, ctes);
        return;
    }
    // a stored body writes `public.t`, which is the view's database's `t`
    let named = t.names_a_relation() && !spg_sql::namespace::is_qualified(&t.name);
    if named && !ctes.iter().any(|c| c.eq_ignore_ascii_case(&t.name)) {
        let schema = spg_sql::namespace::PUBLIC;
        t.name = spg_sql::namespace::database_key(db, schema, &t.name);
        t.qualified = true;
    }
}

fn exprs(e: &mut Expr, db: &str, ctes: &[String]) {
    crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| {
        match n {
            Expr::ScalarSubquery(s) | Expr::Exists { subquery: s, .. } => select(s, db, ctes),
            Expr::InSubquery { subquery, .. } => select(subquery, db, ctes),
            _ => {}
        }
        false
    });
}
