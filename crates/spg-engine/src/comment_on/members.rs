//! `COMMENT ON CONSTRAINT c ON [DOMAIN] x` and `COMMENT ON TRIGGER t ON x`:
//! an object named within the relation or domain it belongs to, held by
//! its own oid so a rename keeps the comment and a drop takes it.

use alloc::string::String;

use spg_sql::namespace::{display_key, relname};
use spg_storage::{CommentTarget, OidClass, PG_CONSTRAINT, PG_TRIGGER};

use crate::{Engine, EngineError};

/// The relation `COMMENT ON <kind> <name>` acts on, if any.
pub(crate) fn commented_relation<'n>(kind: &str, name: &'n str) -> Option<&'n str> {
    match kind {
        "table" | "view" | "index" | "sequence" | "materialized" | "constraint" | "trigger" => {
            Some(name)
        }
        "column" => name.rsplit_once('.').map(|(t, _)| t),
        _ => None,
    }
}

impl Engine {
    /// What a comment on a constraint or a trigger is on, once its owner
    /// is known to be the one commenting; `None` for any other kind.
    /// `owner` is the relation or domain, `args` the member's name. As on
    /// PostgreSQL, a missing member is reported before a refused owner.
    pub(super) fn member_comment_target(
        &self,
        kind: &str,
        owner: &str,
        args: Option<&[String]>,
    ) -> Result<Option<CommentTarget>, EngineError> {
        let Some([member]) = args else {
            return Ok(None);
        };
        let cat = self.active_catalog();
        let (class, registry, key) = match kind {
            "constraint" | "trigger" => {
                let table = super::relation_oid(cat, owner)
                    .ok_or_else(|| super::relation_missing(owner))?;
                let key = alloc::format!("{table}/{member}");
                match kind {
                    "constraint" => (PG_CONSTRAINT, OidClass::Constraint, key),
                    _ => (PG_TRIGGER, OidClass::Trigger, key),
                }
            }
            "domain constraint" => {
                let domain = self.domain_oid(owner)?;
                (
                    PG_CONSTRAINT,
                    OidClass::Constraint,
                    alloc::format!("d{domain}/{member}"),
                )
            }
            _ => return Ok(None),
        };
        let Some(oid) = cat.oid_of(registry, &key) else {
            let (noun, on) = match kind {
                "domain constraint" => (
                    "constraint",
                    alloc::format!("domain {}", display_key(owner)),
                ),
                _ => (
                    kind,
                    alloc::format!("table \"{}\"", relname(&cat.in_this_database(owner))),
                ),
            };
            return Err(EngineError::Unsupported(alloc::format!(
                "{noun} \"{member}\" for {on} does not exist"
            )));
        };
        match cat.user_type_key(owner) {
            Some(domain) if kind == "domain constraint" => {
                self.require_type_owner(&domain, owner)?
            }
            _ => self.require_table_owner_named(owner)?,
        }
        Ok(Some(CommentTarget::Object { class, oid }))
    }

    /// The `pg_type` oid of domain `name`, refused as PostgreSQL refuses
    /// another type or none.
    fn domain_oid(&self, name: &str) -> Result<u32, EngineError> {
        let cat = self.active_catalog();
        let key = cat.user_type_key(name);
        if key.is_some_and(|k| cat.domain_types().contains_key(&k)) {
            return Ok(super::type_oid(cat, name).unwrap_or(0));
        }
        // a table's row type is a type too
        if super::type_oid(cat, name)
            .or(super::relation_oid(cat, name))
            .is_none()
        {
            self.check_type_exists(name, true)?;
        }
        Err(EngineError::Unsupported(alloc::format!(
            "\"{}\" is not a domain",
            display_key(name)
        )))
    }
}
