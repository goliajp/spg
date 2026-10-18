//! The ACLs of the languages and tablespaces every database has, kept by
//! their PostgreSQL oids, and GRANT on the foreign-data wrappers and
//! servers SPG has none of. As on PostgreSQL 18.6: a language starts with
//! its owner's and PUBLIC's USAGE, a tablespace with its owner's CREATE,
//! and an untrusted language takes no GRANT or REVOKE at all.

use alloc::string::String;

use spg_sql::ast::GrantStatement;
use spg_storage::{AclItem, priv_bits};

use crate::acl::list::{self, Change, Defaults, Target};
use crate::role_directory::RoleDirectory;
use crate::{Engine, EngineError, QueryResult};

pub(crate) const LANGUAGE: Defaults = Defaults {
    owner: priv_bits::USAGE,
    public: priv_bits::USAGE,
    public_first: true,
};
pub(crate) const TABLESPACE: Defaults = Defaults {
    owner: priv_bits::CREATE,
    public: 0,
    public_first: false,
};
const LANGUAGE_KIND: u8 = b'L';
const TABLESPACE_KIND: u8 = b'S';

/// The class GRANT names and what each of its objects is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    Language,
    Tablespace,
    ForeignDataWrapper,
    ForeignServer,
}

/// The class and names a GRANT on one of these objects names.
pub(crate) fn class_of(object: &spg_sql::ast::GrantObject) -> Option<(Class, &[String])> {
    use spg_sql::ast::GrantObject as G;
    Some(match object {
        G::Languages(n) => (Class::Language, n),
        G::Tablespaces(n) => (Class::Tablespace, n),
        G::ForeignDataWrappers(n) => (Class::ForeignDataWrapper, n),
        G::ForeignServers(n) => (Class::ForeignServer, n),
        _ => return None,
    })
}

impl Class {
    fn word(self) -> &'static str {
        match self {
            Self::Language => "language",
            Self::Tablespace => "tablespace",
            Self::ForeignDataWrapper => "foreign-data wrapper",
            Self::ForeignServer => "foreign server",
        }
    }

    /// The privileges an object of the class has.
    pub(crate) fn all(self) -> u16 {
        match self {
            Self::Tablespace => priv_bits::CREATE,
            _ => priv_bits::USAGE,
        }
    }

    /// The object called `name`'s oid, or the error naming it missing.
    pub(crate) fn oid_of(self, name: &str) -> Result<u32, EngineError> {
        let missing = |what: &str| {
            Err(EngineError::Raised {
                sqlstate: "42704".into(),
                message: alloc::format!("{what} \"{name}\" does not exist"),
            })
        };
        match self {
            Self::Language => crate::languages::language_oid(name),
            Self::Tablespace => match name {
                "pg_default" => Ok(1663),
                "pg_global" => Ok(1664),
                _ => missing("tablespace"),
            },
            Self::ForeignDataWrapper => missing("foreign-data wrapper"),
            Self::ForeignServer => missing("server"),
        }
    }

    fn kind_and_defaults(self) -> (u8, Defaults) {
        match self {
            Self::Tablespace => (TABLESPACE_KIND, TABLESPACE),
            _ => (LANGUAGE_KIND, LANGUAGE),
        }
    }
}

/// `lanacl` / `spcacl` for the object `oid`: NULL until granted on.
pub(crate) fn acl_column(
    cat: &spg_storage::Catalog,
    class: Class,
    oid: u32,
) -> spg_storage::Value<'static> {
    let (kind, _) = class.kind_and_defaults();
    list::render(cat.object_acl_of(kind, oid)).map_or(spg_storage::Value::Null, list::acl_value)
}

impl Engine {
    /// The owner of every language and tablespace: the bootstrap superuser.
    pub(crate) fn builtin_object_owner(&self) -> String {
        String::from(RoleDirectory::of(self).owner_name(None))
    }

    /// The list of the language or tablespace `oid`; `None` for the default.
    pub(crate) fn builtin_object_acl(&self, class: Class, oid: u32) -> Option<&[AclItem]> {
        let (kind, _) = class.kind_and_defaults();
        self.active_catalog().object_acl_of(kind, oid)
    }

    /// GRANT or REVOKE on languages, tablespaces, wrappers or servers.
    pub(crate) fn exec_grant_builtin_objects(
        &mut self,
        g: &GrantStatement,
        class: Class,
        names: &[String],
        grantees: &[String],
        grant: bool,
    ) -> Result<QueryResult, EngineError> {
        let mut mask = if g.privileges.is_empty() {
            class.all()
        } else {
            0
        };
        for p in &g.privileges {
            let word = p.word.to_ascii_uppercase();
            mask |= match crate::acl::priv_from_word(&word) {
                _ if word == "ALL" => class.all(),
                Some(bit) if bit & class.all() != 0 => bit,
                Some(_) => {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "invalid privilege type {word} for {}",
                        class.word()
                    )));
                }
                None => {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "unrecognized privilege type \"{}\"",
                        p.word.to_ascii_lowercase()
                    )));
                }
            };
        }
        let mut oids = alloc::vec::Vec::with_capacity(names.len());
        for name in names {
            let oid = class.oid_of(name)?;
            if class == Class::Language && matches!(name.as_str(), "internal" | "c") {
                return Err(EngineError::Raised {
                    sqlstate: "42809".into(),
                    message: alloc::format!(
                        "language \"{name}\" is not trusted\nDETAIL:  GRANT and REVOKE are not \
                         allowed on untrusted languages, because only superusers can use \
                         untrusted languages."
                    ),
                });
            }
            oids.push(oid);
        }
        for r in grantees {
            self.acl_check_role_exists(r)?;
        }
        let change = Change {
            mask,
            grantees,
            grant,
            grant_option: g.grant_option,
        };
        let owner = self.builtin_object_owner();
        let (kind, defaults) = class.kind_and_defaults();
        for (name, oid) in names.iter().zip(oids) {
            let in_force = self
                .builtin_object_acl(class, oid)
                .map_or_else(|| defaults.list(&owner), <[_]>::to_vec);
            let target = Target {
                kind: class.word(),
                name,
                owner: &owner,
            };
            let Some((mask, grantor)) =
                self.grant_authority(&target, &in_force, change.mask, change.grant)?
            else {
                continue;
            };
            let mut next = in_force;
            list::edit(
                &mut next,
                mask,
                grantees,
                grant,
                change.grant_option,
                &grantor,
            );
            self.active_catalog_mut()
                .set_object_acl(kind, oid, Some(next));
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: true,
        })
    }
}
