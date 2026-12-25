//! A statement's rules run as PostgreSQL 18.6 runs them: each rule command
//! over every affected row as one query, the rows a SELECT among them
//! returns kept for the client ahead of the statement's own result (an
//! empty set when no row was affected), and the count an INSTEAD rule's
//! statement reports taken from the last command of its own kind.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, Statement};
use spg_storage::{ColumnSchema, Row, RuleDef, Value};

use crate::operand_types::constant_calls::keep_stored;
use crate::{CancelToken, Engine, EngineError, QueryResult, triggers};

mod joined;
use joined::joined;

type Images = (Option<Row<'static>>, Option<Row<'static>>);

/// One result a rule's SELECT returns, and the rule commands it ran inside.
#[derive(Debug, Clone)]
pub(crate) struct RuleRows {
    path: Vec<(String, usize)>,
    columns: Vec<ColumnSchema>,
    rows: Vec<Row<'static>>,
}

impl Engine {
    /// Run `rules`' commands over `rows`, their `(NEW, OLD)` images: each
    /// command over the rows its rule's WHERE holds for, a rule-to-rule
    /// cycle caught by the trigger cascade's recursion guard. The count of
    /// the last INSTEAD rule command of the rules' own event.
    pub(crate) fn run_also_rules(
        &mut self,
        rules: &[RuleDef],
        columns: &[ColumnSchema],
        rows: &[Images],
        cancel: CancelToken<'_>,
    ) -> Result<usize, EngineError> {
        // a rule fired by a body's statement answers nobody; one fired by another rule's does
        let depth = self.sess().rule_path.len();
        let top = self.trigger_recursion_depth as usize == depth && self.sess().routine_depth == 0;
        let mut count = 0;
        for rule in rules {
            for (at, text) in rule.commands.iter().enumerate() {
                let mut parsed =
                    spg_sql::parser::parse_stored_statement(text).map_err(EngineError::Parse)?;
                self.refuse_nested_writes_in_rule(&parsed)?;
                keep_names(&mut parsed);
                let mut set: Option<(Vec<ColumnSchema>, Vec<Row<'static>>)> = None;
                let mut n = 0;
                let mut hits = Vec::new();
                for row in rows {
                    let (new, old) = (row.0.as_ref(), row.1.as_ref());
                    if triggers::trigger_when_holds(
                        &rule.when_condition,
                        new,
                        old,
                        columns,
                        Some(self),
                    )? {
                        hits.push(row);
                    }
                }
                let stmts = self.rule_statements(text, &parsed, &hits, columns)?;
                for mut stmt in stmts {
                    // the pre-passes a client's statement gets: `s.a` read as `a` among them
                    self.preprocess_rest(&mut stmt);
                    // no release is recorded with a rule, so every rule's calls run as
                    // stored: one made now holds such a call too once NEW is bound
                    // (`length(new.a)` runs as `length(1)`)
                    each_expr(&mut stmt, &mut |e| {
                        keep_stored(e, self.active_catalog());
                        Ok(())
                    })?;
                    self.sess_mut().rule_path.push((rule.name.clone(), at));
                    let res = self.execute_deferred_one(&rule.name, stmt, cancel);
                    self.sess_mut().rule_path.pop();
                    match res? {
                        QueryResult::Rows { columns, rows } => match &mut set {
                            Some((_, all)) => all.extend(rows),
                            None => set = Some((columns, rows)),
                        },
                        QueryResult::CommandOk { affected, .. } => n += affected,
                    }
                }
                if rule.instead && same_kind(&parsed, &rule.event) {
                    count = n;
                }
                if top && matches!(parsed, Statement::Select(_)) {
                    let (columns, rows) = match set {
                        Some(set) => set,
                        // no row: the columns of the command over NULLs
                        None => {
                            let nulls = Row::new(alloc::vec![Value::Null; columns.len()]);
                            let image = Some(&nulls);
                            let mut stmt = bound(&parsed, image, image, columns)?;
                            self.preprocess_rest(&mut stmt);
                            (self.describe_columns(&stmt), Vec::new())
                        }
                    };
                    self.keep_rule_rows(&rule.name, at, columns, rows);
                }
            }
        }
        Ok(count)
    }

    /// The statements a rule command runs as over `hits`: one for each row,
    /// but an UPDATE or DELETE changes each of its rows once, as one
    /// statement over all of them.
    fn rule_statements(
        &self,
        text: &str,
        parsed: &Statement,
        hits: &[&Images],
        columns: &[ColumnSchema],
    ) -> Result<Vec<Statement>, EngineError> {
        let each = |(new, old): &&Images| bound(parsed, new.as_ref(), old.as_ref(), columns);
        let Some(first) = hits.first() else {
            return Ok(Vec::new());
        };
        if !matches!(parsed, Statement::Update(_) | Statement::Delete(_)) {
            return hits.iter().map(each).collect();
        }
        let once = each(first)?;
        if once == *parsed {
            return Ok(alloc::vec![once]);
        }
        let update = matches!(parsed, Statement::Update(_));
        match joined(text, update, hits, columns) {
            Some(sql) => Ok(alloc::vec![
                spg_sql::parser::parse_stored_statement(&sql).map_err(EngineError::Parse)?
            ]),
            None => hits.iter().map(each).collect(),
        }
    }

    /// One of [`Self::execute_deferred_trigger_stmts`], with its result; past
    /// `MAX_TRIGGER_RECURSION` deep a cycle fails the query.
    pub(crate) fn execute_deferred_one(
        &mut self,
        function: &str,
        stmt: spg_sql::ast::Statement,
        cancel: CancelToken<'_>,
    ) -> Result<crate::QueryResult, EngineError> {
        Self::check_trigger_sql_depth(self.trigger_recursion_depth, function)?;
        self.trigger_recursion_depth += 1;
        let res = self.reading_latest(|e| e.execute_inside(stmt, cancel));
        self.trigger_recursion_depth -= 1;
        res
    }

    pub(crate) fn check_trigger_sql_depth(depth: u32, function: &str) -> Result<(), EngineError> {
        if depth >= crate::MAX_TRIGGER_RECURSION {
            return Err(EngineError::Storage(spg_storage::StorageError::Corrupt(
                alloc::format!(
                    "trigger embedded SQL recursion depth {depth} exceeded (trigger function                      {function:?} would push past the {} cap — check for trigger cycles)",
                    crate::MAX_TRIGGER_RECURSION,
                ),
            )));
        }
        Ok(())
    }

    /// A rule command's rows, one result with those the same command just
    /// returned inside the same commands: a rule fired by another rule's
    /// command answers once for all the rows that command was run for.
    fn keep_rule_rows(
        &mut self,
        rule: &str,
        at: usize,
        columns: Vec<ColumnSchema>,
        rows: Vec<Row<'static>>,
    ) {
        let s = self.sess_mut();
        let mut path = s.rule_path.clone();
        path.push((String::from(rule), at));
        match s.rule_rows.last_mut() {
            Some(last) if last.path == path => last.rows.extend(rows),
            _ => s.rule_rows.push(RuleRows {
                path,
                columns,
                rows,
            }),
        }
    }

    /// What the last statement's rules' SELECTs returned, each a result of its own.
    pub fn take_rule_rows(&mut self) -> Vec<(Vec<ColumnSchema>, Vec<Row<'static>>)> {
        let sets = core::mem::take(&mut self.sess_mut().rule_rows);
        sets.into_iter().map(|r| (r.columns, r.rows)).collect()
    }
}

/// `stmt` with NEW and OLD as the row's values.
fn bound(
    stmt: &Statement,
    new: Option<&Row<'static>>,
    old: Option<&Row<'static>>,
    columns: &[ColumnSchema],
) -> Result<Statement, EngineError> {
    let mut stmt = stmt.clone();
    triggers::substitute_trigger_context_in_statement(
        &mut stmt,
        new,
        old,
        &BTreeMap::new(),
        columns,
    )
    .map_err(EngineError::Eval)?;
    Ok(stmt)
}

/// `f` over each expression of a rule's command, whose subqueries it is
/// not handed apart.
pub(crate) fn each_expr(
    command: &mut Statement,
    f: &mut impl FnMut(&mut Expr) -> Result<(), EngineError>,
) -> Result<(), EngineError> {
    use crate::substitute as s;
    match command {
        Statement::Insert(i) => s::walk_insert_exprs_mut(i, f),
        Statement::Update(u) => s::walk_update_exprs_mut(u, f),
        Statement::Delete(d) => s::walk_delete_exprs_mut(d, f),
        Statement::Select(q) => s::walk_select_exprs_mut(q, f),
        _ => Ok(()),
    }
}

/// A SELECT's bare NEW or OLD column keeps its name once it is a value.
fn keep_names(stmt: &mut Statement) {
    let Statement::Select(s) = stmt else {
        return;
    };
    for item in &mut s.items {
        if let SelectItem::Expr {
            expr: Expr::Column(c),
            alias: alias @ None,
        } = item
            && (c.qualifier.as_deref())
                .is_some_and(|q| q.eq_ignore_ascii_case("new") || q.eq_ignore_ascii_case("old"))
        {
            *alias = Some(c.name.clone());
        }
    }
}

fn same_kind(stmt: &Statement, event: &str) -> bool {
    matches!(
        (stmt, event),
        (Statement::Insert(_), "INSERT")
            | (Statement::Update(_), "UPDATE")
            | (Statement::Delete(_), "DELETE")
    )
}
