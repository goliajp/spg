//! A prepared statement read again once the search path binds a bare type
//! name otherwise than when it was prepared: PostgreSQL 18.6 analyzes a
//! prepared statement again after `search_path` changes, so `NULL::text`
//! prepared under `search_path = s, pg_catalog` names `s.text` there and
//! the built-in once the path no longer lists `s`; a statement whose
//! result would change type is refused as PostgreSQL refuses it. The
//! parameter types stay as PREPARE fixed them, and the arguments are taken
//! as those types before the statement is read again.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, Statement};
use spg_sql::namespace::{SEP, bare_of, schema_of};
use spg_storage::{Catalog, ColumnSchema, DataType, OidClass, Value};

use crate::users::UserStore;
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

/// How a session reads bare type names: its search path as
/// [`Engine::read_path`] compares one, and the built-in type names a user
/// type shadows on it. A statement a client prepared with Parse keeps the
/// reading it was parsed under.
#[derive(Debug, Clone)]
pub struct TypeReading {
    stamp: Stamp,
    path: Vec<String>,
    types: Vec<(String, String)>,
    marker: Marker,
}

/// How often any session read its search path anew, and how often any
/// left a section it could write in: while neither moved, no session's
/// path reaches anything else, and a Bind need not ask an engine.
type Marker = (u64, u64);

static WRITE_SECTIONS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// A section that could publish a schema, a grant or a type has ended.
pub(crate) fn write_section_ended() {
    WRITE_SECTIONS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
}

fn marker() -> Marker {
    let writes = WRITE_SECTIONS.load(core::sync::atomic::Ordering::Relaxed);
    (crate::ddl::clause_collation::path_generation(), writes)
}

/// What a path was read from: which reading of the session's
/// `search_path` (a new one for each SET, RESET or role change), whether
/// the temporary schema was made, the schemas with their ACLs and owners,
/// the types and relations, and the roles, which any session may change.
#[derive(Debug, Clone)]
struct Stamp {
    generation: u64,
    temp_made: bool,
    schemas: spg_storage::SchemaMark,
    types: spg_storage::TypeTablesMark,
    roles: RoleMark,
}

/// The committed roles, which say whether a role is a superuser, and those
/// of the open transaction, once it changed any, which say what a role is a
/// member of. Holding them makes the next write to either copy it, so roles
/// still shared with the mark are the same roles.
#[derive(Debug, Clone)]
struct RoleMark {
    committed: Arc<UserStore>,
    own: Option<Arc<UserStore>>,
}

/// Whether a type a name read as when `then` was taken is gone from `now`.
fn a_type_is_gone(then: &[(String, String)], now: &[(String, String)]) -> bool {
    then.iter().any(|t| !now.contains(t))
}

impl TypeReading {
    /// Whether a statement parsed under `self` reads its type names
    /// otherwise under `now`: the path changed, and with it what the names
    /// reach. A path that changed and shadows the same names leaves the
    /// statement as it was read, as [`Engine::reread_prepared`] does; one
    /// whose name reached a type since dropped is read again all the same.
    #[must_use]
    pub fn reads_otherwise(&self, now: &Self) -> bool {
        (self.path != now.path && self.types != now.types)
            || a_type_is_gone(&self.types, &now.types)
    }

    /// `self` kept for a statement not read again under `now`: a path that
    /// changed but shadows the same names moves the statement to it, as
    /// PostgreSQL 18.6 analyzes it again there; it is compared with the
    /// session's path once that is read from something else.
    pub fn keep_under(&mut self, now: &Self) {
        if self.path == now.path {
            (self.stamp, self.marker) = (now.stamp.clone(), now.marker);
        } else {
            *self = now.clone();
        }
    }
}

impl TypeReading {
    /// `None` while no session read its path anew or left a section it
    /// could write in since this reading was taken or last found
    /// unmoved: the session's path then reads what it read. Otherwise
    /// what to pass [`Self::unmoved_since`] once
    /// [`Engine::type_reading_moved`], asked after, finds nothing moved.
    #[must_use]
    pub fn touched(&self) -> Option<(u64, u64)> {
        let now = marker();
        (now != self.marker).then_some(now)
    }

    /// The session's path was found unmoved after `touched` was read.
    pub fn unmoved_since(&mut self, touched: (u64, u64)) {
        self.marker = touched;
    }
}

impl Engine {
    /// This session's [`TypeReading`] now.
    #[must_use]
    pub fn type_reading(&self) -> TypeReading {
        // read first: what moves while the rest is read is seen at the next Bind
        let marker = marker();
        TypeReading {
            marker,
            stamp: self.type_reading_stamp(),
            path: self.read_path(),
            types: self.parse_types(),
        }
    }

    /// This session's [`TypeReading`] now, unless its path was read from
    /// what `then` was: a Bind of a statement prepared under an unchanged
    /// path then reads nothing more.
    #[must_use]
    pub fn type_reading_moved(&self, then: &TypeReading) -> Option<TypeReading> {
        let s = self.sess();
        let same = s.type_path.generation == then.stamp.generation
            && s.temp_namespace_made == then.stamp.temp_made
            && (self.active_catalog()).schemas_unchanged(&then.stamp.schemas)
            && (self.active_catalog()).type_tables_unchanged(&then.stamp.types)
            && self.roles_unchanged(&then.stamp.roles);
        (!same).then(|| self.type_reading())
    }

    fn type_reading_stamp(&self) -> Stamp {
        let s = self.sess();
        Stamp {
            generation: s.type_path.generation,
            temp_made: s.temp_namespace_made,
            schemas: self.active_catalog().schema_mark(),
            types: self.active_catalog().type_tables_mark(),
            roles: RoleMark {
                committed: self.world.users.clone(),
                own: self.own_roles().cloned(),
            },
        }
    }

    /// The roles as the open transaction has changed them.
    fn own_roles(&self) -> Option<&Arc<UserStore>> {
        let state = self.current_tx.and_then(|tx| self.tx_catalogs.get(&tx));
        state.and_then(|state| state.copy.users.as_ref())
    }

    fn roles_unchanged(&self, mark: &RoleMark) -> bool {
        Arc::ptr_eq(&self.world.users, &mark.committed)
            && match (self.own_roles(), &mark.own) {
                (Some(now), Some(then)) => Arc::ptr_eq(now, then),
                (now, then) => now.is_none() && then.is_none(),
            }
    }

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
            // a schema dropped and made again under its name is another schema
            let schema = match cat.schema_oid(&schema) {
                Some(oid) if usable => alloc::format!("{schema}#{oid}"),
                _ => schema,
            };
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
        // a statement that read no name as a user type has none to lose
        if entry.path == path && entry.types.is_empty() {
            return Ok(None);
        }
        let types = self.parse_types();
        let gone = a_type_is_gone(&entry.types, &types);
        if entry.path == path && !gone {
            return Ok(None);
        }
        if entry.types == types {
            let prepared = Arc::make_mut(&mut self.sess_mut().prepared_statements);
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
        // the reading before names a type since dropped: no result to keep
        let before = match self.describe_prepared_typed(&self.bound(&old), &fixed) {
            Err(_) if gone => None,
            before => Some(before?.1),
        };
        if before.is_some_and(|before| shape(&before) != shape(&result)) {
            return Err(EngineError::Raised {
                sqlstate: alloc::borrow::Cow::Borrowed("0A000"),
                message: String::from("cached plan must not change result type"),
            });
        }
        let zone_bind = self.zone_bind(&body, &declared, inferred);
        let result_types = super::result_types(&body, &result, &declared);
        let prepared = Arc::make_mut(&mut self.sess_mut().prepared_statements);
        if let Some(entry) = prepared.get_mut(name) {
            (entry.body, entry.zone_bind, entry.result_types) = (*body, zone_bind, result_types);
            (entry.types, entry.path) = (types, path);
        }
        Ok(Some(params))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::IMPLICIT_TX;

    #[test]
    fn a_membership_undone_in_a_block_moves_the_reading_back() {
        let mut e = Engine::new();
        let run = |e: &mut Engine, sql: &str| {
            e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
        };
        for sql in [
            "CREATE ROLE u",
            "CREATE ROLE g",
            "CREATE SCHEMA s",
            "GRANT USAGE ON SCHEMA s TO g",
            "GRANT g TO u WITH ADMIN TRUE, INHERIT FALSE",
            "SET ROLE u",
            "SET search_path = s, pg_catalog",
            "BEGIN",
            "SAVEPOINT a",
        ] {
            run(&mut e, sql);
        }
        let moved = |e: &mut Engine, then: &TypeReading| {
            let now = e.seeing_tx(IMPLICIT_TX, |e| e.type_reading_moved(then));
            now.map(|now| now.path != then.path)
        };
        let reading = |e: &mut Engine| e.seeing_tx(IMPLICIT_TX, |e| e.type_reading());
        let grant = "GRANT g TO u WITH INHERIT TRUE";
        for undo in ["ROLLBACK TO a", "ROLLBACK"] {
            let before = reading(&mut e);
            assert_eq!(moved(&mut e, &before), None);
            run(&mut e, grant);
            assert_eq!(moved(&mut e, &before), Some(true), "{grant}");
            let granted = reading(&mut e);
            run(&mut e, undo);
            assert_eq!(moved(&mut e, &granted), Some(true), "{undo}");
        }
        let before = reading(&mut e);
        run(
            &mut e,
            "DO $$ BEGIN GRANT g TO u WITH INHERIT TRUE; RAISE EXCEPTION 'x'; \
             EXCEPTION WHEN raise_exception THEN NULL; END $$",
        );
        assert_ne!(moved(&mut e, &before), Some(true));
    }
}
