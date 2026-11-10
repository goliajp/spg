//! `ALTER OPERATOR name (left, right)`: its owner, its schema, and the
//! options `SET (…)` may change, as PostgreSQL 18.6 changes them.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{AlterOperatorAction, AlterOperatorStatement};
use spg_storage::OperatorKey;

use super::options::Wanted;
use super::{operands, raised, signature, symbol};
use crate::user_casts::type_key;
use crate::{Engine, EngineError, QueryResult};

impl Engine {
    pub(crate) fn exec_alter_operator(
        &mut self,
        s: AlterOperatorStatement,
    ) -> Result<QueryResult, EngineError> {
        let cat = self.active_catalog();
        let ty = |w: &str| {
            type_key(cat, w).ok_or_else(|| {
                EngineError::Unsupported(alloc::format!("type \"{w}\" does not exist"))
            })
        };
        let left = s.left.as_deref().map(ty).transpose()?;
        let right = ty(&s.right)?;
        let found = cat
            .operators_named(&s.name)
            .into_iter()
            .find(|((_, l, r), _)| {
                *r == right && Some(l.as_str()).filter(|l| !l.is_empty()) == left.as_deref()
            })
            .map(|(k, d)| (k.clone(), d.clone()));
        let Some((key, def)) = found else {
            // PostgreSQL's own: a superuser may change one, which SPG keeps
            // no state for
            let oid = |k: &str| crate::conversions::regtype_name_to_oid(k);
            let (lo, ro) = (left.as_deref().map_or(Some(0), oid), oid(&right));
            if crate::system_catalog::builtin_operators()
                .any(|(_, n, l, r)| n == symbol(&s.name) && Some(l) == lo && Some(r) == ro)
            {
                self.require_owner(None, || alloc::format!("operator {}", symbol(&s.name)))?;
                return Ok(done(false));
            }
            return Err(EngineError::Unsupported(alloc::format!(
                "operator does not exist: {}",
                operands(cat, symbol(&s.name), left.as_deref(), &right)
            )));
        };
        let sig = signature(cat, &key);
        self.require_owner(Some(&def.owner), || alloc::format!("operator {sig}"))?;
        match s.action {
            AlterOperatorAction::Owner(spec) => {
                let role = self.role_named_by(&spec);
                if !self.role_exists(&role) {
                    return Err(raised(
                        "42704",
                        alloc::format!("role \"{role}\" does not exist"),
                    ));
                }
                self.require_can_set_role(&role)?;
                let def = spg_storage::OperatorDef { owner: role, ..def };
                self.active_catalog_mut().set_user_operator(key, def);
            }
            AlterOperatorAction::Schema(schema) => {
                if !self.active_catalog().schema_exists(&schema) {
                    return Err(crate::schema_acl::schema_missing(&schema));
                }
                let name = spg_sql::namespace::qualified_key(&schema, symbol(&key.0));
                // in this database, as a created one's keys carry it
                let name = self.active_catalog().in_this_database(&name).into_owned();
                // views name the operator by its symbol: they follow it when
                // it is the symbol's only operator in its schema
                let alone = self
                    .active_catalog()
                    .operators_named(&spg_sql::namespace::written_key(&key.0))
                    .len()
                    == 1;
                let views = if alone {
                    self.views_using_operator(&key.0, Some(&name))
                } else {
                    Vec::new()
                };
                let to = (name, key.1.clone(), key.2.clone());
                if to != key && !self.active_catalog_mut().rekey_user_operator(&key, to) {
                    return Err(raised(
                        "42723",
                        alloc::format!("operator {sig} already exists in schema \"{schema}\""),
                    ));
                }
                self.store_view_bodies(views);
            }
            AlterOperatorAction::Set(opts) => self.alter_operator_options(key, def, &opts)?,
        }
        Ok(done(true))
    }

    fn alter_operator_options(
        &mut self,
        key: OperatorKey,
        mut def: spg_storage::OperatorDef,
        opts: &[(String, Option<String>)],
    ) -> Result<(), EngineError> {
        let wanted = Wanted::read(self, opts, true)?;
        let partner = |e: &Self, w: &Option<String>, commutator| {
            w.as_deref()
                .map(|w| e.partner_operator(w, (&key, &def), commutator))
                .transpose()
        };
        let commutator = partner(self, &wanted.commutator, true)?;
        let negator = partner(self, &wanted.negator, false)?;
        let cat = self.active_catalog();
        let boolean = cat
            .function_by_key(&def.function)
            .is_some_and(|f| crate::system_catalog::declared_return_oid(cat, &f.returns) == 16);
        wanted.check(&def, boolean)?;
        wanted.apply(&mut def);
        def.commutator = commutator.as_ref().map(|c| c.0.clone()).or(def.commutator);
        def.negator = negator.as_ref().map(|n| n.0.clone()).or(def.negator);
        let name = key.0.clone();
        self.active_catalog_mut().set_user_operator(key, def);
        for (other, is_commutator) in [(commutator, true), (negator, false)] {
            if let Some(other) = other {
                self.link_back(&other, &name, is_commutator);
            }
        }
        Ok(())
    }
}

fn done(changed: bool) -> QueryResult {
    QueryResult::CommandOk {
        affected: 0,
        modified_catalog: changed,
    }
}
