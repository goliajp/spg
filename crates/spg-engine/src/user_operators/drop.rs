//! `DROP OPERATOR`: every operator named is found before any goes, and
//! each leaves the partner that named it its commutator or negator.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::DropOperatorStatement;
use spg_storage::{OperatorKey, operator_oid_key};

use super::{operands, raised, signature, symbol};
use crate::user_casts::{shown, type_key};
use crate::{Engine, EngineError, QueryResult};

impl Engine {
    pub(crate) fn exec_drop_operator(
        &mut self,
        s: DropOperatorStatement,
    ) -> Result<QueryResult, EngineError> {
        // every operator is found before any is dropped
        let mut doomed = Vec::new();
        for (name, left, right) in &s.operators {
            let cat = self.active_catalog();
            let ty = |w: &str| {
                type_key(cat, w).ok_or_else(|| {
                    EngineError::Unsupported(alloc::format!("type \"{w}\" does not exist"))
                })
            };
            let left = left.as_deref().map(ty).transpose()?;
            let right = ty(right)?;
            // pg_catalog comes first on the path: a built-in one is required
            let oid = |k: &str| crate::conversions::regtype_name_to_oid(k);
            let (lo, ro) = (left.as_deref().map_or(Some(0), oid), oid(&right));
            let unqualified = !name.contains(spg_sql::namespace::SEP)
                || spg_sql::namespace::schema_of(name) == "pg_catalog";
            if unqualified
                && crate::system_catalog::builtin_operators()
                    .any(|(_, n, l, r)| n == symbol(name) && Some(l) == lo && Some(r) == ro)
            {
                let l = left
                    .as_deref()
                    .map_or_else(|| String::from("NONE"), |l| shown(cat, l));
                return Err(raised(
                    "2BP01",
                    alloc::format!(
                        "cannot drop operator {}({l},{}) because it is required by the database system",
                        symbol(name),
                        shown(cat, &right)
                    ),
                ));
            }
            let found = cat
                .operators_named(name)
                .into_iter()
                .find(|((_, l, r), _)| {
                    *r == right && Some(l.as_str()).filter(|l| !l.is_empty()) == left.as_deref()
                })
                .map(|(k, d)| (k.clone(), d.owner.clone()));
            match found {
                Some((key, owner)) => {
                    let sig = signature(cat, &key);
                    self.require_owner(Some(&owner), || alloc::format!("operator {sig}"))?;
                    doomed.push(key);
                }
                None if s.if_exists => self.notice(alloc::format!(
                    "operator {} does not exist, skipping",
                    symbol(name)
                )),
                None => {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "operator does not exist: {}",
                        operands(cat, symbol(name), left.as_deref(), &right)
                    )));
                }
            }
        }
        for key in &doomed {
            self.drop_operator_dependents(key, s.cascade)?;
        }
        let n = doomed.len();
        for key in &doomed {
            self.remove_user_operator(key);
        }
        Ok(QueryResult::CommandOk {
            affected: n,
            modified_catalog: n > 0,
        })
    }

    pub(crate) fn operators_in_schema(&self, schema: &str) -> BTreeMap<String, OperatorKey> {
        let cat = self.active_catalog();
        cat.user_operators()
            .filter(|((name, ..), _)| cat.in_schema_here(name, schema))
            .map(|(key, _)| (operator_oid_key(key), key.clone()))
            .collect()
    }

    pub(crate) fn remove_user_operator(&mut self, key: &OperatorKey) {
        self.active_catalog_mut().drop_user_operator(key);
        self.unlink(key);
    }
}
