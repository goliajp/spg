//! What a statement says when a name it acts on is not there.
//!
//! PostgreSQL 18.6, measured: a utility statement looks its relation's
//! schema up first, so a missing schema is what it reports (`ALTER TABLE
//! nosch.t …` → `schema "nosch" does not exist`), while a query does not
//! (`SELECT * FROM nosch.t` → `relation "nosch.t" does not exist`). A DROP
//! that finds nothing names the object bare (`DROP TABLE s1.t` → `table
//! "t" does not exist`), and its IF EXISTS skips with the same words.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{AlterIndexTarget, AlterObjectKind, MaintainKind, Statement};
use spg_sql::namespace::{bare_of, schema_of};

use crate::{Engine, EngineError};

/// The relations a utility statement acts on, when it reports a missing
/// schema as an error; its IF EXISTS forms answer at the object instead.
fn utility_targets(stmt: &Statement) -> Vec<&str> {
    fn one(s: &str) -> Vec<&str> {
        alloc::vec![s]
    }
    fn all(v: &[String]) -> Vec<&str> {
        v.iter().map(String::as_str).collect()
    }
    match stmt {
        Statement::DropTable {
            names,
            if_exists: false,
            ..
        }
        | Statement::DropView {
            names,
            if_exists: false,
            ..
        }
        | Statement::DropSequence {
            names,
            if_exists: false,
        }
        | Statement::DropMaterializedView {
            names,
            if_exists: false,
        }
        | Statement::Truncate { tables: names, .. } => all(names),
        Statement::DropIndex {
            name,
            if_exists: false,
            ..
        }
        | Statement::RefreshMaterializedView { name, .. }
        | Statement::DropTrigger {
            table: name,
            if_exists: false,
            ..
        }
        | Statement::DropRule {
            table: name,
            if_exists: false,
            ..
        }
        | Statement::Vacuum {
            table: Some(name), ..
        }
        | Statement::Analyze(Some(name)) => one(name),
        Statement::DropPolicy(p) if !p.if_exists => one(&p.table),
        Statement::CreatePolicy(p) => one(&p.table),
        Statement::CreateTrigger(c) => one(&c.table),
        Statement::CreateIndex(c) => one(&c.table),
        Statement::AlterTable(a) if !a.if_exists => one(&a.name),
        Statement::AlterSequence(s) if !s.if_exists => one(&s.name),
        Statement::AlterIndex(a)
            if !matches!(
                a.target,
                AlterIndexTarget::Rename {
                    if_exists: true,
                    ..
                }
            ) =>
        {
            one(&a.name)
        }
        Statement::AlterObjectRename { kind, name, .. }
        | Statement::AlterObjectOwner { kind, name, .. }
            if matches!(
                kind,
                AlterObjectKind::View
                    | AlterObjectKind::MaterializedView
                    | AlterObjectKind::Sequence
            ) =>
        {
            one(name)
        }
        Statement::RenameTables(pairs) => pairs.iter().map(|(from, _)| from.as_str()).collect(),
        Statement::Maintain {
            kind: MaintainKind::ReindexRelation | MaintainKind::ClusterRelation,
            target: Some(t),
            ..
        } => one(t),
        Statement::CommentOn { kind, name, .. } => match kind.as_str() {
            "table" | "view" | "index" | "sequence" | "materialized view" => one(name),
            "column" => name.rsplit_once('.').map(|(t, _)| t).into_iter().collect(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

impl Engine {
    /// The schema `key` is in, when that schema does not exist (a MySQL
    /// qualifier names a database, and MySQL words that differently).
    fn missing_schema_of<'k>(&self, key: &'k str) -> Option<&'k str> {
        let schema = schema_of(key);
        let there = self.sess().speaks_mysql
            || spg_storage::is_builtin_schema(schema)
            || self.active_catalog().schema_exists(schema);
        (!there).then_some(schema)
    }

    /// A utility statement naming a relation in a schema that does not
    /// exist fails on the schema, before it takes a lock or does any work.
    pub(crate) fn check_target_schemas(&self, stmt: &Statement) -> Result<(), EngineError> {
        match utility_targets(stmt)
            .into_iter()
            .find_map(|k| self.missing_schema_of(k))
        {
            Some(schema) => Err(crate::schema_acl::schema_missing(schema)),
            None => Ok(()),
        }
    }

    /// `DROP <kind> key` found nothing: an error, or under IF EXISTS the
    /// same words as a NOTICE.
    pub(crate) fn drop_target_missing(
        &mut self,
        kind: &str,
        key: &str,
        if_exists: bool,
    ) -> Result<(), EngineError> {
        let msg = match self.missing_schema_of(key) {
            Some(schema) => format!("schema \"{schema}\" does not exist"),
            None => format!("{kind} \"{}\" does not exist", bare_of(key)),
        };
        if if_exists {
            self.notice(format!("{msg}, skipping"));
            return Ok(());
        }
        Err(EngineError::Unsupported(msg))
    }

    /// `DROP {TRIGGER | RULE | POLICY} name ON table` found nothing: the
    /// table's schema, the table, then the object is what is missing. An
    /// error spells a trigger's and a policy's table `table`; every skip,
    /// and a rule's error, spells it `relation`.
    pub(crate) fn dependent_missing(
        &mut self,
        kind: &str,
        name: &str,
        table: &str,
        if_exists: bool,
    ) -> Result<crate::QueryResult, EngineError> {
        let cat = self.active_catalog();
        let table_there = cat.get(table).is_some() || cat.has_view(table);
        let msg = match self.missing_schema_of(table) {
            Some(schema) => format!("schema \"{schema}\" does not exist"),
            None if !table_there => format!(
                "relation \"{}\" does not exist",
                spg_sql::namespace::display_key(table)
            ),
            // the skip names the table as written, the error by its name
            None if if_exists => format!(
                "{kind} \"{name}\" for relation \"{}\" does not exist",
                spg_sql::namespace::display_key(table)
            ),
            None => {
                let on = if kind == "rule" { "relation" } else { "table" };
                format!(
                    "{kind} \"{name}\" for {on} \"{}\" does not exist",
                    bare_of(table)
                )
            }
        };
        if !if_exists {
            return Err(EngineError::Unsupported(msg));
        }
        self.notice(format!("{msg}, skipping"));
        Ok(crate::QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        })
    }

    /// The key of the table or view a trigger's `ON name` reaches.
    pub(crate) fn trigger_target(&self, name: &str) -> Result<String, EngineError> {
        let cat = self.active_catalog();
        if let Some(t) = cat.get(name) {
            return Ok(t.schema().name.clone());
        }
        if cat.has_view(name) {
            return Ok(cat.view_key(name));
        }
        Err(EngineError::Storage(
            spg_storage::StorageError::TableNotFound { name: name.into() },
        ))
    }

    /// A failed statement's error, its relation named as written (a
    /// MySQL qualifier is a database, and MySQL words that itself).
    #[must_use]
    pub fn as_written(&self, e: EngineError, sql: &str) -> EngineError {
        if self.sess().speaks_mysql {
            return e;
        }
        as_written(e, sql)
    }

    /// Every name is a type (a domain, with `domain`), builtin or made.
    pub(crate) fn check_types_exist(
        &self,
        names: &[String],
        domain: bool,
    ) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        for name in names {
            let builtin = !domain
                && crate::conversions::regtype_name_to_oid(&name.to_ascii_lowercase()).is_some();
            if !builtin && cat.user_type_key(name).is_none() {
                return Err(EngineError::Unsupported(format!(
                    "type \"{}\" does not exist",
                    spg_sql::namespace::display_key(name)
                )));
            }
        }
        Ok(())
    }

    /// `DROP {TYPE | DOMAIN} key` found nothing: its schema, or the type
    /// as written; under IF EXISTS the same words as a NOTICE.
    pub(crate) fn type_target_missing(
        &mut self,
        key: &str,
        if_exists: bool,
    ) -> Result<(), EngineError> {
        let msg = match self.missing_schema_of(key) {
            Some(schema) => format!("schema \"{schema}\" does not exist"),
            None => format!(
                "type \"{}\" does not exist",
                spg_sql::namespace::display_key(key)
            ),
        };
        if if_exists {
            self.notice(format!("{msg}, skipping"));
            return Ok(());
        }
        Err(EngineError::Unsupported(msg))
    }

    /// `ALTER … IF EXISTS key` found nothing: PostgreSQL skips it naming
    /// the relation bare, even when its schema is what is missing.
    pub(crate) fn alter_target_missing(&mut self, key: &str) -> crate::QueryResult {
        self.notice(format!(
            "relation \"{}\" does not exist, skipping",
            bare_of(key)
        ));
        crate::QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        }
    }
}

/// `relation "t" does not exist` for a name the statement wrote as
/// `q.t` or `'q.t'`: PostgreSQL echoes it as written, and a relation in
/// `public` is keyed by its bare name, so only the text still has the
/// qualifier.
fn as_written(e: EngineError, sql: &str) -> EngineError {
    use spg_sql::lexer::Token;
    if let EngineError::At { token, inner } = e {
        let inner = alloc::boxed::Box::new(as_written(*inner, sql));
        return EngineError::At { token, inner };
    }
    let (_, msg) = crate::sqlstate::error_to_wire(&e);
    // after any `layer: ` prefix
    let at = msg
        .find("relation \"")
        .filter(|&i| i == 0 || msg[..i].ends_with(": "));
    let Some(bare) = at
        .and_then(|i| msg[i..].strip_prefix("relation \""))
        .and_then(|r| r.strip_suffix("\" does not exist"))
        .filter(|b| !b.contains('.') && !b.contains('"'))
    else {
        return e;
    };
    let Ok(tokens) = spg_sql::lexer::tokenize(sql) else {
        return e;
    };
    let names = |t: &Token| matches!(t, Token::Ident(s) | Token::QuotedIdent(s) if s == bare);
    let qualifier = tokens.windows(3).find_map(|w| match (&w[0], &w[1]) {
        (Token::Ident(q) | Token::QuotedIdent(q), Token::Dot) if names(&w[2]) => Some(q.clone()),
        _ => None,
    });
    let qualifier = qualifier.or_else(|| {
        tokens.iter().find_map(|t| match t {
            Token::String(s) => s
                .rsplit_once('.')
                .filter(|(_, n)| n.eq_ignore_ascii_case(bare))
                .map(|(q, _)| q.to_ascii_lowercase()),
            _ => None,
        })
    });
    match qualifier {
        Some(q) => EngineError::Unsupported(format!("relation \"{q}.{bare}\" does not exist")),
        None => e,
    }
}
