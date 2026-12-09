//! Taking what depends on a function, once a DROP has found it.

use alloc::vec::Vec;

use super::{Dependent, FunctionDeps};
use crate::{Engine, EngineError};

impl Engine {
    /// Routine `key` dropped with `deps`, what depends on it, and the
    /// aggregates folding through it, without a word.
    pub(crate) fn take_routine(
        &mut self,
        key: &str,
        deps: FunctionDeps,
    ) -> Result<(), EngineError> {
        self.take_function_dependents(deps.deps)?;
        for a in self.aggregates_using(key) {
            self.drop_aggregate_quietly(&a)?;
        }
        self.active_catalog_mut().drop_function_by_key(key);
        Ok(())
    }

    pub(super) fn take_function_dependents(
        &mut self,
        deps: Vec<Dependent>,
    ) -> Result<(), EngineError> {
        // the views that read others go first
        for d in deps.iter().rev() {
            if let Dependent::Relation(key) = d {
                self.drop_relation_key(key);
            }
        }
        for d in deps {
            match d {
                Dependent::Routine(key, inner) => {
                    self.take_routine(
                        &key,
                        FunctionDeps {
                            told: Vec::new(),
                            deps: inner,
                        },
                    )?;
                }
                Dependent::Default(t, c) => self.alter_column_drop_default(&t, c)?,
                Dependent::Check(t, n) => self.alter_drop_foreign_key(&t, n, false)?,
                Dependent::Index(t, n) => {
                    self.exec_drop_index(n, false, Some(t))?;
                }
                Dependent::Cast(s, t) => {
                    self.active_catalog_mut().drop_user_cast(&s, &t);
                }
                Dependent::Operator(k) => {
                    self.active_catalog_mut().drop_user_operator(&k);
                }
                Dependent::EventTrigger(name) => {
                    self.active_catalog_mut().drop_event_trigger(&name);
                }
                Dependent::Trigger(name, table) => {
                    self.active_catalog_mut().drop_trigger(&name, &table);
                }
                Dependent::Relation(_) => {}
            }
        }
        Ok(())
    }
}
