//! The names of the objects that are neither a relation, a type nor a
//! routine, and the schema and name a key holds.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_storage::{OidClass, Value};

use super::{Catalogs, Named, int, q, text};
use crate::Engine;

impl Engine {
    /// The schema of the object under `key`, and as an identity writes it:
    /// a temporary one's is `pg_temp` whatever the session's number.
    pub(super) fn schemas_of(&self, key: &str) -> (String, String) {
        let (schema, bare) = spg_sql::namespace::split_key(key);
        if Self::temp_session_of(bare).is_none() {
            return (schema.to_string(), schema.to_string());
        }
        let cat = self.active_catalog();
        let namespace = crate::system_catalog::namespace_oid_for_relname(cat, key);
        let own = crate::system_catalog::schema_name_for_oid(cat, namespace);
        let written = String::from("pg_temp");
        (own.unwrap_or_else(|| written.clone()), written)
    }

    /// The name `key` holds, a temporary relation's as it was written.
    pub(super) fn listed<'k>(&'k self, key: &'k str) -> &'k str {
        let bare = spg_sql::namespace::bare_of(key);
        if Self::temp_session_of(bare).is_none() {
            return bare;
        }
        self.active_catalog().listed_name(key).unwrap_or(bare)
    }

    /// The key of the type, or of the relation whose row type, `oid` is.
    pub(crate) fn type_key_for_oid(&self, oid: i64) -> Option<String> {
        let cat = self.active_catalog();
        let oid = u32::try_from(oid).ok()?;
        cat.object_for_oid(OidClass::Type, oid)
            .or_else(|| cat.object_for_oid(OidClass::RowType, oid))
            .map(String::from)
    }

    /// An object named once in its schema: a collation, a statistics
    /// object, a text search dictionary or configuration, a conversion.
    pub(super) fn name_in_schema(&self, from: &Catalogs, class: i64, oid: i64) -> Option<Named> {
        let (catalog, name, namespace, kind) = match class {
            3456 => ("pg_collation", "collname", "collnamespace", "collation"),
            3381 => (
                "pg_statistic_ext",
                "stxname",
                "stxnamespace",
                "statistics object",
            ),
            3600 => (
                "pg_ts_dict",
                "dictname",
                "dictnamespace",
                "text search dictionary",
            ),
            3602 => (
                "pg_ts_config",
                "cfgname",
                "cfgnamespace",
                "text search configuration",
            ),
            _ => ("pg_conversion", "conname", "connamespace", "conversion"),
        };
        let rows = from.rows(self, catalog)?;
        let row = rows.find(oid)?;
        let name = text(rows.get(row, name))?;
        let schema = self.schema_named(rows.oid(row, namespace))?;
        Some(Named {
            describe: alloc::format!("{kind} {}", self.shown_in(&schema, &q(&name))),
            kind: kind.to_string(),
            schema: Some(schema.clone()),
            name: Some(q(&name)),
            identity: alloc::format!("{}.{}", q(&schema), q(&name)),
            names: alloc::vec![schema, name],
            args: Vec::new(),
        })
    }

    fn schema_named(&self, oid: i64) -> Option<String> {
        crate::system_catalog::schema_name_for_oid(self.active_catalog(), oid)
    }

    /// `name` (quoted), with its schema unless the search path has it.
    fn shown_in(&self, schema: &str, name: &str) -> String {
        if schema == "pg_catalog" || self.active_catalog().schema_on_path(schema) {
            return name.to_string();
        }
        alloc::format!("{}.{name}", q(schema))
    }

    pub(super) fn name_operator(&self, from: &Catalogs, oid: i64) -> Option<Named> {
        let rows = from.rows(self, "pg_operator")?;
        let row = rows.find(oid)?;
        let name = text(rows.get(row, "oprname"))?;
        let schema = self.schema_named(rows.oid(row, "oprnamespace"))?;
        let operands: Vec<String> = ["oprleft", "oprright"]
            .iter()
            .map(|c| rows.oid(row, c))
            .filter(|t| *t != 0)
            .map(|t| self.qualified_type(t))
            .collect();
        let prefix = if operands.len() == 1 { "NONE," } else { "" };
        let signature = alloc::format!("{name}({prefix}{})", operands.join(","));
        Some(Named {
            describe: alloc::format!("operator {}", self.shown_in(&schema, &signature)),
            kind: String::from("operator"),
            schema: Some(schema.clone()),
            name: None,
            identity: alloc::format!("{}.{signature}", q(&schema)),
            names: alloc::vec![schema, name],
            args: operands,
        })
    }

    pub(super) fn name_cast(&self, from: &Catalogs, oid: i64) -> Option<Named> {
        let rows = from.rows(self, "pg_cast")?;
        let row = rows.find(oid)?;
        let (source, target) = (rows.oid(row, "castsource"), rows.oid(row, "casttarget"));
        let shown = |t: i64| {
            let described = self.name_type(t)?.describe;
            described.strip_prefix("type ").map(String::from)
        };
        let (a, b) = (self.qualified_type(source), self.qualified_type(target));
        Some(Named {
            describe: alloc::format!("cast from {} to {}", shown(source)?, shown(target)?),
            kind: String::from("cast"),
            schema: None,
            name: None,
            identity: alloc::format!("({a} AS {b})"),
            names: alloc::vec![a],
            args: alloc::vec![b],
        })
    }

    /// A table or a schema in a publication.
    pub(super) fn name_published(&self, from: &Catalogs, class: i64, oid: i64) -> Option<Named> {
        let (catalog, publication, member, kind) = match class {
            6106 => (
                "pg_publication_rel",
                "prpubid",
                "prrelid",
                "publication relation",
            ),
            _ => (
                "pg_publication_namespace",
                "pnpubid",
                "pnnspid",
                "publication namespace",
            ),
        };
        let rows = from.rows(self, catalog)?;
        let row = rows.find(oid)?;
        let publication = self.name_by_row(from, 6104, rows.oid(row, publication))?;
        let member = rows.oid(row, member);
        let on = match class {
            6106 => self.name_relation(member, 0)?,
            _ => self.plain("schema", self.schema_named(member)?)?,
        };
        let pubname = publication.names[0].clone();
        Some(Named {
            describe: alloc::format!("publication of {} in publication {pubname}", on.describe),
            kind: kind.to_string(),
            schema: None,
            name: None,
            identity: alloc::format!("{} in publication {pubname}", on.identity),
            names: on.names,
            args: alloc::vec![pubname],
        })
    }

    pub(super) fn name_default_acl(&self, from: &Catalogs, oid: i64) -> Option<Named> {
        let rows = from.rows(self, "pg_default_acl")?;
        let row = rows.find(oid)?;
        let role = crate::role_directory::RoleDirectory::of(self)
            .name_of(rows.oid(row, "defaclrole"))?
            .to_string();
        let letter = match rows.get(row, "defaclobjtype")? {
            Value::Char1(b) => char::from(*b),
            _ => return None,
        };
        let (objects, word) = match letter {
            'r' => ("relations", "tables"),
            'S' => ("sequences", "sequences"),
            'f' => ("functions", "functions"),
            'T' => ("types", "types"),
            _ => ("schemas", "schemas"),
        };
        let schema = int(rows.get(row, "defaclnamespace")?)
            .filter(|n| *n != 0)
            .and_then(|n| self.schema_named(n));
        let within = schema
            .as_ref()
            .map_or_else(String::new, |s| alloc::format!(" in schema {}", q(s)));
        Some(Named {
            describe: alloc::format!(
                "default privileges on new {objects} belonging to role {}{within}",
                q(&role)
            ),
            kind: String::from("default acl"),
            schema: None,
            name: None,
            identity: alloc::format!("for role {}{within} on {word}", q(&role)),
            names: core::iter::once(role).chain(schema).collect(),
            args: alloc::vec![String::from(letter)],
        })
    }
}
