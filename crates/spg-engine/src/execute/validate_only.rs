//! Statements of which SPG checks the names and does little else.

use alloc::string::String;

use spg_sql::ast::ValidateOnlyKind as K;

use crate::{Engine, EngineError, QueryResult};

impl Engine {
    /// Apart from the dispatch, whose frame lies under every statement: a
    /// debug build gives it the locals of every arm.
    #[inline(never)]
    pub(super) fn exec_validate_only(
        &mut self,
        kind: K,
        names: &[String],
    ) -> Result<QueryResult, EngineError> {
        match kind {
            K::SessionAuthorization => {
                for n in names {
                    self.check_role_setting_names_a_role(n)?;
                }
            }
            K::RoleName => {
                for n in names {
                    if !self.role_exists(n.as_str()) {
                        return Err(EngineError::Unsupported(alloc::format!(
                            "role \"{n}\" does not exist"
                        )));
                    }
                }
            }
            // PG18 refuses this whatever it names, because no label provider is loaded —
            // and SPG has none either, so the refusal is the honest answer rather than a
            // stand-in. v7.39 (round 697) — one list answers both, which is why these and
            // `pg_extension` cannot disagree.
            //
            // an extension SPG lacks is a WARNING, not PG's error, so a dump that restores
            // today keeps restoring; the ones it has install and remove, see `extension`
            K::ExtensionAvailable => {
                let modified_catalog = self.exec_create_extension(names)?;
                return Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog,
                });
            }
            K::ExtensionInstalled => {
                let modified_catalog = self.exec_drop_extension(names)?;
                return Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog,
                });
            }
            // v7.39 (round 708) — ALTER TYPE's no-op forms validate
            // the name against the three user-type catalogs.
            K::TypeName => {
                for n in names {
                    let cat = self.active_catalog();
                    if !cat.enum_types().contains_key(n)
                        && !cat.domain_types().contains_key(n)
                        && !cat.composite_types().contains_key(n)
                    {
                        return Err(EngineError::Unsupported(alloc::format!(
                            "type \"{n}\" does not exist"
                        )));
                    }
                    self.require_type_owner(n, n)?;
                }
            }
            K::LanguageName => self.drop_language(names)?,
            K::LanguageExists => self.alter_language(names)?,
            K::EventTriggerName => {
                if let Some(n) = names.first() {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "event trigger \"{n}\" does not exist"
                    )));
                }
            }
            K::TablespaceName => self.tablespace_named(names)?,
            K::AccessMethodName => self.drop_access_method_stub(names)?,
            K::AccessMethodCreated => {
                self.create_access_method_stub(names.first().map_or("", String::as_str))?;
            }
            K::LargeObjectOid => {
                if let Some(n) = names.first() {
                    let oid: u32 = n.parse().unwrap_or(0);
                    if self.active_catalog().large_object(oid).is_none() {
                        return Err(EngineError::Unsupported(alloc::format!(
                            "large object {n} does not exist"
                        )));
                    }
                }
            }
            // see ValidateOnlyKind::ForeignInfra for why this warns, not refuses
            K::ForeignInfra => {
                self.warning(alloc::string::String::from(
                    "foreign-data infrastructure is not provided by this build; \
                     SPG accepts the statement so a dump restores, but no foreign \
                     server, wrapper or table it defines will function",
                ));
            }
            K::TablespaceLocation => {
                self.create_tablespace_stub(names.first().map_or("", String::as_str))?;
            }
            K::SecurityLabel => {
                return Err(EngineError::Unsupported(alloc::string::String::from(
                    "no security label providers have been loaded",
                )));
            }
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }
}
