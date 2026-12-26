//! A trigger's transition tables, `REFERENCING { OLD | NEW } TABLE AS
//! name`, as PostgreSQL 18.6 has them: the rows its statement removed or
//! changed (OLD) and wrote (NEW), which the trigger's body reads by name.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    CreateTriggerStatement, Cte, SelectStatement, Statement, TriggerEvent, TriggerTiming,
};
use spg_storage::{Row, TriggerDef, Value};

use crate::dml::statement_names;
use crate::dml::with_scope::{Scoped, rename};
use crate::{CancelToken, Engine, EngineError, triggers};

mod fk_rows;
mod held;
pub(crate) use fk_rows::{FkAfterRows, FkWritten};
pub(crate) use held::HeldRows;

fn refused(sqlstate: &'static str, message: &str) -> EngineError {
    EngineError::Raised {
        sqlstate: Cow::Borrowed(sqlstate),
        message: String::from(message),
    }
}

/// The OLD TABLE and NEW TABLE names `s` declares, each empty when it
/// declares none; PostgreSQL's refusals for what it cannot have.
pub(crate) fn names(s: &CreateTriggerStatement) -> Result<(String, String), EngineError> {
    let (mut old, mut new) = (String::new(), String::new());
    for t in &s.referencing {
        if !t.table {
            return Err(EngineError::Hinted {
                hint: String::from(
                    "HINT:  Use OLD TABLE or NEW TABLE for naming transition tables.",
                ),
                inner: alloc::boxed::Box::new(refused(
                    "0A000",
                    "ROW variable naming in the REFERENCING clause is not supported",
                )),
            });
        }
        if s.timing != TriggerTiming::After {
            return Err(refused(
                "42P17",
                "transition table name can only be specified for an AFTER trigger",
            ));
        }
        if s.events.contains(&TriggerEvent::Truncate) {
            return Err(refused(
                "0A000",
                "TRUNCATE triggers with transition tables are not supported",
            ));
        }
        if s.events.len() > 1 {
            return Err(refused(
                "0A000",
                "transition tables cannot be specified for triggers with more than one event",
            ));
        }
        if !s.update_columns.is_empty() {
            return Err(refused(
                "0A000",
                "transition tables cannot be specified for triggers with column lists",
            ));
        }
        let (slot, side, wrong) = if t.old {
            (&mut old, "OLD", TriggerEvent::Insert)
        } else {
            (&mut new, "NEW", TriggerEvent::Delete)
        };
        if s.events.contains(&wrong) {
            let msg = if t.old {
                "OLD TABLE can only be specified for a DELETE or UPDATE trigger"
            } else {
                "NEW TABLE can only be specified for an INSERT or UPDATE trigger"
            };
            return Err(refused("42P17", msg));
        }
        if !slot.is_empty() {
            return Err(refused(
                "42P17",
                &alloc::format!("{side} TABLE cannot be specified multiple times"),
            ));
        }
        slot.clone_from(&t.name);
    }
    if !old.is_empty() && old == new {
        return Err(refused(
            "42P17",
            "OLD TABLE name and NEW TABLE name cannot be the same",
        ));
    }
    Ok((old, new))
}

/// The rows one statement changed in the table it targets.
#[derive(Debug, Default)]
pub(crate) struct Frame {
    table: String,
    inserted: Vec<Vec<Value<'static>>>,
    /// (old, new)
    updated: Vec<(Vec<Value<'static>>, Vec<Value<'static>>)>,
    deleted: Vec<Vec<Value<'static>>>,
    /// The internal tables its rows are held in while triggers read them.
    held: Vec<String>,
}

fn has_transitions(t: &TriggerDef) -> bool {
    !t.old_table.is_empty() || !t.new_table.is_empty()
}

/// A row trigger with transition tables fires once its statement is done.
pub(crate) fn fires_at_statement_end(t: &TriggerDef) -> bool {
    has_transitions(t)
}

/// `name` as a CTE reading the internal table `held`.
fn cte(name: &str, held: &str) -> Result<Cte, EngineError> {
    let quote = crate::eval::strings::pg_quote_ident;
    let sql = alloc::format!(
        "WITH {} AS (SELECT * FROM {}) SELECT 1",
        quote(name),
        quote(held)
    );
    match spg_sql::parser::parse_statement(&sql) {
        Ok(Statement::Select(mut s)) if !s.ctes.is_empty() => Ok(s.ctes.remove(0)),
        _ => Err(EngineError::Internal(alloc::format!(
            "transition table {name}"
        ))),
    }
}

/// `stmt` with `ctes` ahead of its own, where it can have a WITH.
pub(crate) fn with_ctes(stmt: &mut Statement, ctes: &[Cte]) {
    match stmt {
        Statement::Select(s) => with_ctes_in(s, ctes),
        Statement::Insert(s) => splice(s, ctes, |s| &mut s.ctes),
        Statement::Update(s) => splice(s, ctes, |s| &mut s.ctes),
        Statement::Delete(s) => splice(s, ctes, |s| &mut s.ctes),
        Statement::Merge(s) => splice(s, ctes, |s| &mut s.ctes),
        _ => {}
    }
}

pub(crate) fn with_ctes_in(s: &mut SelectStatement, ctes: &[Cte]) {
    splice(s, ctes, |s| &mut s.ctes);
}

/// Put `ctes` ahead of the list `own` of `stmt`. One whose name the list
/// takes again is read under a name of its own, where `stmt` still means it.
fn splice<S: Scoped>(stmt: &mut S, ctes: &[Cte], own: fn(&mut S) -> &mut Vec<Cte>) {
    let mut given = ctes.to_vec();
    for g in &mut given {
        if own(stmt).iter().any(|c| c.name == g.name) {
            let held = statement_names::given(&g.name);
            rename(stmt, &g.name, &held);
            g.name = held;
        }
    }
    own(stmt).splice(0..0, given);
}

impl Engine {
    /// Start collecting the rows a statement on the table keyed `key`
    /// changes, when a trigger there reads them; whether it did.
    pub(crate) fn begin_transitions(&mut self, key: &str) -> bool {
        // a held COPY's INSERTs are its rows, collected in its own frame
        let keeps = self.sess().copy_hold.as_deref() != Some(key)
            && (self.active_catalog().triggers().iter())
                .any(|t| t.table == key && has_transitions(t));
        if keeps {
            self.sess_mut().transitions.push(Frame {
                table: String::from(key),
                ..Frame::default()
            });
        }
        keeps
    }

    /// The key of the table a statement's writes name `table`: the one the
    /// running statement bound as it started when it is that name, which a
    /// trigger moving the search path since does not change.
    pub(crate) fn trigger_key(&self, table: &str) -> String {
        match &self.sess().fk_written.bound {
            Some((written, key)) if written == table => key.clone(),
            _ => self.table_key(table).unwrap_or_else(|| String::from(table)),
        }
    }

    pub(crate) fn end_transitions(&mut self) -> Option<Frame> {
        let frame = self.sess_mut().transitions.pop()?;
        for held in &frame.held {
            let _ = self.active_catalog_mut().drop_table(held);
        }
        Some(frame)
    }

    /// The frame the rows `table` is changing go to, if it is collecting.
    fn frame_for(&mut self, table: &str) -> Option<&mut Frame> {
        let key = self.trigger_key(table);
        self.sess_mut()
            .transitions
            .last_mut()
            .filter(|f| f.table == key)
    }

    /// Whether rows written to `table` now are collected.
    pub(crate) fn collects(&mut self, table: &str) -> bool {
        self.frame_for(table).is_some()
    }

    pub(crate) fn note_inserted(
        &mut self,
        table: &str,
        rows: impl IntoIterator<Item = Vec<Value<'static>>>,
    ) {
        if let Some(f) = self.frame_for(table) {
            f.inserted.extend(rows);
        }
    }

    /// An INSERT's rows as written: fresh ones (xmax 0), and the rows ON
    /// CONFLICT updated, beside what they were.
    pub(crate) fn note_written(
        &mut self,
        table: &str,
        rows: &[Vec<Value<'static>>],
        xmax: &[i64],
        olds: &[Vec<Value<'static>>],
    ) {
        if !self.collects(table) {
            return;
        }
        let mut fresh = Vec::new();
        let mut changed = Vec::new();
        for ((row, x), old) in rows.iter().zip(xmax).zip(olds) {
            if *x == 0 {
                fresh.push(row.clone());
            } else {
                changed.push((old.clone(), row.clone()));
            }
        }
        self.note_inserted(table, fresh);
        self.note_updated(table, changed);
    }

    /// A MERGE's UPDATE and DELETE actions, about to be written.
    pub(crate) fn note_merge_rows(
        &mut self,
        table: &str,
        updates: &[(usize, Vec<Value<'static>>)],
        deletes: &[usize],
    ) {
        if !self.collects(table) {
            return;
        }
        let key = self.trigger_key(table);
        let Some(t) = self.active_catalog().get_by_key(&key) else {
            return;
        };
        let old = |pos: usize| t.rows()[pos].values.clone();
        let pairs: Vec<_> = updates
            .iter()
            .map(|(pos, new)| (old(*pos), new.clone()))
            .collect();
        let gone: Vec<_> = deletes.iter().map(|&pos| old(pos)).collect();
        self.note_updated(table, pairs);
        self.note_deleted(table, gone);
    }

    pub(crate) fn note_updated(
        &mut self,
        table: &str,
        pairs: Vec<(Vec<Value<'static>>, Vec<Value<'static>>)>,
    ) {
        if let Some(f) = self.frame_for(table) {
            f.updated.extend(pairs);
        }
    }

    pub(crate) fn note_deleted(
        &mut self,
        table: &str,
        rows: impl IntoIterator<Item = Vec<Value<'static>>>,
    ) {
        if let Some(f) = self.frame_for(table) {
            f.deleted.extend(rows);
        }
    }

    /// The tables trigger `name` on the table keyed `key` reads for
    /// `event`, from its innermost frame.
    pub(crate) fn transition_ctes(
        &mut self,
        key: &str,
        name: &str,
        event: &str,
    ) -> Result<Vec<Cte>, EngineError> {
        let cat = self.active_catalog();
        let Some(def) = (cat.triggers().iter())
            .find(|d| d.table == key && d.name == name && has_transitions(d))
            .cloned()
        else {
            return Ok(Vec::new());
        };
        let Some(at) = (self.sess().transitions.iter()).rposition(|f| f.table == key) else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for (named, old) in [(&def.old_table, true), (&def.new_table, false)] {
            if !named.is_empty() {
                out.push(cte(named, &self.hold(key, at, event, old)?)?);
            }
        }
        Ok(out)
    }
}

impl Engine {
    /// The statement on the table keyed `table` is done: its row triggers with transition
    /// tables, row by row, then its AFTER statement triggers for `events`;
    /// the frame `collecting` began goes either way.
    pub(crate) fn finish_transitions(
        &mut self,
        table: &str,
        events: &[&str],
        collecting: bool,
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        let done = (|| {
            if collecting {
                self.fire_transition_rows(table, cancel)?;
            }
            self.fire_statement_triggers(table, events, "AFTER", cancel)
        })();
        if collecting {
            self.end_transitions();
        }
        done
    }

    /// The AFTER row triggers on `table` that read transition tables, each
    /// row the statement changed in turn, every trigger for it in name order.
    fn fire_transition_rows(
        &mut self,
        table: &str,
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let Some(t) = cat.get_by_key(table) else {
            return Ok(());
        };
        let (key, columns) = (t.schema().name.clone(), t.schema().columns.clone());
        let mut defs: Vec<TriggerDef> = (cat.triggers().iter())
            .filter(|d| {
                d.table == key && has_transitions(d) && d.for_each.eq_ignore_ascii_case("row")
            })
            .filter(|d| self.fires_now(d.enabled))
            .cloned()
            .collect();
        if defs.is_empty() {
            return Ok(());
        }
        defs.sort_by(|a, b| a.name.cmp(&b.name));
        let Some(frame) = self.sess().transitions.last().filter(|f| f.table == key) else {
            return Ok(());
        };
        let row = |v: &Vec<Value<'static>>| Some(Row::new(v.clone()));
        let events: Vec<(&str, Option<Row<'static>>, Option<Row<'static>>)> =
            (frame.inserted.iter())
                .map(|n| ("INSERT", row(n), None))
                .chain(
                    frame
                        .updated
                        .iter()
                        .map(|(o, n)| ("UPDATE", row(n), row(o))),
                )
                .chain(frame.deleted.iter().map(|o| ("DELETE", None, row(o))))
                .collect();
        let cfg = self
            .sess()
            .session_params
            .get("default_text_search_config")
            .cloned();
        for (event, new, old) in events {
            for def in defs.iter().filter(|d| d.events.iter().any(|e| e == event)) {
                let f = crate::mysql_triggers::routine_of(self.active_catalog(), def);
                if !self.when_holds(&def.when_condition, new.as_ref(), old.as_ref(), &columns)? {
                    continue;
                }
                let ctes = self.transition_ctes(table, &def.name, event)?;
                let reader = self.reader_with(table, ctes.clone()).caught_up();
                let types = self.parse_types();
                let sink = triggers::NoticeSink::default();
                let meta = triggers::TgMeta {
                    op: event,
                    name: &def.name,
                    level: "ROW",
                    depth: self.firing_depth(),
                };
                let fired = triggers::fire_row_trigger_reading(
                    &f,
                    (new.clone(), old.as_ref()),
                    table,
                    &columns,
                    &[],
                    cfg.as_deref(),
                    true,
                    &meta,
                    Some(&sink),
                    (Some(&reader), &types),
                );
                self.queue_raised(sink.into_inner());
                let (_, mut deferred) = fired.map_err(triggers::trigger_error_to_engine)?;
                for d in &mut deferred {
                    with_ctes(&mut d.stmt, &ctes);
                }
                self.execute_deferred_trigger_stmts(deferred, cancel)?;
            }
        }
        Ok(())
    }
}
