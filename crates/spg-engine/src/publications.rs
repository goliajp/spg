//! Logical-replication publications: `CREATE`, `ALTER` and `DROP
//! PUBLICATION` and `SHOW PUBLICATIONS`. A publication and the tables and
//! schemas it lists live in the catalog; its owner is in
//! `publication_owner`.

mod legacy;
mod objects;
mod options;
mod row_filter;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    AlterPublicationAction, AlterPublicationStatement, CreatePublicationStatement,
    PublicationObject, PublicationScope,
};
use spg_storage::{ColumnSchema, DataType, PublicationDef, Row, Value};

use crate::{Engine, EngineError, QueryResult};

pub(crate) use legacy::read as read_legacy_trailer;

fn raised(sqlstate: &'static str, message: String) -> EngineError {
    EngineError::Raised {
        sqlstate: sqlstate.into(),
        message,
    }
}

fn detailed(inner: EngineError, detail: &str) -> EngineError {
    EngineError::Hinted {
        hint: alloc::format!("DETAIL:  {detail}"),
        inner: Box::new(inner),
    }
}

fn missing(name: &str) -> EngineError {
    raised(
        "42704",
        alloc::format!("publication \"{name}\" does not exist"),
    )
}

fn superuser_only(message: &str) -> EngineError {
    raised("42501", String::from(message))
}

fn changed() -> QueryResult {
    QueryResult::CommandOk {
        affected: 0,
        modified_catalog: true,
    }
}

/// `SHOW PUBLICATIONS`' scope column.
fn scope_text(p: &PublicationDef) -> String {
    let shown = |keys: &mut dyn Iterator<Item = &String>| {
        keys.map(|k| spg_sql::namespace::display_key(k))
            .collect::<Vec<_>>()
            .join(", ")
    };
    if p.all_tables && p.except.is_empty() {
        return String::from("FOR ALL TABLES");
    }
    if p.all_tables {
        return alloc::format!("FOR ALL TABLES EXCEPT {}", shown(&mut p.except.iter()));
    }
    let tables = shown(&mut p.tables.iter().map(|t| &t.table));
    match p.schemas.is_empty() {
        true => alloc::format!("FOR TABLE {tables}"),
        false if p.tables.is_empty() => {
            alloc::format!("FOR TABLES IN SCHEMA {}", p.schemas.join(", "))
        }
        false => alloc::format!(
            "FOR TABLE {tables}, TABLES IN SCHEMA {}",
            p.schemas.join(", ")
        ),
    }
}

impl Engine {
    /// `SHOW PUBLICATIONS`: `(name, scope, table_count)` by name; the count
    /// is NULL for a publication of all tables.
    pub(crate) fn exec_show_publications(&self) -> QueryResult {
        let columns = alloc::vec![
            ColumnSchema::new("name", DataType::Text, false),
            ColumnSchema::new("scope", DataType::Text, false),
            ColumnSchema::new("table_count", DataType::Int, true),
        ];
        let mut pubs: Vec<&PublicationDef> = self.publications().iter().collect();
        pubs.sort_by(|a, b| a.name.cmp(&b.name));
        let rows = pubs
            .into_iter()
            .map(|p| {
                let count = match p.all_tables {
                    true if p.except.is_empty() => Value::Null,
                    true => Value::Int(i32::try_from(p.except.len()).unwrap_or(i32::MAX)),
                    false => Value::Int(i32::try_from(p.tables.len()).unwrap_or(i32::MAX)),
                };
                Row::new(alloc::vec![
                    Value::text(p.name.clone()),
                    Value::text(scope_text(p)),
                    count,
                ])
            })
            .collect();
        QueryResult::Rows { columns, rows }
    }

    pub(crate) fn exec_create_publication(
        &mut self,
        s: CreatePublicationStatement,
    ) -> Result<QueryResult, EngineError> {
        let roles = self.effective_users().effective_roles(self.current_role());
        if !self.is_superuser() && self.database_privs(&roles) & spg_storage::priv_bits::CREATE == 0
        {
            let database = self.session_param("spg.database").unwrap_or("spg");
            return Err(raised(
                "42501",
                alloc::format!("permission denied for database {database}"),
            ));
        }
        let all_tables = !matches!(s.scope, PublicationScope::Objects(_));
        if all_tables && !self.is_superuser() {
            return Err(superuser_only(
                "must be superuser to create FOR ALL TABLES publication",
            ));
        }
        if self.publication(&s.name).is_some() {
            return Err(raised(
                "42710",
                alloc::format!("publication \"{}\" already exists", s.name),
            ));
        }
        let opts = options::Options::read(&s.options)?;
        let mut def = PublicationDef::new(s.name.clone());
        opts.apply(&mut def);
        match &s.scope {
            PublicationScope::AllTables => def.all_tables = true,
            PublicationScope::AllTablesExcept(names) => {
                def.all_tables = true;
                for n in names {
                    let key = self.publication_table_key(n)?;
                    if !def.except.contains(&key) {
                        def.except.push(key);
                    }
                }
            }
            PublicationScope::Objects(objs) => {
                let listed = self.resolve_publication_objects(objs)?;
                if !listed.schemas.is_empty() && !self.is_superuser() {
                    return Err(superuser_only(
                        "must be superuser to create FOR TABLES IN SCHEMA publication",
                    ));
                }
                def.tables = listed.tables;
                def.schemas = listed.schemas;
                self.check_publication_members(&def, &def.tables)?;
            }
        }
        self.active_catalog_mut().create_publication(def);
        self.note_publication_owner(&s.name);
        self.warn_wal_level();
        Ok(QueryResult::CommandOk {
            affected: 1,
            modified_catalog: true,
        })
    }

    /// `ALTER PUBLICATION … ADD | DROP | SET`.
    pub(crate) fn exec_alter_publication(
        &mut self,
        s: AlterPublicationStatement,
    ) -> Result<QueryResult, EngineError> {
        let Some(mut def) = self.publication(&s.name).cloned() else {
            return Err(missing(&s.name));
        };
        self.require_publication_owner(&s.name)?;
        let objs = match &s.action {
            AlterPublicationAction::Options(o) => {
                options::Options::read(o)?.apply(&mut def);
                self.active_catalog_mut().set_publication(def);
                return Ok(changed());
            }
            AlterPublicationAction::Add(objs)
            | AlterPublicationAction::Drop(objs)
            | AlterPublicationAction::Set(objs) => objs,
        };
        let names_schema = objs
            .iter()
            .any(|o| matches!(o, PublicationObject::Schema(_)));
        let names_table = objs
            .iter()
            .any(|o| matches!(o, PublicationObject::Table(_)));
        let dropping = matches!(s.action, AlterPublicationAction::Drop(_));
        if !dropping && names_schema && !self.is_superuser() {
            return Err(superuser_only("must be superuser to add or set schemas"));
        }
        if def.all_tables && (names_table || names_schema) {
            let what = if names_table { "Tables" } else { "Schemas" };
            return Err(detailed(
                raised(
                    "55000",
                    alloc::format!("publication \"{}\" is defined as FOR ALL TABLES", s.name),
                ),
                &alloc::format!(
                    "{what} cannot be added to or dropped from FOR ALL TABLES publications."
                ),
            ));
        }
        if dropping {
            self.drop_publication_objects(&mut def, objs)?;
            self.active_catalog_mut().set_publication(def);
            return Ok(changed());
        }
        let listed = self.resolve_publication_objects(objs)?;
        let added = match &s.action {
            AlterPublicationAction::Set(_) => {
                def.tables = listed.tables.clone();
                def.schemas = listed.schemas;
                listed.tables
            }
            _ => {
                for t in &listed.tables {
                    if def.tables.iter().any(|d| d.table == t.table) {
                        return Err(raised(
                            "42710",
                            alloc::format!(
                                "relation \"{}\" is already member of publication \"{}\"",
                                spg_sql::namespace::relname(&t.table),
                                s.name
                            ),
                        ));
                    }
                }
                for schema in &listed.schemas {
                    if def.schemas.contains(schema) {
                        return Err(raised(
                            "42710",
                            alloc::format!(
                                "schema \"{schema}\" is already member of publication \"{}\"",
                                s.name
                            ),
                        ));
                    }
                }
                def.tables.extend(listed.tables.iter().cloned());
                def.schemas.extend(listed.schemas);
                listed.tables
            }
        };
        self.check_publication_members(&def, &added)?;
        self.active_catalog_mut().set_publication(def);
        Ok(changed())
    }

    fn drop_publication_objects(
        &self,
        def: &mut PublicationDef,
        objs: &[PublicationObject],
    ) -> Result<(), EngineError> {
        let mut dropped: Vec<String> = Vec::new();
        for o in objs {
            match o {
                PublicationObject::Table(t) => {
                    if t.filter.is_some() {
                        return Err(raised(
                            "42601",
                            String::from(
                                "cannot use a WHERE clause when removing a table from a \
                                 publication",
                            ),
                        ));
                    }
                    if t.columns.is_some() {
                        return Err(raised(
                            "42601",
                            String::from(
                                "column list must not be specified in ALTER PUBLICATION ... DROP",
                            ),
                        ));
                    }
                    let key = self.publication_table_key(&t.name)?;
                    if dropped.contains(&key) {
                        continue;
                    }
                    let before = def.tables.len();
                    def.tables.retain(|m| m.table != key);
                    if def.tables.len() == before {
                        return Err(raised(
                            "42704",
                            alloc::format!(
                                "relation \"{}\" is not part of the publication",
                                spg_sql::namespace::relname(&key)
                            ),
                        ));
                    }
                    dropped.push(key);
                }
                PublicationObject::Schema(written) => {
                    let schema = self.publication_schema(written.as_deref())?;
                    let before = def.schemas.len();
                    def.schemas.retain(|s| *s != schema);
                    if def.schemas.len() == before {
                        return Err(raised(
                            "42704",
                            alloc::format!(
                                "tables from schema \"{schema}\" are not part of the publication"
                            ),
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    /// The checks on the tables `added` to `def`: a column list beside a
    /// schema, and the current role owning each.
    fn check_publication_members(
        &self,
        def: &PublicationDef,
        added: &[spg_storage::PublishedTable],
    ) -> Result<(), EngineError> {
        if !def.schemas.is_empty()
            && let Some(t) = def.tables.iter().find(|t| t.columns.is_some())
        {
            let (schema, rel) = spg_sql::namespace::split_key(&t.table);
            let schema = if schema.is_empty() { "public" } else { schema };
            return Err(detailed(
                raised(
                    "22023",
                    alloc::format!(
                        "cannot use column list for relation \"{schema}.{rel}\" in publication \
                         \"{}\"",
                        def.name
                    ),
                ),
                "Column lists cannot be specified in publications containing FOR TABLES IN \
                 SCHEMA elements.",
            ));
        }
        for t in added {
            self.acl_require_owner(&t.table)?;
        }
        Ok(())
    }

    /// PostgreSQL's WARNING when the server does not log what a subscriber
    /// would decode.
    fn warn_wal_level(&mut self) {
        let level = crate::host::server_setting("wal_level").map(|(v, _)| v);
        if level.as_deref() != Some("logical") {
            self.warning(String::from(
                "\"wal_level\" is insufficient to publish logical changes\n\
                 HINT:  Set \"wal_level\" to \"logical\" before creating subscriptions.",
            ));
        }
    }

    /// `DROP PUBLICATION`; a missing one refuses unless `IF EXISTS`.
    pub(crate) fn exec_drop_publication(
        &mut self,
        name: &str,
        if_exists: bool,
    ) -> Result<QueryResult, EngineError> {
        if self.publication(name).is_none() {
            if if_exists {
                self.notice(alloc::format!(
                    "publication \"{name}\" does not exist, skipping"
                ));
                return Ok(QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: false,
                });
            }
            return Err(missing(name));
        }
        self.require_publication_owner(name)?;
        let cat = self.active_catalog_mut();
        cat.clear_object_owner(spg_storage::NonTableKind::Publication, name);
        cat.drop_publication(name);
        Ok(QueryResult::CommandOk {
            affected: 1,
            modified_catalog: true,
        })
    }

    /// 9.2.0 — the catalog key of the relation `name` (as the parser
    /// spells it) refers to in this session: its search path, or the
    /// qualifier written. `None` when there is no such relation. A
    /// publication records its tables by this key.
    #[must_use]
    pub fn table_key(&self, name: &str) -> Option<String> {
        self.active_catalog()
            .get_written(name, name.contains('\0'))
            .map(|t| t.schema().name.clone())
    }

    /// 9.2.0 — the catalog key of the table `sql` writes, when it is an
    /// INSERT, UPDATE or DELETE: parsed in this session's dialect and
    /// resolved as its execution resolves it. The WAL names each write's
    /// table by it for the logical decoder, which could only read the
    /// spelling (and cannot know the writer's search path).
    #[must_use]
    pub fn write_target(&self, sql: &str) -> Option<String> {
        use spg_sql::ast::Statement;
        let stmt = spg_sql::parser::parse_statement_with(sql, self.sql_dialect()).ok()?;
        let (table, qualified) = match &stmt {
            Statement::Insert(s) => (&s.table, s.table_qualified),
            Statement::Update(s) => (&s.table, s.table_qualified),
            Statement::Delete(s) => (&s.table, s.table_qualified),
            _ => return None,
        };
        self.active_catalog()
            .get_written(table, qualified)
            .map(|t| t.schema().name.clone())
    }

    /// Every publication, in the order made.
    #[must_use]
    pub fn publications(&self) -> &[PublicationDef] {
        self.active_catalog().publications()
    }

    #[must_use]
    pub fn publication(&self, name: &str) -> Option<&PublicationDef> {
        self.active_catalog().publication(name)
    }

    /// Whether a write to table `key` is published by `p`.
    #[must_use]
    pub fn publication_covers(&self, p: &PublicationDef, key: &str) -> bool {
        if p.all_tables {
            return !p.except.iter().any(|t| t == key);
        }
        p.tables.iter().any(|t| t.table == key)
            || p.schemas
                .iter()
                .any(|s| spg_sql::namespace::schema_of(key) == s.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_legacy_trailer_reads_into_definitions() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&2u16.to_le_bytes());
        for (name, tag, tables) in [("a", 0u8, &[][..]), ("b", 1, &["t1", "t2"][..])] {
            buf.extend_from_slice(&u16::try_from(name.len()).unwrap().to_le_bytes());
            buf.extend_from_slice(name.as_bytes());
            buf.push(tag);
            if tag != 0 {
                buf.extend_from_slice(&u16::try_from(tables.len()).unwrap().to_le_bytes());
                for t in tables {
                    buf.extend_from_slice(&u16::try_from(t.len()).unwrap().to_le_bytes());
                    buf.extend_from_slice(t.as_bytes());
                }
            }
        }
        let defs = read_legacy_trailer(&buf).unwrap();
        assert!(defs[0].all_tables && defs[0].tables.is_empty());
        let names: Vec<_> = defs[1].tables.iter().map(|t| t.table.as_str()).collect();
        assert_eq!(names, ["t1", "t2"]);
        assert!(read_legacy_trailer(&buf[..buf.len() - 1]).is_err());
        assert_eq!(scope_text(&defs[1]), "FOR TABLE t1, t2");
        assert_eq!(scope_text(&defs[0]), "FOR ALL TABLES");
    }
}
