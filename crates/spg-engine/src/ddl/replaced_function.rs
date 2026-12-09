//! Replacing a function an expression index calls. The index keeps the
//! keys the old body computed; PostgreSQL leaves them so and makes the
//! answers depend on whether a plan reads the index. Here a seek on such
//! a key found nothing at all (the row it led to failed the recheck under
//! the new body), so the indexes are rebuilt in the replacing
//! transaction instead, and every plan answers with the new body.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::FunctionReturn;
use spg_sql::namespace::bare_of;
use spg_storage::{FunctionDef, function_signature_key};

use crate::{Engine, EngineError};

impl Engine {
    /// The return type a routine declares, as `FunctionDef::returns` keeps it.
    pub(super) fn declared_returns(&self, r: &FunctionReturn) -> Result<String, EngineError> {
        Ok(match r {
            FunctionReturn::Trigger => String::from("TRIGGER"),
            FunctionReturn::Void => String::from("VOID"),
            FunctionReturn::Type(t) => alloc::format!("{t}"),
            FunctionReturn::Other(s) => match s.strip_prefix("SETOF ") {
                Some(t) => alloc::format!("SETOF {}", self.signature_type(t)?),
                None if s.contains('(') => s.clone(),
                None => self.signature_type(s)?,
            },
            FunctionReturn::Procedure => crate::procedure::PROCEDURE.into(),
        })
    }

    /// Store `def`, rebuilding the expression indexes whose keys a
    /// changed body or attribute may have moved.
    pub(crate) fn store_function(
        &mut self,
        def: FunctionDef,
        or_replace: bool,
    ) -> Result<(), EngineError> {
        let key = function_signature_key(&def.name, &def.args_repr);
        let changed = self
            .active_catalog()
            .functions()
            .get(&key)
            .is_some_and(|old| *old != def);
        self.active_catalog_mut()
            .create_function(def, or_replace)
            .map_err(EngineError::Storage)?;
        if changed {
            self.rebuild_indexes_calling(&key)?;
        }
        Ok(())
    }

    fn rebuild_indexes_calling(&mut self, fkey: &str) -> Result<(), EngineError> {
        let reached = self.functions_reaching(fkey);
        let cat = self.active_catalog();
        let tables: Vec<String> = cat
            .table_names()
            .into_iter()
            .filter(|t| {
                cat.get(t).is_some_and(|t| {
                    t.indices().iter().any(|i| {
                        let exprs = i
                            .expression
                            .iter()
                            .chain(i.extra_expressions.iter().flatten());
                        exprs
                            .into_iter()
                            .any(|x| reached.iter().any(|f| self.text_calls(x, f)))
                    })
                })
            })
            .collect();
        let (seen, mysql) = (self.current_snapshot(), self.sess().speaks_mysql);
        for name in tables {
            let cat = self.active_catalog_mut();
            if let Some(t) = cat.get_mut(&name) {
                t.invalidate_expr_indices();
            }
            crate::expr_index::refresh_named(cat, &name)?;
            // a unique index the new body gives a repeated key refuses the
            // replacement, as rebuilding it with REINDEX would
            let functions = crate::expr_index::function_scope(self.active_catalog(), &name);
            let Some(t) = self.active_catalog().get(&name) else {
                continue;
            };
            let rows: Vec<spg_storage::Row> = (t.rows().iter().enumerate())
                .filter(|(i, _)| t.is_row_visible(*i, &seen))
                .map(|(_, r)| r.clone())
                .collect();
            let keyed = |i: &&spg_storage::Index| {
                i.is_unique
                    && (i
                        .expression
                        .iter()
                        .chain(i.extra_expressions.iter().flatten()))
                    .next()
                    .is_some()
            };
            for i in t.indices().iter().filter(keyed) {
                crate::constraints::check_existing_unique_violation(
                    i,
                    t.schema(),
                    &rows,
                    mysql,
                    functions.as_ref(),
                )?;
            }
        }
        Ok(())
    }

    /// `fkey` and every user function whose body may call it, directly
    /// or through another: a body is matched by the callee's bare name.
    fn functions_reaching(&self, fkey: &str) -> BTreeSet<String> {
        let funcs = self.active_catalog().functions();
        let mut reached = BTreeSet::from([String::from(fkey)]);
        loop {
            let names: Vec<String> = reached
                .iter()
                .filter_map(|k| funcs.get(k).map(|f| bare_of(&f.name).to_ascii_lowercase()))
                .collect();
            let more: Vec<String> = funcs
                .iter()
                .filter(|(k, f)| {
                    !reached.contains(*k) && {
                        let body = f.body.to_ascii_lowercase();
                        names.iter().any(|n| body.contains(n.as_str()))
                    }
                })
                .map(|(k, _)| k.clone())
                .collect();
            if more.is_empty() {
                return reached;
            }
            reached.extend(more);
        }
    }
}
