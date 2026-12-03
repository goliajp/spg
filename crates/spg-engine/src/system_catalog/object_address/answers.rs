//! The answers of the four address functions, as a value and as rows.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_storage::{RegKind, Row, Value};

use super::{int, q};
use crate::Engine;
use crate::eval::reg_types::RegScope;

impl Engine {
    /// `pg_describe_object` and its kin called as a function: the
    /// description, or the one row the others answer as a record.
    pub(crate) fn object_address_value(
        &self,
        function: &str,
        args: &[Value<'_>],
    ) -> Result<Value<'static>, crate::EngineError> {
        let args: Vec<Value<'static>> = args.iter().map(|v| v.clone().into_owned()).collect();
        if function == "pg_describe_object" {
            if args.first().and_then(int) == Some(0) {
                return Ok(Value::Null);
            }
            let found = self.addressed(&args)?.and_then(|(_, n)| n);
            return Ok(found.map_or(Value::Null, |n| Value::text(n.describe)));
        }
        if args.iter().take(3).any(|v| matches!(v, Value::Null)) {
            return Ok(Value::Null);
        }
        let (mut rows, schema) = self.object_address_rows(function, &args)?;
        let row = rows.pop().map(|r| r.values).unwrap_or_default();
        Ok(Value::Composite(
            schema.into_iter().map(|c| c.name).zip(row).collect(),
        ))
    }

    /// The one row each of the three address functions that answer a
    /// record gives, and its columns.
    fn object_address_rows(
        &self,
        function: &str,
        args: &[Value<'static>],
    ) -> Result<(Vec<Row<'static>>, Vec<spg_storage::ColumnSchema>), crate::EngineError> {
        use spg_storage::{ColumnSchema, DataType};
        let col = |n: &str, t: DataType| ColumnSchema::new(n, t, true);
        let opt = |s: Option<String>| s.map_or(Value::Null, Value::text);
        let arr = |v: Vec<String>| Value::TextArray(v.into_iter().map(Some).collect());
        if function == "pg_get_object_address" {
            let schema = alloc::vec![
                col("classid", DataType::Oid),
                col("objid", DataType::Oid),
                col("objsubid", DataType::Int),
            ];
            // a function's refusal, which PostgreSQL places nowhere in the
            // statement
            let (c, o, s) = self.object_at_address(args).map_err(|e| {
                let (sqlstate, message) = crate::sqlstate::error_to_wire(&e);
                crate::EngineError::Raised { sqlstate, message }
            })?;
            let row = Row::new(alloc::vec![
                Value::BigInt(c),
                Value::BigInt(o),
                Value::Int(s)
            ]);
            return Ok((alloc::vec![row], schema));
        }
        let found = self.addressed(args)?;
        if function == "pg_identify_object_as_address" {
            let schema = alloc::vec![
                col("type", DataType::Text),
                col("object_names", DataType::TextArray),
                col("object_args", DataType::TextArray),
            ];
            let row = match found {
                Some((_, Some(n))) => alloc::vec![Value::text(n.kind), arr(n.names), arr(n.args)],
                Some((kind, None)) => alloc::vec![Value::text(kind), Value::Null, Value::Null],
                None => alloc::vec![Value::Null, Value::Null, Value::Null],
            };
            return Ok((alloc::vec![Row::new(row)], schema));
        }
        let schema = alloc::vec![
            col("type", DataType::Text),
            col("schema", DataType::Text),
            col("name", DataType::Text),
            col("identity", DataType::Text),
        ];
        let row = match found {
            Some((_, Some(n))) => alloc::vec![
                Value::text(n.kind),
                opt(n.schema),
                opt(n.name),
                Value::text(n.identity)
            ],
            Some((kind, None)) => {
                alloc::vec![Value::text(kind), Value::Null, Value::Null, Value::Null]
            }
            None => alloc::vec![Value::Null, Value::Null, Value::Null, Value::Null],
        };
        Ok((alloc::vec![Row::new(row)], schema))
    }

    /// The kind of object `(classid, objid, objsubid)` addresses, and the
    /// object when it is there; `None` for a NULL argument.
    fn addressed(
        &self,
        args: &[Value<'static>],
    ) -> Result<Option<(String, Option<super::Named>)>, crate::EngineError> {
        let at = |i: usize| args.get(i).and_then(int);
        let (Some(class), Some(oid), Some(sub)) = (at(0), at(1), at(2)) else {
            return Ok(None);
        };
        let sub = i32::try_from(sub).unwrap_or(0);
        let Some(kind) = missing_kind(class) else {
            return Err(crate::EngineError::Raised {
                sqlstate: alloc::borrow::Cow::Borrowed("XX000"),
                message: alloc::format!("unsupported object class: {class}"),
            });
        };
        // a column of a relation that is there is named by its kind
        let kind = match self.name_object(class, oid, 0) {
            Some(rel) if class == 1259 && sub != 0 => alloc::format!("{} column", rel.kind),
            _ => String::from(kind),
        };
        Ok(Some((kind, self.name_object(class, oid, sub))))
    }

    /// `pg_get_object_address(type, names, args)`: the address of the
    /// object a type and its names reach, refused as PostgreSQL refuses a
    /// name that reaches nothing.
    fn object_at_address(
        &self,
        args: &[Value<'static>],
    ) -> Result<(i64, i64, i32), crate::EngineError> {
        let unsupported = |m: String| crate::EngineError::Unsupported(m);
        let words = |i: usize| -> Result<Vec<String>, crate::EngineError> {
            Ok(match args.get(i) {
                Some(Value::TextArray(v)) => v.iter().flatten().cloned().collect(),
                Some(Value::Text(t)) => crate::conversions::decode_text_array_literal(t)
                    .map_err(|_| unsupported(crate::conversions::malformed_array_literal(t)))?
                    .into_iter()
                    .flatten()
                    .collect(),
                _ => Vec::new(),
            })
        };
        let kind = match args.first() {
            Some(Value::Text(t)) => t.to_string(),
            _ => return Err(unsupported(String::from("unrecognized object type"))),
        };
        let (names, types) = (words(1)?, words(2)?);
        let joined = names.iter().map(|n| q(n)).collect::<Vec<_>>().join(".");
        let cat = self.active_catalog();
        let scope = RegScope {
            cat: Some(cat),
            engine: Some(self),
            roles: None,
        };
        let reg = |k: RegKind, text: &str| match crate::eval::reg_types::from_text(scope, k, text) {
            Ok(v) => int(&v).ok_or_else(|| unsupported(String::new())),
            Err(e) => Err(crate::EngineError::Eval(e)),
        };
        let relation = |text: &str| {
            let key = spg_sql::namespace::key_from_text(text);
            crate::eval::regclass_oid_for(cat, &key, text.contains('.'))
                .ok_or_else(|| unsupported(alloc::format!("relation \"{text}\" does not exist")))
        };
        Ok(match kind.as_str() {
            "table" | "view" | "sequence" | "index" | "materialized view" => {
                (1259, relation(&joined)?, 0)
            }
            "table column" | "view column" => {
                let (col, rel) = names
                    .split_last()
                    .ok_or_else(|| unsupported(String::from("column name must be qualified")))?;
                let rel_text = rel.iter().map(|n| q(n)).collect::<Vec<_>>().join(".");
                let oid = relation(&rel_text)?;
                let key = crate::system_catalog::relation_oids::relation_key_for_oid(cat, oid)
                    .unwrap_or_default();
                let attnum = cat.get(&key).and_then(|t| {
                    let s = t.schema();
                    s.columns
                        .iter()
                        .position(|c| c.name == *col)
                        .map(|i| i32::from(s.attnum_of(i)))
                });
                let attnum = attnum.ok_or_else(|| {
                    unsupported(alloc::format!(
                        "column \"{col}\" of relation \"{}\" does not exist",
                        rel.last().map_or("", String::as_str)
                    ))
                })?;
                (1259, oid, attnum)
            }
            "function" | "procedure" | "aggregate" => (
                1255,
                reg(
                    RegKind::Procedure,
                    &alloc::format!("{joined}({})", types.join(",")),
                )?,
                0,
            ),
            "type" | "domain" => {
                let lower = joined.to_ascii_lowercase();
                let user = || {
                    let key = cat.user_type_key(&joined)?;
                    cat.oid_of(spg_storage::OidClass::Type, &key).map(i64::from)
                };
                let oid = crate::conversions::regtype_name_to_oid(&lower)
                    .or_else(|| crate::system_catalog::builtin_type_oid(&lower))
                    .or_else(user)
                    .ok_or_else(|| {
                        unsupported(alloc::format!("type \"{joined}\" does not exist"))
                    })?;
                (1247, oid, 0)
            }
            "schema" => (2615, reg(RegKind::Namespace, &joined)?, 0),
            "role" => (1260, reg(RegKind::Role, &joined)?, 0),
            "database" => {
                let name = names.first().cloned().unwrap_or_default();
                let oid = crate::system_catalog::database_oid(self, &name).ok_or_else(|| {
                    unsupported(alloc::format!("database \"{name}\" does not exist"))
                })?;
                (1262, oid, 0)
            }
            _ => {
                return Err(unsupported(alloc::format!(
                    "unsupported object type \"{kind}\""
                )));
            }
        })
    }
}

/// The kind PostgreSQL names an address in `class` by when nothing is
/// there; `None` for a catalog it cannot address.
fn missing_kind(class: i64) -> Option<&'static str> {
    Some(match class {
        1259 => "relation",
        1255 => "routine",
        1247 => "type",
        2615 => "schema",
        2606 => "constraint",
        2620 => "trigger",
        2604 => "default value",
        2618 => "rule",
        1260 => "role",
        1262 => "database",
        3079 => "extension",
        2612 => "language",
        2601 => "access method",
        3456 => "collation",
        3381 => "statistics object",
        3600 => "text search dictionary",
        3602 => "text search configuration",
        2607 => "conversion",
        2617 => "operator",
        2605 => "cast",
        3256 => "policy",
        6104 => "publication",
        6106 => "publication relation",
        6237 => "publication namespace",
        826 => "default acl",
        _ => return None,
    })
}
