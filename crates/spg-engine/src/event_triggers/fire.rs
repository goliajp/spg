//! Firing event triggers around a command.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{MaintainKind, OwnedAction, Statement, ValidateOnlyKind};

use super::commands::{classes_told, granted_kind};
use super::context::WatchedCommand;
use super::objects::{CLASSES, registered};
use super::{ddl_tag, dropped};
use crate::{CancelToken, Engine, EngineError, QueryResult};

/// The tag a command fires event triggers with; `None` when it fires none.
fn fired_tag(stmt: &Statement) -> Option<&'static str> {
    let tag = match stmt {
        Statement::CreateMaterializedView(m) if m.select_into => "SELECT INTO",
        Statement::CreateMaterializedView(m) if m.as_plain_table => "CREATE TABLE AS",
        Statement::ValidateOnly { kind, .. } => match kind {
            ValidateOnlyKind::ExtensionAvailable => "CREATE EXTENSION",
            ValidateOnlyKind::ExtensionInstalled => "DROP EXTENSION",
            _ => return None,
        },
        Statement::Maintain { kind, .. } => match kind.without_verbose() {
            MaintainKind::ReindexRelation | MaintainKind::ReindexSchema => "REINDEX",
            _ => return None,
        },
        Statement::OwnedBy {
            action: OwnedAction::Drop { .. },
            ..
        } => "DROP OWNED",
        // a shared object's
        Statement::Grant(g) | Statement::Revoke(g) if granted_kind(&g.object).is_none() => {
            return None;
        }
        Statement::CommentOn { kind, .. } if matches!(kind.as_str(), "role" | "database") => {
            return None;
        }
        _ => stmt.read_only_violation_tag()?,
    };
    ddl_tag(tag).then_some(tag)
}

impl Engine {
    /// Run `stmt`, firing the event triggers its command tag reaches.
    pub(crate) fn dispatch_with_event_triggers(
        &mut self,
        stmt: Statement,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        let tag = (self.active_catalog().has_event_triggers())
            .then(|| fired_tag(&stmt))
            .flatten();
        let Some(tag) = tag else {
            return self.dispatch_stmt_inner(stmt, cancel);
        };
        // a command is watched when a trigger that can ask about it is
        // there, whatever tags the trigger names
        let watched = self.active_catalog().event_triggers().any(|(_, d)| {
            matches!(
                d.event.as_str(),
                "ddl_command_end" | "sql_drop" | "table_rewrite"
            ) && self.fires_now(d.enabled)
        });
        if !watched {
            self.fire_event_triggers("ddl_command_start", tag)?;
            return self.dispatch_stmt_inner(stmt, cancel);
        }
        let outer = self.sess().watched_commands.len();
        self.sess_mut()
            .watched_commands
            .push(WatchedCommand::default());
        let result = self.run_watched(stmt, tag, cancel);
        self.sess_mut().watched_commands.truncate(outer);
        result
    }

    fn run_watched(
        &mut self,
        stmt: Statement,
        tag: &'static str,
        cancel: CancelToken<'_>,
    ) -> Result<QueryResult, EngineError> {
        self.fire_event_triggers("ddl_command_start", tag)?;
        // what nothing will ask about is not worked out
        let (ends, drops) = (self.due("ddl_command_end", tag), self.due("sql_drop", tag));
        if let Statement::AlterTable(s) = &stmt
            && self.due("table_rewrite", tag)
        {
            for rewrite in self.tables_rewritten(s) {
                self.watched(|w| w.rewrite = Some(rewrite));
                self.fire_event_triggers("table_rewrite", tag)?;
            }
            self.watched(|w| w.rewrite = None);
        }
        if !ends && !drops {
            return self.dispatch_stmt_inner(stmt, cancel);
        }
        let mut before = self.active_catalog().clone();
        let was = if drops {
            registered(&before, &CLASSES)
        } else {
            registered(&before, &classes_told(&stmt))
        };
        let altered = self.altered_object(&stmt);
        let told = stmt.clone();
        let result = self.dispatch_stmt_inner(stmt, cancel)?;
        if ends {
            let done = self.commands_done(&told, tag, altered, (&before, &was));
            self.watched(|w| w.done = done);
        }
        if drops && dropped::can_drop(&told, tag) {
            let rows = self.dropped_objects(&told, &mut before, &was);
            if !rows.is_empty() {
                self.watched(|w| w.dropped = Some(rows));
                self.fire_event_triggers("sql_drop", tag)?;
                self.watched(|w| w.dropped = None);
            }
        }
        self.fire_event_triggers("ddl_command_end", tag)?;
        Ok(result)
    }

    fn watched(&mut self, change: impl FnOnce(&mut WatchedCommand)) {
        if let Some(w) = self.sess_mut().watched_commands.last_mut() {
            change(w);
        }
    }

    /// The functions of the enabled event triggers on `event` that `tag`
    /// passes, in name order.
    fn due_functions(&self, event: &str, tag: &str) -> Vec<String> {
        (self.active_catalog().event_triggers())
            .filter(|(_, d)| d.event == event && self.fires_now(d.enabled))
            .filter(|(_, d)| d.tags.is_empty() || d.tags.iter().any(|t| t == tag))
            .map(|(_, d)| d.function.clone())
            .collect()
    }

    fn due(&self, event: &str, tag: &str) -> bool {
        !self.due_functions(event, tag).is_empty()
    }

    /// Call each enabled event trigger on `event` that `tag` passes, in
    /// name order, with `tg_event` and `tg_tag` set.
    fn fire_event_triggers(&mut self, event: &str, tag: &str) -> Result<(), EngineError> {
        for fkey in self.due_functions(event, tag) {
            // a function an event trigger calls cannot be dropped without it
            let f = self
                .active_catalog()
                .function_by_key(&fkey)
                .cloned()
                .expect("held");
            let vars = [("tg_event", event), ("tg_tag", tag)];
            let block = crate::plpgsql::with_variables(
                &f,
                &vars,
                crate::fn_body::reading::Path::Session(self),
            )?;
            let label = crate::plpgsql::routine_label(&f);
            let source = crate::triggers::moved_path::Source::Wrapped(f.body.trim_end());
            self.exec_do_block(block, source, (&label, Some(f.older_release)))?;
        }
        Ok(())
    }
}
