//! `GRANT | REVOKE … ON ALL <kind> IN SCHEMA a, b`.
//!
//! PostgreSQL 18.6, measured: the grant reaches every object of the kind
//! in the named schemas as they stand at that moment — tables, views and
//! materialized views for TABLES; serial columns' sequences among the
//! SEQUENCES — and nothing in any other schema. A schema that does not
//! exist is refused (3F000), and so is a privilege the kind cannot hold.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{AllInSchemaKind, GrantStatement};
use spg_sql::namespace::schema_of;
use spg_storage::{AggregateDef, FunctionDef, priv_bits};

use super::list::Change;
use crate::{Engine, EngineError};

impl Engine {
    pub(crate) fn exec_grant_all_in_schema(
        &mut self,
        g: &GrantStatement,
        kind: AllInSchemaKind,
        schemas: &[String],
        grantees: &[String],
        grant: bool,
    ) -> Result<crate::QueryResult, EngineError> {
        use AllInSchemaKind as K;
        let (all, what) = match kind {
            K::Tables => (priv_bits::ALL, "relation"),
            K::Sequences => (priv_bits::ALL_SEQUENCE, "sequence"),
            K::Functions => (priv_bits::ALL_FUNCTION, "function"),
            K::Procedures => (priv_bits::ALL_FUNCTION, "procedure"),
            K::Routines => (priv_bits::ALL_FUNCTION, "routine"),
        };
        let mut mask = if g.privileges.is_empty() { all } else { 0 };
        for p in &g.privileges {
            let bits = if p.word.eq_ignore_ascii_case("ALL") {
                all
            } else {
                super::priv_from_word(&p.word).ok_or_else(|| {
                    EngineError::Unsupported(alloc::format!(
                        "unrecognized privilege type \"{}\"",
                        p.word.to_ascii_lowercase()
                    ))
                })?
            };
            if bits & !all != 0 {
                return Err(EngineError::Unsupported(alloc::format!(
                    "invalid privilege type {} for {what}",
                    p.word.to_ascii_uppercase()
                )));
            }
            mask |= bits;
        }
        for s in schemas {
            if !self.active_catalog().schema_exists(s) {
                return Err(crate::schema_acl::schema_missing(s));
            }
        }
        for r in grantees {
            self.acl_check_role_exists(r)?;
        }
        let change = Change::of(g, mask, grantees, grant);
        let within = |key: &str| schemas.iter().any(|s| s == schema_of(key));
        let cat = self.active_catalog();
        match kind {
            K::Tables => {
                let tables: Vec<String> = cat
                    .table_names()
                    .into_iter()
                    .filter(|k| within(k))
                    .collect();
                let views: Vec<String> = cat
                    .views_all()
                    .keys()
                    .filter(|k| within(k))
                    .cloned()
                    .collect();
                for t in &tables {
                    self.acl_apply(t, mask, grantees, grant, g.grant_option, g.cascade)?;
                }
                for v in &views {
                    self.acl_apply_view(v, &change)?;
                }
            }
            K::Sequences => {
                let mut seqs: Vec<String> = cat
                    .sequences_all()
                    .keys()
                    .filter(|k| within(k))
                    .cloned()
                    .collect();
                let implicit: Vec<String> = crate::sequence::implicit_sequences(cat)
                    .into_iter()
                    .map(|d| d.name)
                    .filter(|k| within(k) && !seqs.contains(k))
                    .collect();
                for s in &implicit {
                    self.ensure_implicit_sequence(s);
                }
                seqs.extend(implicit);
                for s in &seqs {
                    self.acl_apply_sequence(s, &change)?;
                }
            }
            // FUNCTIONS are the routines that are not procedures, aggregates
            // among them; PROCEDURES only the procedures; ROUTINES all of them
            K::Functions | K::Procedures | K::Routines => {
                let reaches = |f: &FunctionDef| match kind {
                    K::Functions => !crate::procedure::is_procedure(f),
                    K::Procedures => crate::procedure::is_procedure(f),
                    _ => true,
                };
                let keys: Vec<String> = cat
                    .functions()
                    .iter()
                    .filter(|(_, f)| within(&f.name) && reaches(f))
                    .map(|(k, _)| k.clone())
                    .collect();
                let aggregates: Vec<String> = cat
                    .aggregates()
                    .filter(|a| kind != K::Procedures && within(&a.name))
                    .map(AggregateDef::key)
                    .collect();
                for k in &keys {
                    self.acl_apply_function(k, &change)?;
                }
                for k in &aggregates {
                    self.acl_apply_aggregate(k, &change)?;
                }
            }
        }
        Ok(crate::QueryResult::CommandOk {
            affected: 0,
            modified_catalog: true,
        })
    }
}
