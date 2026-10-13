//! What the object an address `(classid, objid, objsubid)` names is called,
//! as PostgreSQL 18.6's `pg_describe_object`, `pg_identify_object` and
//! `pg_identify_object_as_address` word it, for the catalogs SPG keeps
//! objects in. A name in a description is written as `::regclass` and its
//! kin write it, qualified only off the search path; an identity is always
//! qualified.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_storage::{RegKind, Row, Value};

use crate::Engine;
use crate::eval::reg_types::RegScope;
use crate::eval::strings::pg_quote_ident as q;

mod answers;
mod builtin;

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

/// A synthesized catalog's rows, and the place of a column in them.
struct Rows {
    names: Vec<String>,
    rows: Vec<Row<'static>>,
}

impl Rows {
    fn new((schema, rows): (Vec<spg_storage::ColumnSchema>, Vec<Row<'static>>)) -> Self {
        Self {
            names: schema.into_iter().map(|c| c.name).collect(),
            rows,
        }
    }

    fn find(&self, oid: i64) -> Option<&Row<'static>> {
        let at = self.names.iter().position(|n| n == "oid")?;
        self.rows.iter().find(|r| int(&r.values[at]) == Some(oid))
    }

    fn get<'r>(&self, row: &'r Row<'static>, col: &str) -> Option<&'r Value<'static>> {
        self.names
            .iter()
            .position(|n| n == col)
            .map(|i| &row.values[i])
    }
}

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
    /// Every name of the object `(class, oid, sub)`, or `None` when no
    /// object is there.
    pub(crate) fn name_object(&self, class: i64, oid: i64, sub: i32) -> Option<Named> {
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
            3079 | 2612 | 2601 => self.name_by_row(class, oid),
            3456 => self.name_collation(oid),
            2606 => self.name_constraint(oid),
            2620 | 2604 | 2618 => self.name_attached(class, oid),
            _ => None,
        }
    }

    fn plain(&self, kind: &str, name: String) -> Option<Named> {
        Some(Named {
            describe: alloc::format!("{kind} {}", q(&name)),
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

    /// An extension, a language or an access method, from its catalog row.
    fn name_by_row(&self, class: i64, oid: i64) -> Option<Named> {
        let (catalog, col, kind) = match class {
            3079 => ("pg_extension", "extname", "extension"),
            2612 => ("pg_language", "lanname", "language"),
            _ => ("pg_am", "amname", "access method"),
        };
        let rows = Rows::new(self.catalog_rows(catalog)?);
        let name = text(rows.get(rows.find(oid)?, col))?;
        self.plain(kind, name)
    }

    fn catalog_rows(
        &self,
        name: &str,
    ) -> Option<(Vec<spg_storage::ColumnSchema>, Vec<Row<'static>>)> {
        use crate::system_catalog as sc;
        let cat = self.active_catalog();
        Some(match name {
            "pg_extension" => sc::synth_pg_extension(cat),
            "pg_language" => sc::synth_pg_language(),
            "pg_am" => sc::synth_pg_am(cat),
            "pg_collation" => {
                sc::synth_pg_collation(cat, &crate::role_directory::RoleDirectory::of(self))
            }
            "pg_constraint" => sc::synth_pg_constraint(cat),
            "pg_trigger" => sc::synth_pg_trigger(cat),
            "pg_attrdef" => sc::synth_pg_attrdef(cat),
            "pg_rewrite" => sc::synth_pg_rewrite(cat),
            _ => return None,
        })
    }

    fn name_relation(&self, oid: i64, sub: i32) -> Option<Named> {
        let cat = self.active_catalog();
        let key = super::relation_oids::relation_key_for_oid(cat, oid)?;
        let listed = super::relation_oids::relation_name_for_oid(cat, oid)?;
        let shown = super::relation_oids::relation_display_for_oid(cat, oid)?;
        let schema = String::from(spg_sql::namespace::schema_of(&key));
        let kind = self.relation_kind_word(&key);
        let identity = alloc::format!("{}.{}", q(&schema), q(&listed));
        if sub == 0 {
            return Some(Named {
                describe: alloc::format!("{kind} {shown}"),
                kind: kind.to_string(),
                schema: Some(schema.clone()),
                name: Some(q(&listed)),
                identity,
                names: alloc::vec![schema, listed],
                args: Vec::new(),
            });
        }
        let column = self.relation_column(&key, sub)?;
        Some(Named {
            describe: alloc::format!("column {} of {kind} {shown}", q(&column)),
            kind: alloc::format!("{kind} column"),
            schema: Some(schema.clone()),
            name: Some(q(&listed)),
            identity: alloc::format!("{identity}.{}", q(&column)),
            names: alloc::vec![schema, listed, column],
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
        let view = cat.view(key)?;
        let body = match spg_sql::parser::parse_statement(&view.body).ok()? {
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

    /// A type as PostgreSQL writes it with its schema: SQL's own names and
    /// their arrays bare, every other one qualified.
    fn qualified_type(&self, oid: i64) -> String {
        let element = crate::conversions::array_oid_element(oid);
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
        let cat = self.active_catalog();
        let key = cat.object_for_oid(spg_storage::OidClass::Type, u32::try_from(oid).ok()?)?;
        Some(alloc::format!(
            "{}.{}",
            q(spg_sql::namespace::schema_of(key)),
            q(spg_sql::namespace::bare_of(key))
        ))
    }

    fn name_type(&self, oid: i64) -> Option<Named> {
        let shown = crate::conversions::regtype_oid_to_name_owned(oid).or_else(|| {
            let cat = self.active_catalog();
            let key = cat.object_for_oid(spg_storage::OidClass::Type, u32::try_from(oid).ok()?)?;
            Some(spg_sql::namespace::display_key(key).clone())
        })?;
        let identity = self.qualified_type(oid);
        let (schema, typname) = match crate::system_catalog::builtin_typname(oid) {
            Some(t) => (String::from("pg_catalog"), String::from(t)),
            None => {
                let cat = self.active_catalog();
                let key =
                    cat.object_for_oid(spg_storage::OidClass::Type, u32::try_from(oid).ok()?)?;
                (
                    spg_sql::namespace::schema_of(key).to_string(),
                    spg_sql::namespace::bare_of(key).to_string(),
                )
            }
        };
        Some(Named {
            describe: alloc::format!("type {shown}"),
            kind: String::from("type"),
            schema: Some(schema),
            name: Some(q(&typname)),
            identity: identity.clone(),
            names: alloc::vec![identity],
            args: Vec::new(),
        })
    }

    fn name_collation(&self, oid: i64) -> Option<Named> {
        let rows = Rows::new(self.catalog_rows("pg_collation")?);
        let row = rows.find(oid)?;
        let name = text(rows.get(row, "collname"))?;
        let nsp = int(rows.get(row, "collnamespace")?)?;
        let schema = crate::system_catalog::schema_name_for_oid(self.active_catalog(), nsp)?;
        Some(Named {
            describe: alloc::format!("collation {}", q(&name)),
            kind: String::from("collation"),
            schema: Some(schema.clone()),
            name: Some(q(&name)),
            identity: alloc::format!("{}.{}", q(&schema), q(&name)),
            names: alloc::vec![schema, name],
            args: Vec::new(),
        })
    }

    fn name_constraint(&self, oid: i64) -> Option<Named> {
        let rows = Rows::new(self.catalog_rows("pg_constraint")?);
        let row = rows.find(oid)?;
        let con = text(rows.get(row, "conname"))?;
        let rel = int(rows.get(row, "conrelid")?).unwrap_or(0);
        if rel != 0 {
            let on = self.name_relation(rel, 0)?;
            let (schema, table) = (on.names[0].clone(), on.names[1].clone());
            return Some(Named {
                describe: alloc::format!("constraint {} on {}", q(&con), on.describe),
                kind: String::from("table constraint"),
                schema: Some(schema.clone()),
                name: None,
                identity: alloc::format!("{} on {}", q(&con), on.identity),
                names: alloc::vec![schema, table, con],
                args: Vec::new(),
            });
        }
        let domain = self.name_type(int(rows.get(row, "contypid")?)?)?;
        Some(Named {
            describe: alloc::format!("constraint {}", q(&con)),
            kind: String::from("domain constraint"),
            schema: domain.schema.clone(),
            name: None,
            identity: alloc::format!("{} on {}", q(&con), domain.identity),
            names: alloc::vec![domain.identity],
            args: alloc::vec![con],
        })
    }

    /// A trigger, a column default or a rule, each on a relation.
    fn name_attached(&self, class: i64, oid: i64) -> Option<Named> {
        let (catalog, rel_col) = match class {
            2620 => ("pg_trigger", "tgrelid"),
            2604 => ("pg_attrdef", "adrelid"),
            _ => ("pg_rewrite", "ev_class"),
        };
        let rows = Rows::new(self.catalog_rows(catalog)?);
        let row = rows.find(oid)?;
        let on = self.name_relation(int(rows.get(row, rel_col)?)?, 0)?;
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
                    alloc::format!("trigger {} on {}", q(&tg), on.describe),
                    alloc::format!("{} on {}", q(&tg), on.identity),
                )
            }
            2604 => {
                let attnum = i32::try_from(int(rows.get(row, "adnum")?)?).ok()?;
                let col = self.relation_column(&self.named_relation_key(&on)?, attnum)?;
                named(
                    "default value",
                    col.clone(),
                    alloc::format!("default value for column {} of {}", q(&col), on.describe),
                    alloc::format!("for {}.{}", on.identity, q(&col)),
                )
            }
            _ => {
                let rule = text(rows.get(row, "rulename"))?;
                named(
                    "rule",
                    rule.clone(),
                    alloc::format!("rule {} on {}", q(&rule), on.describe),
                    alloc::format!("{} on {}", q(&rule), on.identity),
                )
            }
        })
    }

    fn named_relation_key(&self, on: &Named) -> Option<String> {
        Some(spg_sql::namespace::qualified_key(
            &on.names[0],
            &on.names[1],
        ))
    }
}
