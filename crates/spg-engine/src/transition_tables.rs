//! A trigger's transition tables, `REFERENCING { OLD | NEW } TABLE AS
//! name`, as PostgreSQL 18.6 has them: the rows its statement removed or
//! changed (OLD) and wrote (NEW), which the trigger's body reads by name.

use alloc::borrow::Cow;
use alloc::string::{String, ToString};

use alloc::vec::Vec;

use spg_sql::ast::{CreateTriggerStatement, Cte, Statement, TriggerEvent, TriggerTiming};
use spg_storage::{ColumnSchema, Row, TriggerDef, Value};

use crate::{CancelToken, Engine, EngineError, triggers};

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
}

fn has_transitions(t: &TriggerDef) -> bool {
    !t.old_table.is_empty() || !t.new_table.is_empty()
}

/// A row trigger the row-write paths leave alone: one with transition
/// tables fires once the statement is done, when they are complete.
pub(crate) fn fires_at_statement_end(t: &TriggerDef) -> bool {
    has_transitions(t)
}

/// `name` as a CTE over `rows`, typed as `columns` are.
fn cte(
    name: &str,
    columns: &[ColumnSchema],
    rows: &[&[Value<'static>]],
) -> Result<Cte, EngineError> {
    let quote = crate::eval::strings::pg_quote_ident;
    let ty = |c: &ColumnSchema| crate::system_catalog::pg_data_type_text(c.ty);
    let cell = |c: &ColumnSchema, v: &Value<'static>| {
        let lit = match v {
            Value::Null => String::from("NULL"),
            v => crate::substitute::value_to_literal_expr_typed(v.clone(), Some(c.ty)).map_or_else(
                |_| alloc::format!("'{}'", crate::eval::value_to_text(v).replace('\'', "''")),
                |e| e.to_string(),
            ),
        };
        alloc::format!("CAST({lit} AS {})", ty(c))
    };
    let body = if rows.is_empty() {
        let cols: Vec<String> = (columns.iter())
            .map(|c| alloc::format!("CAST(NULL AS {}) AS {}", ty(c), quote(&c.name)))
            .collect();
        alloc::format!("SELECT {} WHERE false", cols.join(", "))
    } else {
        let tuples: Vec<String> = (rows.iter())
            .map(|r| {
                let cells: Vec<String> = columns
                    .iter()
                    .zip(r.iter())
                    .map(|(c, v)| cell(c, v))
                    .collect();
                alloc::format!("({})", cells.join(", "))
            })
            .collect();
        let names: Vec<String> = columns.iter().map(|c| quote(&c.name)).collect();
        alloc::format!(
            "SELECT * FROM (VALUES {}) AS t({})",
            tuples.join(", "),
            names.join(", ")
        )
    };
    let sql = alloc::format!("WITH {} AS ({body}) SELECT 1", quote(name));
    match spg_sql::parser::parse_statement(&sql) {
        Ok(Statement::Select(mut s)) if !s.ctes.is_empty() => Ok(s.ctes.remove(0)),
        _ => Err(EngineError::Internal(alloc::format!(
            "transition table {name}"
        ))),
    }
}

/// `stmt` with `ctes` ahead of its own, where it can have a WITH.
pub(crate) fn with_ctes(stmt: &mut Statement, ctes: &[Cte]) {
    let own = match stmt {
        Statement::Select(s) => &mut s.ctes,
        Statement::Insert(s) => &mut s.ctes,
        Statement::Update(s) => &mut s.ctes,
        Statement::Delete(s) => &mut s.ctes,
        Statement::Merge(s) => &mut s.ctes,
        _ => return,
    };
    own.splice(0..0, ctes.iter().cloned());
}

impl Engine {
    /// Start collecting the rows a statement on `table` changes, when a
    /// trigger there reads them; whether it did.
    pub(crate) fn begin_transitions(&mut self, table: &str) -> bool {
        // a held COPY's INSERTs are its rows, collected in its own frame
        let Some(key) = self
            .table_key(table)
            .filter(|k| self.sess().copy_hold.as_ref() != Some(k))
        else {
            return false;
        };
        let keeps =
            (self.active_catalog().triggers().iter()).any(|t| t.table == key && has_transitions(t));
        if keeps {
            self.sess_mut().transitions.push(Frame {
                table: key,
                ..Frame::default()
            });
        }
        keeps
    }

    pub(crate) fn end_transitions(&mut self) -> Option<Frame> {
        self.sess_mut().transitions.pop()
    }

    /// The frame the rows `table` is changing go to, if it is collecting.
    fn frame_for(&mut self, table: &str) -> Option<&mut Frame> {
        let key = self.table_key(table)?;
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
        let Some(t) = self.active_catalog().get(table) else {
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
        pairs: impl IntoIterator<Item = (Vec<Value<'static>>, Vec<Value<'static>>)>,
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

    /// The transition tables trigger `name` on `table` reads for `event`,
    /// from the innermost frame collecting `table`.
    pub(crate) fn transition_ctes(
        &self,
        table: &str,
        name: &str,
        event: &str,
    ) -> Result<Vec<Cte>, EngineError> {
        let cat = self.active_catalog();
        let Some(t) = cat.get(table) else {
            return Ok(Vec::new());
        };
        let key = t.schema().name.as_str();
        let Some(def) = (cat.triggers().iter())
            .find(|d| d.table == key && d.name == name && has_transitions(d))
        else {
            return Ok(Vec::new());
        };
        let Some(frame) = self
            .sess()
            .transitions
            .iter()
            .rev()
            .find(|f| f.table == key)
        else {
            return Ok(Vec::new());
        };
        let columns = &t.schema().columns;
        let (old, new): (Vec<&[Value<'static>]>, Vec<&[Value<'static>]>) = match event {
            "INSERT" => (
                Vec::new(),
                frame.inserted.iter().map(Vec::as_slice).collect(),
            ),
            "DELETE" => (
                frame.deleted.iter().map(Vec::as_slice).collect(),
                Vec::new(),
            ),
            _ => frame
                .updated
                .iter()
                .map(|(o, n)| (o.as_slice(), n.as_slice()))
                .unzip(),
        };
        let mut out = Vec::new();
        if !def.old_table.is_empty() {
            out.push(cte(&def.old_table, columns, &old)?);
        }
        if !def.new_table.is_empty() {
            out.push(cte(&def.new_table, columns, &new)?);
        }
        Ok(out)
    }
}

impl Engine {
    /// The statement on `table` is done: its row triggers with transition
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
        let Some(t) = cat.get(table) else {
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
                let Some(f) = self
                    .active_catalog()
                    .functions_named(&def.function)
                    .first()
                    .map(|f| (*f).clone())
                else {
                    continue;
                };
                if !triggers::trigger_when_holds(
                    &def.when_condition,
                    new.as_ref(),
                    old.as_ref(),
                    &columns,
                )? {
                    continue;
                }
                let ctes = self.transition_ctes(table, &def.name, event)?;
                let reader = self.reader_with(table, ctes.clone());
                let sink = triggers::NoticeSink::default();
                let meta = triggers::TgMeta {
                    op: event,
                    name: &def.name,
                    level: "ROW",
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
                    Some(&reader),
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
