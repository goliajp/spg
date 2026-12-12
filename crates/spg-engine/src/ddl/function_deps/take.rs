//! Taking what depends on the objects a DROP names, once the walk has
//! found it: each object after what depends on it, each once.

use alloc::vec::Vec;

use super::Dependent;
use crate::{Engine, EngineError};

impl Engine {
    pub(crate) fn take_dependents(&mut self, deps: Vec<Dependent>) -> Result<(), EngineError> {
        for d in deps {
            match d {
                Dependent::Relation(key) => self.drop_relation_key(&key),
                Dependent::Routine(key) => {
                    self.active_catalog_mut().drop_function_by_key(&key);
                }
                Dependent::Aggregate(key) => {
                    self.active_catalog_mut().drop_aggregate(&key);
                }
                Dependent::Default(t, c) => self.alter_column_drop_default(&t, c)?,
                Dependent::Check(t, n) => self.alter_drop_foreign_key(&t, n, false)?,
                Dependent::Generated(t, c) => {
                    self.drop_column_from(&t, c, true, true, crate::ddl::Reach::FromParent)?;
                }
                Dependent::DomainCheck(domain, n) => self.drop_domain_check(&domain, &n),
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
                Dependent::TypeUse(u) => self.take_type_use(u)?,
            }
        }
        Ok(())
    }

    fn drop_domain_check(&mut self, domain: &str, name: &str) {
        let cat = self.active_catalog_mut();
        let mut def =
            (cat.domain_types().get(domain).cloned()).expect("a domain reached is in the catalog");
        def.checks.retain(|c| c.name != name);
        cat.replace_domain_type(def);
    }
}
