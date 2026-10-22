//! 9.2.0 — `ALTER DEFAULT PRIVILEGES`, the ACL a new object starts with,
//! and `pg_default_acl`.
//!
//! PostgreSQL 18.6, measured: a default with no schema holds the whole list
//! an object of that kind will start with, written out from the built-in
//! default on its first change and gone again once it equals that default;
//! one limited to a schema holds only what it adds, and an object created
//! there starts with both. An object nothing applies to keeps no list
//! (NULL). `IN SCHEMA` does not combine with `ON SCHEMAS`.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{AlterDefaultPrivilegesStatement, DefaultPrivObjects, RoleSpec};
use spg_storage::{AclItem, ColumnSchema, DataType, Row, Value, priv_bits};

use crate::acl::list::{self, Defaults};
use crate::{Engine, EngineError, QueryResult};

/// What an object of a `pg_default_acl` kind starts with.
fn defaults(kind: u8) -> Defaults {
    match kind {
        b'S' => list::SEQUENCE,
        b'f' => list::FUNCTION,
        b'T' => crate::type_acl::TYPE,
        b'n' => Defaults {
            owner: priv_bits::ALL_SCHEMA,
            public: 0,
            public_first: false,
        },
        _ => list::TABLE,
    }
}

fn all_mask(objects: DefaultPrivObjects) -> u16 {
    match objects {
        DefaultPrivObjects::Tables => priv_bits::ALL,
        DefaultPrivObjects::Sequences => priv_bits::ALL_SEQUENCE,
        DefaultPrivObjects::Functions => priv_bits::ALL_FUNCTION,
        DefaultPrivObjects::Types => priv_bits::USAGE,
        DefaultPrivObjects::Schemas => priv_bits::ALL_SCHEMA,
    }
}

/// The same items in any order.
fn same(a: &[AclItem], b: &[AclItem]) -> bool {
    a.len() == b.len() && a.iter().all(|x| b.contains(x))
}

impl Engine {
    pub(crate) fn exec_alter_default_privileges(
        &mut self,
        s: &AlterDefaultPrivilegesStatement,
    ) -> Result<QueryResult, EngineError> {
        let kind = s.objects.letter();
        if !s.schemas.is_empty() && kind == b'n' {
            return Err(EngineError::Unsupported(String::from(
                "cannot use IN SCHEMA clause when using GRANT/REVOKE ON SCHEMAS",
            )));
        }
        let roles: Vec<String> = if s.roles.is_empty() {
            alloc::vec![String::from(self.current_role())]
        } else {
            s.roles.clone()
        };
        for r in &roles {
            self.acl_check_role_exists(r)?;
            if self.require_can_set_role(r).is_err() {
                return Err(EngineError::Unsupported(String::from(
                    "permission denied to change default privileges",
                )));
            }
        }
        for schema in &s.schemas {
            if !self.active_catalog().schema_exists(schema) {
                return Err(crate::schema_acl::schema_missing(schema));
            }
        }
        let grantees: Vec<String> = s
            .grantees
            .iter()
            .map(|g| match g {
                RoleSpec::Public => String::new(),
                other => self.role_named_by(other),
            })
            .collect();
        for g in grantees.iter().filter(|g| !g.is_empty()) {
            self.acl_check_role_exists(g)?;
        }
        let all = all_mask(s.objects);
        let mut mask = 0u16;
        for p in &s.privileges {
            let bits = if p.word.eq_ignore_ascii_case("ALL") {
                all
            } else {
                crate::acl::priv_from_word(&p.word).ok_or_else(|| {
                    EngineError::Unsupported(alloc::format!(
                        "unrecognized privilege type \"{}\"",
                        p.word.to_ascii_lowercase()
                    ))
                })?
            };
            if bits & !all != 0 {
                return Err(EngineError::Unsupported(alloc::format!(
                    "invalid privilege type {} for {}",
                    p.word.to_ascii_uppercase(),
                    match s.objects {
                        DefaultPrivObjects::Tables => "relation",
                        DefaultPrivObjects::Sequences => "sequence",
                        DefaultPrivObjects::Functions => "function",
                        DefaultPrivObjects::Types => "type",
                        DefaultPrivObjects::Schemas => "schema",
                    }
                )));
            }
            mask |= bits;
        }
        if s.privileges.is_empty() {
            mask = all;
        }
        let schemas: Vec<String> = if s.schemas.is_empty() {
            alloc::vec![String::new()]
        } else {
            s.schemas.clone()
        };
        let base = defaults(kind);
        for role in &roles {
            for schema in &schemas {
                let key = (role.clone(), schema.clone(), kind);
                let start = self.active_catalog().default_acls().get(&key).cloned();
                let mut acl = match start {
                    Some(a) => a,
                    None if schema.is_empty() => base.list(role),
                    None => Vec::new(),
                };
                list::edit(
                    &mut acl,
                    mask,
                    &grantees,
                    s.grant,
                    s.grant_option,
                    role,
                    true,
                )?;
                self.sort_acl(&mut acl);
                let unchanged = if schema.is_empty() {
                    same(&acl, &base.list(role))
                } else {
                    acl.is_empty()
                };
                let cat = self.active_catalog_mut();
                if unchanged {
                    cat.remove_default_acl(&key);
                } else {
                    *cat.default_acl_mut(key) = acl;
                }
            }
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: true,
        })
    }
}

impl Engine {
    /// [`Self::initial_acl`] for an object the current role creates under `key`.
    pub(crate) fn initial_acl_for(&self, kind: u8, key: &str) -> Option<Vec<AclItem>> {
        let schema = spg_sql::namespace::schema_of(key);
        self.initial_acl(kind, self.current_role(), schema)
    }

    /// The list a new object of `kind` owned by `owner` in `schema` starts
    /// with; `None` when that is the built-in default, which stays unwritten.
    pub(crate) fn initial_acl(&self, kind: u8, owner: &str, schema: &str) -> Option<Vec<AclItem>> {
        let defaults_of = self.active_catalog().default_acls();
        let global = defaults_of.get(&(String::from(owner), String::new(), kind));
        let local = (kind != b'n')
            .then(|| defaults_of.get(&(String::from(owner), String::from(schema), kind)))
            .flatten();
        let builtin = defaults(kind).list(owner);
        let mut acl = global.cloned().unwrap_or_else(|| builtin.clone());
        for item in local.into_iter().flatten() {
            let grantee = [item.grantee.clone()];
            // a GRANT is never refused
            let grantor = &item.grantor;
            let _ = list::edit(&mut acl, item.privs, &grantee, true, false, grantor, true);
            let _ = list::edit(
                &mut acl,
                item.grantable,
                &grantee,
                true,
                true,
                grantor,
                true,
            );
        }
        if same(&acl, &builtin) {
            return None;
        }
        self.sort_acl(&mut acl);
        Some(acl)
    }

    /// A list written from defaults is kept in role order, PUBLIC first.
    fn sort_acl(&self, acl: &mut [AclItem]) {
        let dir = crate::role_directory::RoleDirectory::of(self);
        let oid = |r: &str| {
            if r.is_empty() {
                0
            } else {
                dir.oid_of(r).unwrap_or(i64::MAX)
            }
        };
        acl.sort_by_key(|i| (oid(&i.grantee), oid(&i.grantor)));
    }

    /// The serial sequences of `table_key` (of one column, or all) exist from here on
    /// with what the owner's defaults give a new sequence; with nothing to
    /// apply they stay implicit until first used.
    pub(crate) fn serials_take_defaults(&mut self, table_key: &str, column: Option<&str>) {
        let Some(acl) = self.initial_acl_for(b'S', table_key) else {
            return;
        };
        let defs: Vec<_> = crate::sequence::implicit_sequences(self.active_catalog())
            .into_iter()
            .filter(|d| {
                d.owned_by
                    .as_ref()
                    .is_some_and(|(t, c)| t == table_key && column.is_none_or(|n| n == c))
            })
            .collect();
        for mut def in defs {
            def.acl = Some(acl.clone());
            let _ = self.active_catalog_mut().create_sequence(def, true);
        }
    }
}

/// `pg_catalog.pg_default_acl`.
pub(crate) fn synth_pg_default_acl(engine: &Engine) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
    let cat = engine.active_catalog();
    let dir = crate::role_directory::RoleDirectory::of(engine);
    let rows = cat
        .default_acls()
        .iter()
        .enumerate()
        .map(|(i, (key, acl))| {
            let (role, ns, kind) = key;
            let ns_oid = if ns.is_empty() {
                0
            } else {
                crate::system_catalog::builtin_schema_oid(ns)
                    .map(i64::from)
                    .or_else(|| cat.schema_oid(ns).map(i64::from))
                    .unwrap_or(0)
            };
            Row::new(alloc::vec![
                Value::BigInt(
                    cat.default_acl_oid(key)
                        .map_or(DEFAULT_ACL_OID_BASE + i as i64, i64::from)
                ),
                Value::BigInt(dir.oid_of(role).unwrap_or(0)),
                Value::BigInt(ns_oid),
                Value::Char1(*kind),
                list::render(Some(acl)).map_or(Value::Null, list::acl_value),
            ])
        })
        .collect();
    (default_acl_columns(), rows)
}

pub(crate) fn default_acl_columns() -> Vec<ColumnSchema> {
    alloc::vec![
        ColumnSchema::new("oid", DataType::Oid, false),
        ColumnSchema::new("defaclrole", DataType::Oid, false),
        ColumnSchema::new("defaclnamespace", DataType::Oid, false),
        ColumnSchema::new("defaclobjtype", DataType::Char1, false),
        ColumnSchema::new("defaclacl", DataType::AclItemArray, false),
    ]
}

/// Where a row's oid comes from when it has none: a row an image before
/// default privileges were numbered wrote, by its position.
const DEFAULT_ACL_OID_BASE: i64 = 9_400_000;
