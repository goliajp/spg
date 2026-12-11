//! `FOR EACH STATEMENT` triggers: once per statement on the table it names,
//! whether or not it reaches a row, BEFORE ones ahead of every row trigger
//! and AFTER ones behind them, as PostgreSQL fires them. NEW and OLD are
//! NULL in them and what they return is ignored.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{MergeAction, OnConflictAction, Statement};

use crate::{CancelToken, Engine, EngineError, triggers};

mod fk_written;

/// The table a statement fires statement triggers on, and the events, in
/// the order its BEFORE triggers fire (its AFTER ones fire in reverse).
pub(crate) fn fired_by(stmt: &Statement) -> Option<(&str, Vec<&'static str>)> {
    Some(match stmt {
        Statement::Insert(s) => {
            let mut events = alloc::vec!["INSERT"];
            if let Some(c) = &s.on_conflict
                && matches!(c.action, OnConflictAction::Update { .. })
            {
                events.push("UPDATE");
            }
            (s.table.as_str(), events)
        }
        Statement::Update(s) => (s.table.as_str(), alloc::vec!["UPDATE"]),
        Statement::Delete(s) => (s.table.as_str(), alloc::vec!["DELETE"]),
        Statement::Merge(s) => {
            let has = |f: fn(&MergeAction) -> bool| s.clauses.iter().any(|c| f(&c.action));
            let events = [
                ("INSERT", has(|a| matches!(a, MergeAction::Insert { .. }))),
                ("UPDATE", has(|a| matches!(a, MergeAction::Update { .. }))),
                ("DELETE", has(|a| matches!(a, MergeAction::Delete))),
            ];
            let events = events
                .iter()
                .filter(|(_, on)| *on)
                .map(|(e, _)| *e)
                .collect();
            (s.target.as_str(), events)
        }
        _ => return None,
    })
}

impl Engine {
    /// The statement triggers on `table` for `event` at `timing`, in name
    /// order, with their functions.
    fn statement_triggers(
        &self,
        table: &str,
        event: &str,
        timing: &str,
    ) -> Vec<(spg_storage::FunctionDef, String, String)> {
        let cat = self.active_catalog();
        let Some(key) = cat.get(table).map(|t| t.schema().name.clone()) else {
            return Vec::new();
        };
        let mut found: Vec<&spg_storage::TriggerDef> = cat
            .triggers()
            .iter()
            .filter(|t| {
                self.fires_now(t.enabled)
                    && t.table == key
                    && t.timing.eq_ignore_ascii_case(timing)
                    && t.for_each.eq_ignore_ascii_case("statement")
                    && t.events.iter().any(|e| e.eq_ignore_ascii_case(event))
            })
            .collect();
        found.sort_by(|a, b| a.name.cmp(&b.name));
        found
            .into_iter()
            .filter_map(|t| {
                let f = cat
                    .functions_named(&t.function)
                    .first()
                    .map(|f| (*f).clone())?;
                Some((f, t.when_condition.clone(), t.name.clone()))
            })
            .collect()
    }

    /// Fire `table`'s statement triggers for `events` at `timing`, and run
    /// what their bodies queued.
    pub(crate) fn fire_statement_triggers(
        &mut self,
        table: &str,
        events: &[&str],
        timing: &str,
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        if self.active_catalog().triggers().is_empty() {
            return Ok(());
        }
        let Some((key, columns)) = self
            .active_catalog()
            .get(table)
            .map(|t| (t.schema().name.clone(), t.schema().columns.clone()))
        else {
            return Ok(());
        };
        // a COPY's rows are one INSERT to these triggers, fired around it
        let held = self.sess().copy_hold.as_deref() == Some(key.as_str());
        let cfg = self
            .sess()
            .session_params
            .get("default_text_search_config")
            .cloned();
        for event in events.iter().filter(|e| !(held && **e == "INSERT")) {
            let list = self.statement_triggers(table, event, timing);
            // before the statement's first write or after its last: what PG shows
            let reader = self.reader_for(table, list.iter().map(|(f, ..)| f));
            let reader = reader.map(crate::trigger_reads::TriggerReader::caught_up);
            let types = self.parse_types();
            for (function, when, name) in &list {
                if !self.when_holds(when, None, None, &columns)? {
                    continue;
                }
                let after = timing.eq_ignore_ascii_case("AFTER");
                let ctes = if after {
                    self.transition_ctes(table, name, event)?
                } else {
                    Vec::new()
                };
                let own =
                    (!ctes.is_empty()).then(|| self.reader_with(table, ctes.clone()).caught_up());
                let sink = triggers::NoticeSink::default();
                let meta = triggers::TgMeta {
                    op: event,
                    name,
                    level: "STATEMENT",
                    depth: self.firing_depth(),
                };
                let fired = triggers::fire_row_trigger_reading(
                    function,
                    (None, None),
                    table,
                    &columns,
                    &[],
                    cfg.as_deref(),
                    after,
                    &meta,
                    Some(&sink),
                    (own.as_ref().or(reader.as_ref()), &types),
                );
                self.queue_raised(sink.into_inner());
                let (_, mut deferred) = fired.map_err(triggers::trigger_error_to_engine)?;
                for d in &mut deferred {
                    crate::transition_tables::with_ctes(&mut d.stmt, &ctes);
                }
                self.execute_deferred_trigger_stmts(deferred, cancel)?;
            }
        }
        Ok(())
    }

    /// Run a statement between its table's BEFORE and AFTER statement
    /// triggers: `fires` is what [`fired_by`] said of it.
    pub(crate) fn with_statement_triggers(
        &mut self,
        fires: Option<(String, Vec<&'static str>)>,
        cancel: CancelToken<'_>,
        run: impl FnOnce(&mut Self) -> Result<crate::QueryResult, EngineError>,
    ) -> Result<crate::QueryResult, EngineError> {
        let Some((table, mut events)) = fires else {
            return run(self);
        };
        self.fire_statement_triggers(&table, &events, "BEFORE", cancel)?;
        let collecting = self.begin_transitions(&table);
        // a statement a trigger runs inside `run` notes its own children
        let outer = core::mem::take(&mut self.sess_mut().fk_written);
        let r = run(self);
        let mut written = core::mem::replace(&mut self.sess_mut().fk_written, outer);
        let r = r.inspect_err(|_| {
            if collecting {
                self.end_transitions();
            }
        })?;
        let wrote = match &r {
            crate::QueryResult::CommandOk { affected, .. } => *affected > 0,
            crate::QueryResult::Rows { rows, .. } => !rows.is_empty(),
        };
        // the children a foreign key's action writes, once each when any
        // row went: their BEFORE now, their AFTER behind the statement's
        let mut children = if wrote {
            self.written_children(&table, &events)
        } else {
            Vec::new()
        };
        for entry in written.children.iter().cloned() {
            if !children.contains(&entry) {
                children.push(entry);
            }
        }
        for entry in children
            .iter()
            .filter(|e| !written.before_fired.contains(e))
        {
            self.fire_statement_triggers(&entry.0, &[entry.1], "BEFORE", cancel)?;
        }
        events.reverse();
        self.finish_transitions(&table, &events, collecting, cancel)?;
        // the children's AFTER row triggers, then their AFTER statement ones
        let after = core::mem::take(&mut written.row_after);
        self.fire_fk_after_rows(after, cancel)?;
        for (child, event) in &children {
            self.fire_fk_after(child, event, &written, cancel)?;
        }
        Ok(r)
    }

    /// What a statement fires statement triggers on, when any trigger exists.
    pub(crate) fn statement_fires(&self, stmt: &Statement) -> Option<(String, Vec<&'static str>)> {
        if self.active_catalog().triggers().is_empty() {
            return None;
        }
        fired_by(stmt).map(|(table, events)| (String::from(table), events))
    }

    /// TRUNCATE between each listed table's TRUNCATE statement triggers.
    pub(crate) fn with_truncate_triggers(
        &mut self,
        tables: &[String],
        cancel: CancelToken<'_>,
        run: impl FnOnce(&mut Self) -> Result<crate::QueryResult, EngineError>,
    ) -> Result<crate::QueryResult, EngineError> {
        for t in tables {
            self.fire_statement_triggers(t, &["TRUNCATE"], "BEFORE", cancel)?;
        }
        let r = run(self)?;
        for t in tables {
            self.fire_statement_triggers(t, &["TRUNCATE"], "AFTER", cancel)?;
        }
        Ok(r)
    }
}
