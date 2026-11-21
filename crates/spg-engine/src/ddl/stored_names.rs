//! The expressions a table keeps (a column's default, a generated column,
//! a CHECK, an index's expression and predicate, and a domain's, a
//! policy's and a trigger's) name the user functions,
//! types and operators the search path reached when they were made, as a
//! view does and as PostgreSQL 18.6 does: a later path, or a namesake made
//! in a schema ahead on it, changes nothing. They are stored bound to their
//! schemas, and shown bare where the session's path reaches the same one.

use spg_sql::ast::{
    AlterDomainAction, AlterTableTarget, ColumnDef, Expr, Statement, TableConstraint,
};
use spg_storage::Catalog;

use super::{view_operators, view_routines};

/// Bind what each expression `e` and its subqueries name.
pub(crate) fn bind_expr(e: &mut Expr, cat: &Catalog) {
    walk(e, &mut |n| {
        view_routines::bind_node(n, cat);
        view_operators::bind_node(n, cat);
    });
}

/// Write each bound name of `e` bare where `cat`'s path reaches it.
pub(crate) fn write_expr_for_path(e: &mut Expr, cat: &Catalog) {
    walk(e, &mut |n| {
        view_routines::write_node(n, cat);
        view_operators::write_node(n, cat);
    });
}

fn walk(e: &mut Expr, f: &mut dyn FnMut(&mut Expr)) {
    let f = core::cell::RefCell::new(f);
    let Ok(()) = e.for_each_node_mut::<core::convert::Infallible>(
        &mut |n| {
            (*f.borrow_mut())(n);
            Ok(())
        },
        &mut |sub| {
            view_routines::each_node(sub, &mut |n| (*f.borrow_mut())(n));
            Ok(())
        },
    );
}

/// Bind the expressions a statement stores: a table's, an index's, a
/// domain's, a policy's and a trigger's WHEN.
pub(crate) fn bind_ddl(stmt: &mut Statement, cat: &Catalog) {
    let mut bind = |e: &mut Expr| bind_expr(e, cat);
    match stmt {
        Statement::CreateTable(s) => {
            for c in &mut s.columns {
                column(c, &mut bind);
            }
            for t in &mut s.table_constraints {
                constraint(t, &mut bind);
            }
        }
        Statement::AlterTable(s) => {
            for t in &mut s.targets {
                match t {
                    AlterTableTarget::AddColumn { column: c, .. }
                    | AlterTableTarget::ModifyColumn { definition: c, .. } => column(c, &mut bind),
                    AlterTableTarget::AddTableConstraint { constraint: t, .. } => {
                        constraint(t, &mut bind);
                    }
                    AlterTableTarget::AlterColumnSetDefault { default_expr, .. } => {
                        bind(default_expr);
                    }
                    _ => {}
                }
            }
        }
        Statement::CreateDomain(d) => {
            for e in d.default.iter_mut().chain(d.checks.iter_mut()) {
                bind(e);
            }
        }
        Statement::AlterDomain {
            action:
                AlterDomainAction::AddConstraint { check: e, .. } | AlterDomainAction::SetDefault(e),
            ..
        } => bind(e),
        Statement::CreatePolicy(p) => {
            for e in p.using.iter_mut().chain(p.with_check.as_mut()) {
                bind(e);
            }
        }
        Statement::AlterPolicy(p) => {
            for e in p.using.iter_mut().chain(p.with_check.as_mut()) {
                bind(e);
            }
        }
        Statement::CreateTrigger(t) => {
            if let Some(e) = &mut t.when_condition {
                bind(e);
            }
        }
        Statement::CreateIndex(s) => {
            let exprs = s
                .expression
                .iter_mut()
                .chain(s.extra_expressions.iter_mut().flatten());
            for e in exprs.chain(s.partial_predicate.as_mut()) {
                bind(e);
            }
        }
        _ => {}
    }
}

fn column(c: &mut ColumnDef, bind: &mut dyn FnMut(&mut Expr)) {
    let generated = c.generated_stored_expr.as_deref_mut();
    for e in c
        .default
        .iter_mut()
        .chain(c.check.as_mut())
        .chain(generated)
    {
        bind(e);
    }
}

fn constraint(t: &mut TableConstraint, bind: &mut dyn FnMut(&mut Expr)) {
    if let TableConstraint::Check { expr, .. } = t {
        bind(expr);
    }
}

/// Stored text `src` with its bound names written for `cat`'s path, for a
/// renderer that reads it again; `None` when that changes nothing.
pub(crate) fn shown_for_path(src: &str, cat: &Catalog) -> Option<alloc::string::String> {
    let mut e = spg_sql::parser::parse_expression(src).ok()?;
    let bound = e.clone();
    write_expr_for_path(&mut e, cat);
    (e != bound).then(|| alloc::string::ToString::to_string(&e))
}
