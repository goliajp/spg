//! Taking what depends on the objects a DROP names, once the walk has
//! found it: each object after what depends on it, each once.

use alloc::vec::Vec;

use super::Dependent;
use crate::{Engine, EngineError};

impl Engine {
    pub(crate) fn take_dependents(&mut self, deps: Vec<Dependent>) -> Result<(), EngineError> {
        for d in deps {
            match d {
                Dependent::Relation(key) => {
                    if self
                        .active_catalog()
                        .materialized_views()
                        .contains_key(&key)
                    {
                        self.active_catalog_mut()
                            .drop_materialized_view_source(&key);
                        self.retire_matview_maintenance(&key);
                    }
                    self.drop_relation_key(&key);
                }
                Dependent::Routine(key) => {
                    self.active_catalog_mut().drop_function_by_key(&key);
                }
                Dependent::Aggregate(key) => {
                    self.active_catalog_mut().drop_aggregate(&key);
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
            }
        }
        Ok(())
    }
}
