//! Event triggers: made by `CREATE EVENT TRIGGER`, listed in
//! `pg_event_trigger`, and fired around the DDL a session runs, as
//! PostgreSQL 18.6 fires them: `ddl_command_start` before the command,
//! `table_rewrite` before a command that rewrites a table, `sql_drop` and
//! `ddl_command_end` after it. A function that fails fails the command.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    AlterEventTriggerStatement, AlterTableTarget, CreateEventTriggerStatement,
    DropEventTriggerStatement, EventTriggerChange, Statement,
};
use spg_storage::EventTriggerDef;

use crate::{CancelToken, Engine, EngineError, QueryResult};

mod catalog;
pub(crate) use catalog::pg_event_trigger_rows;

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
        || tag == "ALTER SYSTEM"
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
    ];
    kinds.iter().any(|k| tag.starts_with(k)) && !unsupported_tag(tag)
}

/// Whether the statement rewrites a table, as `table_rewrite` fires for.
fn rewrites_a_table(stmt: &Statement) -> bool {
    matches!(stmt, Statement::AlterTable(a)
        if a.targets.iter().any(|t| matches!(t, AlterTableTarget::AlterColumnType { .. })))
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
            if unsupported_tag(tag) {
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
            .map(|(n, _)| n.clone())
            .collect()
    }

    /// Run `stmt`, firing the event triggers its command tag reaches.
    pub(crate) fn dispatch_with_event_triggers(
        &mut self,
        stmt: Statement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let tag = self
            .active_catalog()
            .has_event_triggers()
            .then(|| stmt.read_only_violation_tag())
            .flatten()
            .filter(|t| ddl_tag(t));
        let Some(tag) = tag else {
            return self.dispatch_stmt_inner(stmt, cancel);
        };
        let rewrite = rewrites_a_table(&stmt);
        self.fire_event_triggers("ddl_command_start", tag)?;
        if rewrite {
            self.fire_event_triggers("table_rewrite", tag)?;
        }
        let result = self.dispatch_stmt_inner(stmt, cancel)?;
        if tag.starts_with("DROP ") {
            self.fire_event_triggers("sql_drop", tag)?;
        }
        self.fire_event_triggers("ddl_command_end", tag)?;
        Ok(result)
    }

    /// Call each enabled event trigger on `event` that `tag` passes, in
    /// name order, with `tg_event` and `tg_tag` set.
    fn fire_event_triggers(&mut self, event: &str, tag: &str) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let due: Vec<String> = cat
            .event_triggers()
            .filter(|(_, d)| d.event == event && matches!(d.enabled, b'O' | b'A'))
            .filter(|(_, d)| d.tags.is_empty() || d.tags.iter().any(|t| t == tag))
            .map(|(_, d)| d.function.clone())
            .collect();
        for fkey in due {
            // a function an event trigger calls cannot be dropped without it
            let f = self
                .active_catalog()
                .function_by_key(&fkey)
                .cloned()
                .expect("held");
            let vars = [("tg_event", event), ("tg_tag", tag)];
            let block = crate::plpgsql::with_variables(&f, &vars)?;
            let label = crate::plpgsql::routine_label(&f);
            self.exec_do_block(block, &label)?;
        }
        Ok(())
    }
}
