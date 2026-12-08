//! What the object at `(classid, objid, objsubid)` is called, as PostgreSQL
//! 18.6's `pg_describe_object` and `pg_identify_object[_as_address]` word
//! it: a description qualifies a name only off the search path, as
//! `::regclass` does; an identity always qualifies.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_storage::{RegKind, Value};

use crate::Engine;
use crate::eval::reg_types::RegScope;
use crate::eval::strings::pg_quote_ident as q;

mod answers;
mod builtin;
mod catalogs;
mod kinds;

pub(crate) use catalogs::{Catalogs, Rows};

/// One object, every way PostgreSQL names it.
pub(crate) struct Named {
    pub describe: String,
    pub kind: String,
    pub schema: Option<String>,
    pub name: Option<String>,
    pub identity: String,
    pub names: Vec<String>,
    pub args: Vec<String>,
}

/// The types whose SQL name PostgreSQL writes without a schema.
const SQL_NAMED: [&str; 16] = [
    "bit",
    "bool",
    "bpchar",
    "float4",
    "float8",
    "int2",
    "int4",
    "int8",
    "interval",
    "numeric",
    "time",
    "timetz",
    "timestamp",
    "timestamptz",
    "varbit",
    "varchar",
];

fn int(v: &Value<'_>) -> Option<i64> {
    match v {
        Value::Int(n) => Some(i64::from(*n)),
        Value::BigInt(n) => Some(*n),
        Value::SmallInt(n) => Some(i64::from(*n)),
        Value::RegClass(n, _) | Value::RegType(n, _) | Value::Reg(_, n, _) => Some(*n),
        _ => None,
    }
}

fn text(v: Option<&Value<'_>>) -> Option<String> {
    match v? {
        Value::Null => None,
        v => Some(crate::eval::value_to_text(v)),
    }
}

impl Engine {
    /// Every name of the object `(class, oid, sub)`; `None` for no object.
    pub(crate) fn name_object(&self, class: i64, oid: i64, sub: i32) -> Option<Named> {
        self.name_object_from(&Catalogs::default(), class, oid, sub)
    }

    /// [`Self::name_object`], reading `from` for the catalogs it looks in:
    /// one set for many objects of one catalog.
    pub(crate) fn name_object_from(
        &self,
        from: &Catalogs,
        class: i64,
        oid: i64,
        sub: i32,
    ) -> Option<Named> {
        match class {
            1259 => self
                .name_relation(oid, sub)
                .or_else(|| self.name_builtin_relation(oid, sub)),
            1255 => self.name_routine(oid),
            1247 => Some(self.name_type(oid)?),
            2615 => self.plain(
                "schema",
                crate::system_catalog::schema_name_for_oid(self.active_catalog(), oid)?,
            ),
            1260 => self.plain(
                "role",
                crate::role_directory::RoleDirectory::of(self)
                    .name_of(oid)?
                    .to_string(),
            ),
            1262 => self.plain("database", self.database_name(oid)?),
            3079 | 2612 | 2601 | 6104 => self.name_by_row(from, class, oid),
            3456 | 3381 | 3600 | 3602 | 2607 => self.name_in_schema(from, class, oid),
            2606 => self.name_constraint(from, oid),
            2620 | 2604 | 2618 | 3256 => self.name_attached(from, class, oid),
            2617 => self.name_operator(from, oid),
            2605 => self.name_cast(from, oid),
            6106 | 6237 => self.name_published(from, class, oid),
            826 => self.name_default_acl(from, oid),
            _ => None,
        }
    }

    fn plain(&self, kind: &str, name: String) -> Option<Named> {
        Some(Named {
            describe: alloc::format!("{kind} {name}"),
            kind: kind.to_string(),
            schema: None,
            name: Some(q(&name)),
            identity: q(&name),
            names: alloc::vec![name],
            args: Vec::new(),
        })
    }

    fn database_name(&self, oid: i64) -> Option<String> {
        crate::system_catalog::databases(self)
            .into_iter()
            .find(|(o, _)| *o == oid)
            .map(|(_, n)| n)
    }

    /// An extension, a publication, a language or an access method, from its catalog row.
    fn name_by_row(&self, from: &Catalogs, class: i64, oid: i64) -> Option<Named> {
        let (catalog, col, kind) = match class {
            3079 => ("pg_extension", "extname", "extension"),
            6104 => ("pg_publication", "pubname", "publication"),
            2612 => ("pg_language", "lanname", "language"),
            _ => ("pg_am", "amname", "access method"),
        };
        let rows = from.rows(self, catalog)?;
        let name = text(rows.get(rows.find(oid)?, col))?;
        self.plain(kind, name)
    }

    fn name_relation(&self, oid: i64, sub: i32) -> Option<Named> {
        let cat = self.active_catalog();
        let key = super::relation_oids::relation_key_for_oid(cat, oid)?;
        let listed = super::relation_oids::relation_name_for_oid(cat, oid)?;
        let kind = self.relation_kind_word(&key);
        // an index is in its table's schema, a temporary table's included
        let owner = (kind == "index")
            .then(|| {
                super::catalog_indexes(cat)
                    .into_iter()
                    .find(|ix| ix.oid == oid)
            })
            .flatten()
            .map_or_else(|| key.clone(), |ix| ix.table);
        let (schema, written) = self.schemas_of(&owner);
        let shown = match super::relation_oids::relation_display_for_oid(cat, oid)? {
            own if schema == written => own,
            _ => q(&listed),
        };
        let identity = alloc::format!("{}.{}", q(&written), q(&listed));
        if sub == 0 {
            return Some(Named {
                describe: alloc::format!("{kind} {shown}"),
                kind: kind.to_string(),
                schema: Some(schema.clone()),
                name: Some(q(&listed)),
                identity,
                names: alloc::vec![written, listed],
                args: Vec::new(),
            });
        }
        let column = self.relation_column(&key, sub)?;
        Some(Named {
            describe: alloc::format!("column {column} of {kind} {shown}"),
            kind: alloc::format!("{kind} column"),
            schema: Some(schema.clone()),
            name: Some(q(&listed)),
            identity: alloc::format!("{identity}.{}", q(&column)),
            names: alloc::vec![written, listed, column],
            args: Vec::new(),
        })
    }

    fn relation_kind_word(&self, key: &str) -> &'static str {
        let cat = self.active_catalog();
        if cat.materialized_views().contains_key(key) {
            "materialized view"
        } else if cat.view(key).is_some() {
            "view"
        } else if cat.composite_types().contains_key(key) {
            "composite type"
        } else if crate::sequence::catalog_sequences(cat)
            .iter()
            .any(|(k, _)| k == key)
        {
            "sequence"
        } else if cat.get(key).is_some() {
            "table"
        } else {
            "index"
        }
    }

    /// The name of column `attnum` of the relation `key`.
    fn relation_column(&self, key: &str, attnum: i32) -> Option<String> {
        let cat = self.active_catalog();
        if let Some(t) = cat.get(key) {
            let schema = t.schema();
            let at =
                (0..schema.columns.len()).find(|i| i32::from(schema.attnum_of(*i)) == attnum)?;
            return Some(schema.columns[at].name.clone());
        }
        if let Some(c) = cat.composite_types().get(key) {
            let at = usize::try_from(attnum).ok()?.checked_sub(1)?;
            return c.fields.get(at).map(|(n, _)| n.clone());
        }
        let view = cat.view(key)?;
        let body = match spg_sql::parser::parse_stored_statement(&view.body).ok()? {
            spg_sql::ast::Statement::Select(s) => s,
            _ => return None,
        };
        let cols = self.view_output_columns(&body, &view.columns).ok()?;
        let at = usize::try_from(attnum).ok()?.checked_sub(1)?;
        cols.get(at).map(|(n, _)| n.clone())
    }

    /// A function, a procedure or an aggregate.
    fn name_routine(&self, oid: i64) -> Option<Named> {
        let cat = self.active_catalog();
        let scope = RegScope {
            cat: Some(cat),
            engine: Some(self),
            roles: None,
        };
        let Value::Reg(_, _, shown) =
            crate::eval::reg_types::from_oid(scope, RegKind::Procedure, oid)
        else {
            return None;
        };
        if shown.parse::<i64>().is_ok() {
            return None;
        }
        let (schema, name, kind, arg_oids) =
            if let Some(f) = super::function_oids::user_function_for_oid(cat, oid) {
                let kind = if f.returns == crate::procedure::PROCEDURE {
                    "procedure"
                } else {
                    "function"
                };
                let args = super::function_oids::declared_arg_oids(cat, &f.args_repr);
                (
                    spg_sql::namespace::schema_of(&f.name).to_string(),
                    spg_sql::namespace::bare_of(&f.name).to_string(),
                    kind,
                    args,
                )
            } else if let Some(a) = super::pg_aggregate::aggregate_for_oid(cat, oid) {
                let args = super::function_oids::declared_arg_oids(cat, &a.args_repr);
                (
                    spg_sql::namespace::schema_of(&a.name).to_string(),
                    spg_sql::namespace::bare_of(&a.name).to_string(),
                    "aggregate",
                    args,
                )
            } else {
                let (_, name, ..) = crate::system_catalog::PG_PROC_FUNCS
                    .iter()
                    .find(|(o, ..)| *o == oid)?;
                let args = crate::system_catalog::builtin_argtypes(oid)
                    .unwrap_or(&[])
                    .to_vec();
                (
                    String::from("pg_catalog"),
                    String::from(*name),
                    "function",
                    args,
                )
            };
        let types: Vec<String> = arg_oids
            .iter()
            .map(|t| self.qualified_type(i64::from(*t)))
            .collect();
        Some(Named {
            describe: alloc::format!("function {shown}"),
            kind: kind.to_string(),
            schema: Some(schema.clone()),
            name: None,
            identity: alloc::format!("{}.{}({})", q(&schema), q(&name), types.join(",")),
            names: alloc::vec![schema, name],
            args: types,
        })
    }

    /// A type with its schema: SQL's own names and their arrays bare.
    fn qualified_type(&self, oid: i64) -> String {
        let cat = self.active_catalog();
        let element = crate::conversions::array_oid_element(oid)
            .or_else(|| super::user_types::array_element_oid(cat, oid));
        let (base, suffix) = element.map_or((oid, ""), |e| (e, "[]"));
        let shown =
            crate::conversions::regtype_oid_to_name_owned(base).unwrap_or_else(|| base.to_string());
        let typname = crate::system_catalog::builtin_type_name(base);
        let written = match typname {
            Some(t) if SQL_NAMED.contains(&t.as_str()) => shown,
            Some(t) => alloc::format!("pg_catalog.{}", q(&t)),
            None => self.user_type_identity(base).unwrap_or(shown),
        };
        alloc::format!("{written}{suffix}")
    }

    fn user_type_identity(&self, oid: i64) -> Option<String> {
        let key = self.type_key_for_oid(oid)?;
        Some(alloc::format!(
            "{}.{}",
            q(&self.schemas_of(&key).1),
            q(self.listed(&key))
        ))
    }

    fn name_type(&self, oid: i64) -> Option<Named> {
        let cat = self.active_catalog();
        let element = super::user_types::array_element_oid(cat, oid);
        let own = element.unwrap_or(oid);
        let shown = crate::conversions::regtype_oid_to_name_owned(own)
            .or_else(|| super::row_types::row_type_name(cat, own))
            .or_else(|| {
                Some(spg_sql::namespace::display_key(
                    &self.type_key_for_oid(own)?,
                ))
            })?;
        let identity = self.qualified_type(oid);
        let (schema, typname) = match crate::system_catalog::builtin_typname(oid) {
            Some(t) => (String::from("pg_catalog"), String::from(t)),
            None => {
                let key = self.type_key_for_oid(own)?;
                (self.schemas_of(&key).0, self.listed(&key).to_string())
            }
        };
        let (array, prefix) = element.map_or(("", ""), |_| ("[]", "_"));
        Some(Named {
            describe: alloc::format!("type {shown}{array}"),
            kind: String::from("type"),
            schema: Some(schema),
            name: Some(q(&alloc::format!("{prefix}{typname}"))),
            identity: identity.clone(),
            names: alloc::vec![identity],
            args: Vec::new(),
        })
    }

    fn name_constraint(&self, from: &Catalogs, oid: i64) -> Option<Named> {
        let rows = from.rows(self, "pg_constraint")?;
        let row = rows.find(oid)?;
        let con = text(rows.get(row, "conname"))?;
        let rel = int(rows.get(row, "conrelid")?).unwrap_or(0);
        if rel != 0 {
            let on = self.name_relation(rel, 0)?;
            let (schema, table) = (on.names[0].clone(), on.names[1].clone());
            return Some(Named {
                describe: alloc::format!("constraint {con} on {}", on.describe),
                kind: String::from("table constraint"),
                schema: on.schema.clone(),
                name: None,
                identity: alloc::format!("{} on {}", q(&con), on.identity),
                names: alloc::vec![schema, table, con],
                args: Vec::new(),
            });
        }
        let domain = self.name_type(int(rows.get(row, "contypid")?)?)?;
        Some(Named {
            describe: alloc::format!("constraint {con}"),
            kind: String::from("domain constraint"),
            schema: domain.schema.clone(),
            name: None,
            identity: alloc::format!("{} on {}", q(&con), domain.identity),
            names: alloc::vec![domain.identity],
            args: alloc::vec![con],
        })
    }

    /// A trigger, a column default, a policy or a rule, each on a relation.
    fn name_attached(&self, from: &Catalogs, class: i64, oid: i64) -> Option<Named> {
        let (catalog, rel_col) = match class {
            2620 => ("pg_trigger", "tgrelid"),
            2604 => ("pg_attrdef", "adrelid"),
            3256 => ("pg_policy", "polrelid"),
            _ => ("pg_rewrite", "ev_class"),
        };
        let rows = from.rows(self, catalog)?;
        let row = rows.find(oid)?;
        let rel = int(rows.get(row, rel_col)?)?;
        let on = self.name_relation(rel, 0)?;
        let (schema, table) = (on.names[0].clone(), on.names[1].clone());
        let named = |kind: &str, own: String, describe: String, identity: String| Named {
            describe,
            kind: kind.to_string(),
            schema: None,
            name: None,
            identity,
            names: alloc::vec![schema.clone(), table.clone(), own],
            args: Vec::new(),
        };
        Some(match class {
            2620 => {
                let tg = text(rows.get(row, "tgname"))?;
                named(
                    "trigger",
                    tg.clone(),
                    alloc::format!("trigger {tg} on {}", on.describe),
                    alloc::format!("{} on {}", q(&tg), on.identity),
                )
            }
            2604 => {
                let attnum = i32::try_from(int(rows.get(row, "adnum")?)?).ok()?;
                let col = self.relation_column(
                    &super::relation_oids::relation_key_for_oid(self.active_catalog(), rel)?,
                    attnum,
                )?;
                named(
                    "default value",
                    col.clone(),
                    alloc::format!("default value for column {col} of {}", on.describe),
                    alloc::format!("for {}.{}", on.identity, q(&col)),
                )
            }
            _ => {
                let (kind, col) = match class {
                    3256 => ("policy", "polname"),
                    _ => ("rule", "rulename"),
                };
                let own = text(rows.get(row, col))?;
                named(
                    kind,
                    own.clone(),
                    alloc::format!("{kind} {own} on {}", on.describe),
                    alloc::format!("{} on {}", q(&own), on.identity),
                )
            }
        })
    }
}
