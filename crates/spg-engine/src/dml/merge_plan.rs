use alloc::collections::BTreeSet;
use alloc::vec::Vec;

use spg_sql::ast::{MergeAction, MergeMatched, MergeStatement};
use spg_storage::{Row, Value};

use super::keeps_unmatched;
use super::merge_apply::{MergeAct, first_touch};
use super::merge_returning::MergeRetRecord;
use super::merge_values::MergeRows;
use crate::EngineError;
use crate::eval::EvalContext;

pub(super) struct MergePlan<'a, 'engine> {
    rows: MergeRows<'engine>,
    ctx: &'a EvalContext<'engine>,
    acts: Vec<MergeAct>,
    records: Vec<MergeRetRecord>,
    acted: BTreeSet<usize>,
    ever_matched: BTreeSet<usize>,
    want_returning: bool,
    candidates: usize,
}

impl<'a, 'engine> MergePlan<'a, 'engine> {
    pub(super) fn new(
        rows: MergeRows<'engine>,
        ctx: &'a EvalContext<'engine>,
        want_returning: bool,
    ) -> Self {
        Self {
            rows,
            ctx,
            acts: Vec::new(),
            records: Vec::new(),
            acted: BTreeSet::new(),
            ever_matched: BTreeSet::new(),
            want_returning,
            candidates: 0,
        }
    }

    pub(super) fn finish(self) -> (Vec<MergeAct>, Vec<MergeRetRecord>, usize) {
        (self.acts, self.records, self.candidates)
    }

    fn record(&mut self, rec: MergeRetRecord) -> Option<usize> {
        self.want_returning.then(|| {
            self.records.push(rec);
            self.records.len() - 1
        })
    }

    pub(super) fn by_source_rows(
        &mut self,
        stmt: &MergeStatement,
        target_rows: &[(usize, Row<'static>)],
        source_rows: &[Row<'static>],
    ) -> Result<(), EngineError> {
        let keeps_source = keeps_unmatched(stmt, MergeMatched::NotMatched);
        for (src_idx, src_row) in source_rows.iter().enumerate() {
            if src_idx.is_multiple_of(256) {
                self.rows.cancel.check()?;
            }
            let mut matches = Vec::new();
            for (t_idx, target) in target_rows.iter().enumerate() {
                let row = joined_row(&target.1, src_row);
                let cond = self.rows.value(&stmt.on, &row, self.ctx)?;
                if crate::eval::predicate_is_true(&cond, "JOIN/ON", self.ctx.mysql_dialect)? {
                    matches.push(t_idx);
                }
            }
            if matches.is_empty() {
                self.candidates += usize::from(keeps_source);
                self.apply_unmatched(stmt, src_row)?;
                continue;
            }
            self.candidates += matches.len();
            for t_idx in matches {
                self.ever_matched.insert(t_idx);
                let target = &target_rows[t_idx];
                let row = joined_row(&target.1, src_row);
                self.apply_matched(stmt, target, src_row, &row)?;
            }
        }
        Ok(())
    }

    fn apply_matched(
        &mut self,
        stmt: &MergeStatement,
        target: &(usize, Row<'static>),
        source: &Row<'static>,
        joined: &Row<'static>,
    ) -> Result<(), EngineError> {
        let (pos, target) = target;
        let pos = *pos;
        let clauses = stmt
            .clauses
            .iter()
            .filter(|c| c.matched == MergeMatched::Matched);
        let Some(clause) = self.rows.first(clauses, joined, self.ctx)? else {
            return Ok(());
        };
        let (action, new) = match &clause.action {
            MergeAction::DoNothing => return Ok(()),
            MergeAction::Delete => {
                first_touch(&mut self.acted, pos)?;
                ("DELETE", None)
            }
            MergeAction::Update { assignments } => {
                first_touch(&mut self.acted, pos)?;
                let values = self
                    .rows
                    .updated(assignments, &target.values, joined, self.ctx)?;
                ("UPDATE", Some(values))
            }
            MergeAction::Insert { .. } => {
                return Err(crate::partition::raised(
                    "42601",
                    alloc::string::String::from("syntax error at or near \"INSERT\""),
                ));
            }
        };
        let ret = self.record(MergeRetRecord {
            action,
            target_final: new.as_ref().unwrap_or(&target.values).clone(),
            old: Some(target.values.clone()),
            new: new.clone(),
            source: source.values.clone(),
            old_pos: Some(pos),
            old_version: None,
            new_version: None,
            table_oid: None,
        });
        self.acts.push(match new {
            Some(new) => MergeAct::Update { pos, new, ret },
            None => MergeAct::Delete { pos, ret },
        });
        Ok(())
    }

    fn apply_unmatched(
        &mut self,
        stmt: &MergeStatement,
        source: &Row<'static>,
    ) -> Result<(), EngineError> {
        let mut values = alloc::vec![Value::Null; self.rows.cols.len()];
        values.extend(source.values.iter().cloned());
        let row = Row::new(values);
        let clauses = stmt
            .clauses
            .iter()
            .filter(|c| c.matched == MergeMatched::NotMatched);
        let Some(clause) = self.rows.first(clauses, &row, self.ctx)? else {
            return Ok(());
        };
        match &clause.action {
            MergeAction::DoNothing => {}
            MergeAction::Insert {
                columns,
                values,
                overriding,
            } => {
                let (written, new_row_values) =
                    self.rows.inserted(columns, values, &row, self.ctx)?;
                let ret = self.record(MergeRetRecord {
                    action: "INSERT",
                    target_final: new_row_values.clone(),
                    old: None,
                    new: Some(new_row_values.clone()),
                    source: source.values.clone(),
                    old_pos: None,
                    old_version: None,
                    new_version: None,
                    table_oid: None,
                });
                self.acts.push(MergeAct::Insert {
                    written,
                    vals: new_row_values,
                    ret,
                    overriding: *overriding,
                });
            }
            MergeAction::Update { .. } | MergeAction::Delete => {
                let action = match clause.action {
                    MergeAction::Update { .. } => "UPDATE",
                    _ => "DELETE",
                };
                return Err(crate::partition::raised(
                    "42601",
                    alloc::format!("syntax error at or near \"{action}\""),
                ));
            }
        }
        Ok(())
    }

    pub(super) fn by_unmatched_target_rows(
        &mut self,
        stmt: &MergeStatement,
        target_rows: &[(usize, Row<'static>)],
        source_alias: &str,
        source_arity: usize,
    ) -> Result<(), EngineError> {
        // v7.39 (round 146, PG17) — WHEN NOT MATCHED BY SOURCE: a second pass over the TARGET rows
        // no source row matched. The source side does not exist for these rows, so a source-alias
        // column reference anywhere in the clause is PG's "invalid reference" error, the eval row
        // NULL-pads the source columns, and the RETURNING record carries a NULL source.
        if stmt
            .clauses
            .iter()
            .any(|c| c.matched == MergeMatched::NotMatchedBySource)
        {
            for c in &stmt.clauses {
                if !matches!(c.matched, MergeMatched::NotMatchedBySource) {
                    continue;
                }
                let mut quals: Vec<&str> = Vec::new();
                let mut all_q = true;
                if let Some(cond) = &c.condition {
                    crate::expr_analysis::collect_column_qualifiers(cond, &mut quals, &mut all_q);
                }
                if let MergeAction::Update { assignments } = &c.action {
                    for (_, e) in assignments {
                        crate::expr_analysis::collect_column_qualifiers(e, &mut quals, &mut all_q);
                    }
                }
                if quals.iter().any(|q| q.eq_ignore_ascii_case(source_alias)) {
                    return Err(EngineError::Unsupported(alloc::format!(
                        "invalid reference to FROM-clause entry for table \"{source_alias}\" \
                         DETAIL: There is an entry for table \"{source_alias}\", but it cannot \
                         be referenced from this part of the query."
                    )));
                }
            }
            let keeps_target = keeps_unmatched(stmt, MergeMatched::NotMatchedBySource);
            for (t_idx, (t_pos, t_row)) in target_rows.iter().enumerate() {
                if self.ever_matched.contains(&t_idx) {
                    continue;
                }
                self.candidates += usize::from(keeps_target);
                // Eval row: target values + NULL-padded source side.
                let mut vals = t_row.values.clone();
                vals.extend((0..source_arity).map(|_| Value::Null));
                let eval_row = Row::new(vals);
                let of_kind =
                    (stmt.clauses.iter()).filter(|c| c.matched == MergeMatched::NotMatchedBySource);
                let Some(clause) = self.rows.first(of_kind, &eval_row, self.ctx)? else {
                    continue;
                };
                let null_source: Vec<Value<'static>> =
                    (0..source_arity).map(|_| Value::Null).collect();
                match &clause.action {
                    MergeAction::DoNothing => {}
                    MergeAction::Delete => {
                        let ret = self.record(MergeRetRecord {
                            action: "DELETE",
                            target_final: t_row.values.clone(),
                            old: Some(t_row.values.clone()),
                            new: None,
                            source: null_source,
                            old_pos: Some(*t_pos),
                            old_version: None,
                            new_version: None,
                            table_oid: None,
                        });
                        self.acts.push(MergeAct::Delete { pos: *t_pos, ret });
                    }
                    MergeAction::Update { assignments } => {
                        let new_values =
                            self.rows
                                .updated(assignments, &t_row.values, &eval_row, self.ctx)?;
                        let ret = self.record(MergeRetRecord {
                            action: "UPDATE",
                            target_final: new_values.clone(),
                            old: Some(t_row.values.clone()),
                            new: Some(new_values.clone()),
                            source: null_source,
                            old_pos: Some(*t_pos),
                            old_version: None,
                            new_version: None,
                            table_oid: None,
                        });
                        self.acts.push(MergeAct::Update {
                            pos: *t_pos,
                            new: new_values,
                            ret,
                        });
                    }
                    // The parser has no INSERT production under BY SOURCE.
                    MergeAction::Insert { .. } => unreachable!(),
                }
            }
        }

        Ok(())
    }
}

fn joined_row(target: &Row<'static>, source: &Row<'static>) -> Row<'static> {
    let mut values = target.values.clone();
    values.extend(source.values.iter().cloned());
    Row::new(values)
}
