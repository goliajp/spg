//! A prepared statement read again once the search path binds a bare type
//! name otherwise than when it was prepared: PostgreSQL 18.6 analyzes a
//! prepared statement again after `search_path` changes, so `NULL::text`
//! prepared under `search_path = s, pg_catalog` names `s.text` there and
//! the built-in once the path no longer lists `s`; a statement whose
//! result would change type is refused as PostgreSQL refuses it. The
//! parameter types stay as PREPARE fixed them, and the arguments are taken
//! as those types before the statement is read again.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, Statement};
use spg_sql::namespace::{SEP, bare_of, schema_of};
use spg_storage::{Catalog, ColumnSchema, DataType, OidClass, Value};

use crate::{Engine, EngineError};

/// The type of each result column, a user type by its name.
fn shape(cols: &[ColumnSchema]) -> Vec<(DataType, [Option<&str>; 3])> {
    fn named(c: &ColumnSchema) -> [Option<&str>; 3] {
        [
            c.user_enum_type.as_deref(),
            c.user_composite_type.as_deref(),
            c.user_domain_type.as_deref(),
        ]
    }
    cols.iter().map(|c| (c.ty, named(c))).collect()
}

/// The key a cast target written `schema.bare` keeps, its schema spelled out
/// even for `public`, which a bare name may not reach.
fn key_in(schema: &str, bare: &str) -> String {
    alloc::format!("{schema}{SEP}{bare}")
}

/// The parameter types PREPARE fixed, written so that no search path reads
/// them otherwise: a user type, its array or a relation's row type by its
/// catalog key with the schema, a built-in by its own name; empty where no
/// type was declared or inferred. A declared name is kept as written unless
/// `shadowed` names the schema whose type it reaches; a keyword type name
/// (`int`) is the built-in and kept as written.
pub(super) fn fixed_types(
    cat: &Catalog,
    declared: &[String],
    inferred: &[u32],
    shadowed: &[(String, String)],
) -> Vec<String> {
    let named = |oid: u32| {
        let key = |class| {
            let k = cat.object_for_oid(class, oid)?;
            Some(key_in(schema_of(k), bare_of(k)))
        };
        key(OidClass::Type)
            .or_else(|| key(OidClass::ArrayType).map(|k| alloc::format!("{k}_array")))
            .or_else(|| key(OidClass::RowType))
            .or_else(|| crate::system_catalog::builtin_type_name(i64::from(oid)))
            .unwrap_or_default()
    };
    let as_declared = |d: &str| {
        let lower = d.trim().to_ascii_lowercase();
        let (stem, array) = lower
            .strip_suffix("[]")
            .map_or((lower.as_str(), ""), |s| (s.trim_end(), "_array"));
        // `int` unquoted is the built-in whatever the path holds
        if cat.keyword_type_is_built_in(stem) {
            return String::from(d);
        }
        match shadowed.iter().find(|(bare, _)| bare == stem) {
            Some((bare, schema)) => alloc::format!("{}{array}", key_in(schema, bare)),
            None => String::from(d),
        }
    };
    (0..declared.len().max(inferred.len()))
        .map(|i| match declared.get(i) {
            Some(d) if !d.is_empty() => as_declared(d),
            _ => inferred.get(i).map_or_else(String::new, |&oid| named(oid)),
        })
        .collect()
}

impl Engine {
    /// The schemas a bare name is looked for in, in order, as PostgreSQL
    /// 18.6 compares a path: only those that exist and the role may use,
    /// `$user` read as the role, `pg_catalog` and the session's temporary
    /// schema first unless the path places them. Two spellings of one
    /// list are one path; a schema created later changes it.
    pub(super) fn read_path(&self) -> Vec<String> {
        let raw = self
            .session_param("search_path")
            .unwrap_or("\"$user\", public");
        let entries = crate::acl::schema_gate::path::entries(raw);
        let written = |n: &str| entries.iter().any(|e| e.eq_ignore_ascii_case(n));
        let temp = self.made_temp_namespace();
        let mut out: Vec<String> = Vec::new();
        out.extend(temp.clone().filter(|_| !written("pg_temp")));
        if !written("pg_catalog") {
            out.push(String::from("pg_catalog"));
        }
        let cat = self.active_catalog();
        for e in &entries {
            let schema = match e.as_str() {
                "$user" => Some(String::from(self.current_role())),
                s if s.eq_ignore_ascii_case("pg_temp") => temp.clone(),
                s if s.eq_ignore_ascii_case("pg_catalog") => Some(String::from("pg_catalog")),
                s => Some(String::from(s)),
            };
            let Some(schema) = schema else { continue };
            let usable = schema == "pg_catalog"
                || Some(&schema) == temp.as_ref()
                || (cat.schema_exists(&schema) && self.schema_usable(&schema));
            if usable && !out.contains(&schema) {
                out.push(schema);
            }
        }
        out
    }

    /// `body` with its names bound as a statement sent alone binds them,
    /// as PREPARE analyses it.
    pub(super) fn bound(&self, body: &Statement) -> Statement {
        let mut bound = body.clone();
        let mysql = self.sess().speaks_mysql;
        crate::implicit_alias::bind_implicit_aliases(self.active_catalog(), mysql, &mut bound);
        crate::nested_joins::rewrite(self.active_catalog(), &mut bound);
        bound
    }

    /// Read the text of the statement prepared as `name` again when the
    /// search path changed since it was read and now shadows other type
    /// names; the arguments `args`, taken as the parameter types PREPARE
    /// fixed, when it was. A changed path that shadows the same names only
    /// moves the statement to that path: PostgreSQL 18.6 analyses a
    /// statement again when the path changes, not when a type created
    /// later comes to shadow a name under the same path.
    pub(super) fn reread_prepared(
        &mut self,
        name: &str,
        args: &[Expr],
    ) -> Result<Option<Vec<Value<'static>>>, EngineError> {
        let path = self.read_path();
        let Some(entry) = self.sess().prepared_statements.get(name) else {
            return Ok(None);
        };
        if entry.path == path {
            return Ok(None);
        }
        let types = self.parse_types();
        if entry.types == types {
            let prepared = alloc::sync::Arc::make_mut(&mut self.sess_mut().prepared_statements);
            if let Some(entry) = prepared.get_mut(name) {
                entry.path = path;
            }
            return Ok(None);
        }
        let (text, declared) = (entry.text.clone(), entry.param_types.clone());
        let (old, fixed) = (entry.body.clone(), entry.fixed.clone());
        let params = self.execute_arguments(args, &fixed, &old)?;
        let Statement::Prepare { mut body, .. } = self.parse_leaving_collations(&text, false)?.0
        else {
            return Ok(Some(params));
        };
        crate::nested_joins::rewrite(self.active_catalog(), &mut body);
        let (inferred, result) = self.describe_prepared_typed(&self.bound(&body), &fixed)?;
        let (_, before) = self.describe_prepared_typed(&self.bound(&old), &fixed)?;
        if shape(&before) != shape(&result) {
            return Err(EngineError::Raised {
                sqlstate: alloc::borrow::Cow::Borrowed("0A000"),
                message: String::from("cached plan must not change result type"),
            });
        }
        let zone_bind = self.zone_bind(&body, &declared, inferred);
        let result_types = super::result_types(&body, &result, &declared);
        let prepared = alloc::sync::Arc::make_mut(&mut self.sess_mut().prepared_statements);
        if let Some(entry) = prepared.get_mut(name) {
            (entry.body, entry.zone_bind, entry.result_types) = (*body, zone_bind, result_types);
            (entry.types, entry.path) = (types, path);
        }
        Ok(Some(params))
    }
}
