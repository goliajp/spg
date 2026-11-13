//! The expressions a catalog keeps as text, naming a schema `ALTER SCHEMA
//! … RENAME TO` renames: CHECK constraints, index keys and predicates,
//! trigger and rule conditions, rule commands, row security policies,
//! generated columns, column defaults and domain constraints. PostgreSQL
//! keeps them by OID, so they follow the schema; here each is read back,
//! its names in the schema renamed, and written again.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, SelectStatement, Statement, TableRef};
use spg_sql::namespace::SEP;

use crate::Engine;
use crate::substitute::{
    walk_delete_exprs_mut, walk_insert_exprs_mut, walk_select_exprs_mut, walk_update_exprs_mut,
};

/// `name` in schema `old`, written `old.f` or as the key `old\0f`, named in
/// `new` instead.
fn renamed(name: &str, old: &str, new: &str) -> Option<String> {
    let rest = name.strip_prefix(old)?;
    let sep = rest.chars().next().filter(|c| *c == '.' || *c == SEP)?;
    Some(format!("{new}{sep}{}", &rest[sep.len_utf8()..]))
}

type Changed = core::cell::Cell<bool>;

fn rename_name(name: &mut String, old: &str, new: &str, changed: &Changed) {
    if let Some(r) = renamed(name, old, new) {
        *name = r;
        changed.set(true);
    }
}

fn rename_expr(e: &mut Expr, old: &str, new: &str, changed: &Changed) {
    let _ = e.for_each_node_mut::<()>(
        &mut |n| {
            match n {
                Expr::FunctionCall { name, .. } => rename_name(name, old, new, changed),
                Expr::Cast {
                    target: CastTarget::Named(t),
                    ..
                } => rename_name(t, old, new, changed),
                _ => {}
            }
            Ok(())
        },
        &mut |s| {
            rename_select(s, old, new, changed);
            Ok(())
        },
    );
}

fn rename_table_ref(t: &mut TableRef, old: &str, new: &str, changed: &Changed) {
    rename_name(&mut t.name, old, new, changed);
    let _ = t.try_for_each_slot_mut::<()>(&mut |slot| {
        match slot {
            spg_sql::ast::FromSlot::Expr(e) => rename_expr(e, old, new, changed),
            spg_sql::ast::FromSlot::Select(s) => rename_select(s, old, new, changed),
        }
        Ok(())
    });
}

fn rename_select(s: &mut SelectStatement, old: &str, new: &str, changed: &Changed) {
    if let Some(from) = &mut s.from {
        rename_table_ref(&mut from.primary, old, new, changed);
        for j in &mut from.joins {
            rename_table_ref(&mut j.table, old, new, changed);
        }
    }
    for (_, peer) in &mut s.unions {
        rename_select(peer, old, new, changed);
    }
    let _ = walk_select_exprs_mut(s, &mut |e| {
        rename_expr(e, old, new, changed);
        Ok(())
    });
}

/// `text`, an expression as the catalog keeps it, with its names in schema
/// `old` named in `new`; `None` when it names none.
pub(super) fn expr_renamed(text: &str, old: &str, new: &str) -> Option<String> {
    let mut e = spg_sql::parser::parse_expression(text).ok()?;
    let changed = Changed::new(false);
    rename_expr(&mut e, old, new, &changed);
    changed.get().then(|| e.to_string())
}

/// `text`, a statement a rule runs, the same way.
fn statement_renamed(text: &str, old: &str, new: &str) -> Option<String> {
    let mut stmt = spg_sql::parser::parse_statement(text).ok()?;
    let changed = Changed::new(false);
    let mut exprs = |e: &mut Expr| {
        rename_expr(e, old, new, &changed);
        Ok(())
    };
    let _ = match &mut stmt {
        Statement::Select(s) => {
            rename_select(s, old, new, &changed);
            Ok(())
        }
        Statement::Insert(i) => {
            rename_name(&mut i.table, old, new, &changed);
            if let Some(src) = &mut i.select_source {
                rename_select(src, old, new, &changed);
            }
            walk_insert_exprs_mut(i, &mut exprs)
        }
        Statement::Update(u) => {
            rename_name(&mut u.table, old, new, &changed);
            walk_update_exprs_mut(u, &mut exprs)
        }
        Statement::Delete(d) => {
            rename_name(&mut d.table, old, new, &changed);
            walk_delete_exprs_mut(d, &mut exprs)
        }
        _ => Ok(()),
    };
    changed.get().then(|| stmt.to_string())
}

/// Whether `slot` named the schema, and now names its new name.
fn edit(slot: &mut String, old: &str, new: &str) -> bool {
    let Some(r) = expr_renamed(slot, old, new) else {
        return false;
    };
    *slot = r;
    true
}

fn edit_opt(slot: &mut Option<String>, old: &str, new: &str) -> bool {
    slot.as_mut().is_some_and(|s| edit(s, old, new))
}

impl Engine {
    /// Every expression the catalog keeps as text, its names in schema
    /// `old` named in `new`.
    pub(super) fn rename_schema_in_expressions(&mut self, old: &str, new: &str) {
        let cat = self.active_catalog_mut();
        for key in cat.table_names() {
            let Some(t) = cat.get_mut(&key) else {
                continue;
            };
            let schema = t.schema_mut();
            for c in &mut schema.checks {
                edit(&mut c.expr, old, new);
            }
            for p in &mut schema.policies {
                edit_opt(&mut p.using_expr, old, new);
                edit_opt(&mut p.with_check_expr, old, new);
            }
            for c in &mut schema.columns {
                edit_opt(&mut c.generated_stored_expr, old, new);
                edit_opt(&mut c.default_text, old, new);
                edit_opt(&mut c.runtime_default, old, new);
            }
            for i in t.indices_mut() {
                edit_opt(&mut i.expression, old, new);
                edit_opt(&mut i.partial_predicate, old, new);
            }
        }
        for t in cat.triggers_mut() {
            edit(&mut t.when_condition, old, new);
        }
        for r in cat.rules_mut() {
            edit(&mut r.when_condition, old, new);
            for c in &mut r.commands {
                if let Some(s) = statement_renamed(c, old, new) {
                    *c = s;
                }
            }
        }
        let domains: Vec<_> = (cat.domain_types().values())
            .filter_map(|d| {
                let mut d = d.clone();
                let mut changed = edit_opt(&mut d.default, old, new);
                for c in &mut d.checks {
                    changed |= edit(&mut c.expr, old, new);
                }
                changed.then_some(d)
            })
            .collect();
        for d in domains {
            cat.replace_domain_type(d);
        }
    }
}
