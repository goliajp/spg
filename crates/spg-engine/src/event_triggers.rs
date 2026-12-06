//! Event triggers: made by `CREATE EVENT TRIGGER`, listed in
//! `pg_event_trigger`, and fired around the DDL a session runs, as
//! PostgreSQL 18.6 fires them: `ddl_command_start` before the command,
//! `table_rewrite` before a command that rewrites a table, `sql_drop` and
//! `ddl_command_end` after it. A function that fails fails the command.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    AlterEventTriggerStatement, CreateEventTriggerStatement, DropEventTriggerStatement,
    EventTriggerChange,
};
use spg_storage::EventTriggerDef;

use crate::{Engine, EngineError, QueryResult};

mod catalog;
mod commands;
mod context;
mod dropped;
mod fire;
mod links;
mod objects;
mod rewrite;
mod tables;
#[cfg(test)]
mod tests;

pub(crate) use catalog::pg_event_trigger_rows;
pub(crate) use context::{WatchedCommand, asked_in, asks, columns, value};

const EVENTS: [&str; 5] = [
    "ddl_command_start",
    "ddl_command_end",
    "sql_drop",
    "table_rewrite",
    "login",
];

fn raised(sqlstate: &'static str, message: String) -> EngineError {
    EngineError::Raised {
        sqlstate: Cow::Borrowed(sqlstate),
        message,
    }
}

fn missing(name: &str) -> EngineError {
    raised(
        "42704",
        alloc::format!("event trigger \"{name}\" does not exist"),
    )
}

fn done(changed: bool) -> QueryResult {
    QueryResult::CommandOk {
        affected: 0,
        modified_catalog: changed,
    }
}

/// The objects whose commands PostgreSQL fires no event trigger for:
/// shared ones and event triggers themselves.
fn unsupported_tag(tag: &str) -> bool {
    [
        "DATABASE",
        "ROLE",
        "USER",
        "GROUP",
        "TABLESPACE",
        "EVENT TRIGGER",
    ]
    .iter()
    .any(|o| tag.ends_with(o))
        || tag.starts_with("GRANT ROLE")
        || tag.starts_with("REVOKE ROLE")
        || matches!(tag, "ALTER SYSTEM" | "REASSIGN OWNED")
}

/// Whether a command tag is one an event trigger can fire for.
fn ddl_tag(tag: &str) -> bool {
    let kinds = [
        "CREATE ",
        "ALTER ",
        "DROP ",
        "COMMENT",
        "GRANT",
        "REVOKE",
        "REFRESH MATERIALIZED VIEW",
        "SECURITY LABEL",
        "IMPORT FOREIGN SCHEMA",
        "SELECT INTO",
        "REINDEX",
    ];
    kinds.iter().any(|k| tag.starts_with(k)) && !unsupported_tag(tag)
}

impl Engine {
    pub(crate) fn exec_create_event_trigger(
        &mut self,
        s: CreateEventTriggerStatement,
    ) -> Result<QueryResult, EngineError> {
        if !self.is_superuser() {
            return Err(raised(
                "42501",
                alloc::format!(
                    "permission denied to create event trigger \"{}\"\nHINT:  Must be superuser to create an event trigger.",
                    s.name
                ),
            ));
        }
        if self.active_catalog().event_trigger(&s.name).is_some() {
            return Err(raised(
                "42710",
                alloc::format!("event trigger \"{}\" already exists", s.name),
            ));
        }
        let event = s.event.to_ascii_lowercase();
        if !EVENTS.contains(&event.as_str()) {
            return Err(raised(
                "42601",
                alloc::format!("unrecognized event name \"{}\"", s.event),
            ));
        }
        for tag in &s.tags {
            let rewrites = matches!(
                tag.as_str(),
                "ALTER TABLE" | "ALTER TYPE" | "ALTER MATERIALIZED VIEW"
            );
            let never = s.event == "table_rewrite" && ddl_tag(tag) && !rewrites;
            if unsupported_tag(tag) || never {
                return Err(raised(
                    "0A000",
                    alloc::format!("event triggers are not supported for {tag}"),
                ));
            }
            if !ddl_tag(tag) {
                return Err(raised(
                    "42601",
                    alloc::format!(
                        "filter value \"{tag}\" not recognized for filter variable \"tag\""
                    ),
                ));
            }
        }
        let shown = spg_sql::namespace::display_key(&s.function);
        let Some(fkey) = self.routine_key(&s.function, Some(&[]))? else {
            return Err(raised(
                "42883",
                alloc::format!("function {shown}() does not exist"),
            ));
        };
        let returns = self
            .active_catalog()
            .function_by_key(&fkey)
            .map(|f| f.returns.trim().to_ascii_lowercase());
        if returns.as_deref() != Some("event_trigger") {
            return Err(raised(
                "42P17",
                alloc::format!("function {shown} must return type event_trigger"),
            ));
        }
        let def = EventTriggerDef {
            event,
            function: fkey,
            enabled: b'O',
            tags: s.tags,
            owner: String::from(self.current_role()),
        };
        self.active_catalog_mut().add_event_trigger(&s.name, def);
        Ok(done(true))
    }

    pub(crate) fn exec_alter_event_trigger(
        &mut self,
        s: AlterEventTriggerStatement,
    ) -> Result<QueryResult, EngineError> {
        let Some(def) = self.active_catalog().event_trigger(&s.name).cloned() else {
            return Err(missing(&s.name));
        };
        self.require_owner(Some(&def.owner), || {
            alloc::format!("event trigger {}", s.name)
        })?;
        match s.change {
            EventTriggerChange::Enabled(mode) => {
                let def = EventTriggerDef {
                    enabled: mode,
                    ..def
                };
                self.active_catalog_mut().set_event_trigger(&s.name, def);
            }
            EventTriggerChange::Owner(role) => {
                if !self.role_exists(&role) {
                    return Err(raised(
                        "42704",
                        alloc::format!("role \"{role}\" does not exist"),
                    ));
                }
                let def = EventTriggerDef { owner: role, ..def };
                self.active_catalog_mut().set_event_trigger(&s.name, def);
            }
            EventTriggerChange::Rename(to) => {
                if self.active_catalog().event_trigger(&to).is_some() {
                    return Err(raised(
                        "42710",
                        alloc::format!("event trigger \"{to}\" already exists"),
                    ));
                }
                self.active_catalog_mut().rename_event_trigger(&s.name, &to);
            }
        }
        Ok(done(true))
    }

    pub(crate) fn exec_drop_event_trigger(
        &mut self,
        s: DropEventTriggerStatement,
    ) -> Result<QueryResult, EngineError> {
        let Some(def) = self.active_catalog().event_trigger(&s.name).cloned() else {
            if s.if_exists {
                self.notice(alloc::format!(
                    "event trigger \"{}\" does not exist, skipping",
                    s.name
                ));
                return Ok(done(false));
            }
            return Err(missing(&s.name));
        };
        self.require_owner(Some(&def.owner), || {
            alloc::format!("event trigger {}", s.name)
        })?;
        self.active_catalog_mut().drop_event_trigger(&s.name);
        Ok(done(true))
    }

    /// The event triggers that call the function `fkey`, in name order.
    pub(crate) fn event_triggers_calling(&self, fkey: &str) -> Vec<String> {
        self.active_catalog()
            .event_triggers()
            .filter(|(_, d)| d.function == fkey)
            .map(|(n, _)| String::from(n))
            .collect()
    }
}
