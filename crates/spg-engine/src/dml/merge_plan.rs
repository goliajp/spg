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
        let target_arity = self.rows.cols.len();
        let keeps_source = keeps_unmatched(stmt, MergeMatched::NotMatched);
        for (src_idx, src_row) in source_rows.iter().enumerate() {
            if src_idx.is_multiple_of(256) {
                self.rows.cancel.check()?;
            }
            // Find every matched target index (per the ON predicate).
            let mut matched_targets: Vec<usize> = Vec::new();
            for (t_idx, (_, t_row)) in target_rows.iter().enumerate() {
                let mut combined_vals = t_row.values.clone();
                combined_vals.extend(src_row.values.iter().cloned());
                let combined_row = Row::new(combined_vals);
                let cond = self.rows.value(&stmt.on, &combined_row, self.ctx)?;
                if crate::eval::predicate_is_true(&cond, "JOIN/ON", self.ctx.mysql_dialect)? {
                    matched_targets.push(t_idx);
                }
            }
            let is_matched = !matched_targets.is_empty();
            self.candidates += matched_targets.len() + usize::from(!is_matched && keeps_source);
            self.ever_matched.extend(matched_targets.iter().copied());
            // the first WHEN clause of its kind that holds, of the first matched target row
            let row = {
                let mut vals = match matched_targets.first() {
                    Some(&t) => target_rows[t].1.values.clone(),
                    None => alloc::vec![Value::Null; target_arity],
                };
                vals.extend(src_row.values.iter().cloned());
                Row::new(vals)
            };
            let kind = if is_matched {
                MergeMatched::Matched
            } else {
                MergeMatched::NotMatched
            };
            let of_kind = stmt.clauses.iter().filter(|c| c.matched == kind);
            let Some(clause) = self.rows.first(of_kind, &row, self.ctx)? else {
                continue;
            };
            match &clause.action {
                MergeAction::DoNothing => {}
                MergeAction::Delete => {
                    for &t_idx in &matched_targets {
                        let (pos, t_row) = &target_rows[t_idx];
                        first_touch(&mut self.acted, *pos)?;
                        let ret = self.record(MergeRetRecord {
                            action: "DELETE",
                            target_final: t_row.values.clone(),
                            old: Some(t_row.values.clone()),
                            new: None,
                            source: src_row.values.clone(),
                            old_pos: Some(*pos),
                            old_version: None,
                            new_version: None,
                            table_oid: None,
                        });
                        self.acts.push(MergeAct::Delete { pos: *pos, ret });
                    }
                }
                MergeAction::Update { assignments } => {
                    for &t_idx in &matched_targets {
                        let (t_pos, t_row) = &target_rows[t_idx];
                        first_touch(&mut self.acted, *t_pos)?;
                        let mut combined_vals = t_row.values.clone();
                        combined_vals.extend(src_row.values.iter().cloned());
                        let combined_row = Row::new(combined_vals);
                        let new_values = self.rows.updated(
                            assignments,
                            &t_row.values,
                            &combined_row,
                            self.ctx,
                        )?;
                        let ret = self.record(MergeRetRecord {
                            action: "UPDATE",
                            target_final: new_values.clone(),
                            old: Some(t_row.values.clone()),
                            new: Some(new_values.clone()),
                            source: src_row.values.clone(),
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
                }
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
                        source: src_row.values.clone(),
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
                if quals.iter().any(|q| q.eq_ignore_ascii_case(&source_alias)) {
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
