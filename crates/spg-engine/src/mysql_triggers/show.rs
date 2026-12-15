//! `SHOW CREATE TRIGGER` and `SHOW TRIGGERS`.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, DataType, MysqlTrigger, Row, TriggerDef, Value};

use super::refused;
use crate::{Engine, EngineError};

type Listing = (Vec<ColumnSchema>, Vec<Row<'static>>);

fn text(name: &str) -> ColumnSchema {
    ColumnSchema::new(name, DataType::Text, false)
}

/// MySQL keeps hundredths of a second.
fn created_column() -> ColumnSchema {
    let mut c = ColumnSchema::new("Created", DataType::Timestamp, true);
    c.mysql_fsp = Some(2);
    c
}

fn created(m: &MysqlTrigger) -> Value<'static> {
    Value::Timestamp(m.created - m.created.rem_euclid(10_000))
}

fn quoted(name: &str) -> String {
    alloc::format!("`{}`", name.replace('`', "``"))
}

impl Engine {
    /// `SHOW CREATE TRIGGER name`.
    pub(crate) fn mysql_show_create_trigger(&self, name: &str) -> Result<Listing, EngineError> {
        let t = self.require_mysql_trigger(name)?;
        if !self.lists_trigger(t) {
            return Err(refused(
                "Access denied; you need (at least one of) the TRIGGER privilege(s) \
                 for this operation"
                    .into(),
            ));
        }
        let m = (t.mysql.as_ref()).expect("found among MySQL's");
        let statement = alloc::format!(
            "CREATE DEFINER={} TRIGGER {} {} {} ON {} FOR EACH ROW {}",
            m.definer,
            quoted(&t.name),
            t.timing,
            t.events.join(" "),
            quoted(spg_sql::namespace::bare_of(&t.table)),
            m.body
        );
        let columns = alloc::vec![
            text("Trigger"),
            text("sql_mode"),
            text("SQL Original Statement"),
            text("character_set_client"),
            text("collation_connection"),
            text("Database Collation"),
            created_column(),
        ];
        let row = Row::new(alloc::vec![
            Value::text(t.name.clone()),
            Value::text(m.sql_mode.clone()),
            Value::text(statement),
            Value::text(m.character_set_client.clone()),
            Value::text(m.collation_connection.clone()),
            Value::text(String::from(self.trigger_database_collation(t))),
            created(m),
        ]);
        Ok((columns, alloc::vec![row]))
    }

    /// `SHOW TRIGGERS [FROM db]`: by table, then INSERT, UPDATE, DELETE, then BEFORE, AFTER, then
    /// as they were made.
    pub(crate) fn mysql_shown_triggers(&self, db: Option<&str>) -> Result<Listing, EngineError> {
        let here = self.mysql_schema_name();
        let name = db.unwrap_or(&here);
        if let Some(db) = db {
            if !self.mysql_may_use_database(db) {
                let user = self.session_user();
                return Err(refused(Self::mysql_database_denied(user, db)));
            }
            if db != here && !self.mysql_database_exists(db) {
                return Err(Self::unknown_database(db));
            }
        }
        let cat = self.active_catalog();
        let database = cat.created_databases().contains(name).then_some(name);
        let mut made: Vec<(&TriggerDef, &MysqlTrigger)> = (cat.triggers().iter())
            .filter(|t| spg_sql::namespace::database_of(&t.table) == database)
            .filter(|t| self.lists_trigger(t))
            .filter_map(|t| t.mysql.as_ref().map(|m| (t, m)))
            .collect();
        made.sort_by_key(|(t, _)| {
            let event = ["INSERT", "UPDATE", "DELETE"].map(|e| t.events.iter().any(|x| x == e));
            let table = spg_sql::namespace::bare_of(&t.table);
            (table, event.iter().position(|e| *e), t.timing == "AFTER")
        });
        let rows = (made.into_iter())
            .map(|(t, m)| {
                Row::new(alloc::vec![
                    Value::text(t.name.clone()),
                    Value::text(t.events.join(" ")),
                    Value::text(String::from(spg_sql::namespace::bare_of(&t.table))),
                    Value::text(m.body.clone()),
                    Value::text(t.timing.clone()),
                    created(m),
                    Value::text(m.sql_mode.clone()),
                    Value::text(unquoted(&m.definer)),
                    Value::text(m.character_set_client.clone()),
                    Value::text(m.collation_connection.clone()),
                    Value::text(String::from(self.trigger_database_collation(t))),
                ])
            })
            .collect();
        let columns = alloc::vec![
            text("Trigger"),
            text("Event"),
            text("Table"),
            text("Statement"),
            text("Timing"),
            created_column(),
            text("sql_mode"),
            text("Definer"),
            text("character_set_client"),
            text("collation_connection"),
            text("Database Collation"),
        ];
        Ok((columns, rows))
    }

    fn trigger_database_collation(&self, t: &TriggerDef) -> &str {
        match spg_sql::namespace::database_of(&t.table).filter(|d| !d.is_empty()) {
            Some(db) => self.mysql_database_collation(db),
            None => self.mysql_database_collation(&self.mysql_schema_name()),
        }
    }
}

/// `` `user`@`host` `` as `user@host`.
fn unquoted(definer: &str) -> String {
    let Some((user, host)) = definer.rsplit_once("`@`") else {
        return String::from(definer);
    };
    let user = user.strip_prefix('`').unwrap_or(user).replace("``", "`");
    alloc::format!("{user}@{}", host.strip_suffix('`').unwrap_or(host))
}
