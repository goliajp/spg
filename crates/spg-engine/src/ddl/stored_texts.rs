//! Every expression the catalog keeps as text, and each statement a rule
//! runs, read back and written again through an edit.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::ColumnSchema;

use crate::Engine;

/// Each stored expression, given the columns it reads, rewritten by an
/// [`Edit`](super::schema_rename_exprs::Edit) made for them.
pub(super) type ExprEdit<'a> = &'a dyn Fn(&str, &[ColumnSchema]) -> Option<String>;

fn edit_slot(slot: &mut String, cols: &[ColumnSchema], f: ExprEdit<'_>) -> bool {
    f(slot, cols).map(|r| *slot = r).is_some()
}

fn edit_opt(slot: &mut Option<String>, cols: &[ColumnSchema], f: ExprEdit<'_>) -> bool {
    slot.as_mut().is_some_and(|s| edit_slot(s, cols, f))
}

impl Engine {
    /// Every expression the catalog keeps as text through `expr`, and each
    /// statement a rule runs through `stmt`, in the session's database; a
    /// table is written only when one of its expressions changes.
    pub(super) fn edit_stored_texts(
        &mut self,
        expr: ExprEdit<'_>,
        stmt: &dyn Fn(&str) -> Option<String>,
    ) {
        let cat = self.active_catalog_mut();
        for key in cat.table_names() {
            let Some(t) = cat.get(&key).filter(|_| cat.in_current_database(&key)) else {
                continue;
            };
            let mut schema = t.schema().clone();
            let cols = schema.columns.clone();
            let mut changed = false;
            for c in &mut schema.checks {
                changed |= edit_slot(&mut c.expr, &cols, expr);
            }
            for p in &mut schema.policies {
                changed |= edit_opt(&mut p.using_expr, &cols, expr);
                changed |= edit_opt(&mut p.with_check_expr, &cols, expr);
            }
            for c in &mut schema.columns {
                changed |= edit_opt(&mut c.generated_stored_expr, &cols, expr);
                changed |= edit_opt(&mut c.default_text, &cols, expr);
                changed |= edit_opt(&mut c.runtime_default, &cols, expr);
            }
            let mut indices: Vec<_> = t
                .indices()
                .iter()
                .map(|i| (i.expression.clone(), i.partial_predicate.clone()))
                .collect();
            let mut index_changed = false;
            for (e, p) in &mut indices {
                index_changed |= edit_opt(e, &cols, expr);
                index_changed |= edit_opt(p, &cols, expr);
            }
            if !changed && !index_changed {
                continue;
            }
            let Some(t) = cat.get_mut(&key) else {
                continue;
            };
            if changed {
                *t.schema_mut() = schema;
            }
            if index_changed {
                for (i, (e, p)) in t.indices_mut().iter_mut().zip(indices) {
                    i.expression = e;
                    i.partial_predicate = p;
                }
            }
        }
        let here: Vec<bool> = (cat.triggers().iter())
            .map(|t| cat.in_current_database(&t.table))
            .collect();
        for (t, _) in cat.triggers_mut().iter_mut().zip(here).filter(|(_, h)| *h) {
            edit_slot(&mut t.when_condition, &[], expr);
        }
        let here: Vec<bool> = (cat.rules().iter())
            .map(|r| cat.in_current_database(&r.table))
            .collect();
        for (r, _) in cat.rules_mut().iter_mut().zip(here).filter(|(_, h)| *h) {
            edit_slot(&mut r.when_condition, &[], expr);
            for c in &mut r.commands {
                if let Some(s) = stmt(c) {
                    *c = s;
                }
            }
        }
        let domains: Vec<_> = (cat.domain_types().values())
            .filter(|d| cat.in_current_database(&d.name))
            .filter_map(|d| {
                let mut d = d.clone();
                let mut changed = edit_opt(&mut d.default, &[], expr);
                for c in &mut d.checks {
                    changed |= edit_slot(&mut c.expr, &[], expr);
                }
                changed.then_some(d)
            })
            .collect();
        for d in domains {
            cat.replace_domain_type(d);
        }
    }
}
