//! What a rule's commands name must be there when the rule is made, as
//! PostgreSQL 18.6 reads them then: each relation, each column written,
//! and each column of NEW or OLD. SPG stored the rule and failed only
//! when it fired.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CreateRuleStatement, Expr, Statement};

use spg_storage::Catalog;

use crate::{Engine, EngineError};

impl Engine {
    pub(crate) fn check_rule_body(&self, r: &CreateRuleStatement) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let pseudo: Vec<String> = cat
            .get(&r.table)
            .map(|t| t.schema().columns.iter().map(|c| c.name.clone()).collect())
            .unwrap_or_default();
        for command in &r.commands {
            match command {
                Statement::Insert(i) => {
                    self.require_relation(cat, &i.table, i.table_qualified)?;
                    if let Some(cols) = &i.columns {
                        let cols = cols.iter().map(String::as_str);
                        self.require_target_columns(cat, &i.table, i.table_qualified, cols)?;
                    }
                }
                Statement::Update(u) => {
                    self.require_relation(cat, &u.table, u.table_qualified)?;
                    let cols = u.assignments.iter().map(|(c, _)| c.as_str());
                    self.require_target_columns(cat, &u.table, u.table_qualified, cols)?;
                }
                Statement::Delete(d) => self.require_relation(cat, &d.table, d.table_qualified)?,
                Statement::Select(s) => self.validate_from_relations(s, cat)?,
                _ => {}
            }
            // a view's NEW and OLD are not checked here
            if !pseudo.is_empty() {
                pseudo_columns(command.clone(), &pseudo)?;
            }
        }
        if !crate::replay_mode::active() {
            returning_lists(r)?;
        }
        // a MySQL session runs such a call as a row would
        if !crate::replay_mode::active() && !self.sess().speaks_mysql {
            for command in &r.commands {
                crate::rule_rows::each_expr(&mut command.clone(), &mut |e| taken(e, cat))?;
            }
            if let Some(when) = &r.when_condition {
                taken(&mut when.clone(), cat)?;
            }
        }
        Ok(())
    }
}

/// A RETURNING list among the commands is the one of an unconditional
/// INSTEAD rule, and there is at most one (matches PG18 behavior).
fn returning_lists(r: &CreateRuleStatement) -> Result<(), EngineError> {
    let mut seen = false;
    for command in &r.commands {
        let returns = match command {
            Statement::Insert(i) => i.returning.is_some(),
            Statement::Update(u) => u.returning.is_some(),
            Statement::Delete(d) => d.returning.is_some(),
            _ => false,
        };
        if !returns {
            continue;
        }
        let refused = if seen {
            "cannot have multiple RETURNING lists in a rule"
        } else if r.when_condition.is_some() {
            "RETURNING lists are not supported in conditional rules"
        } else if !r.instead {
            "RETURNING lists are not supported in non-INSTEAD rules"
        } else {
            seen = true;
            continue;
        };
        return Err(EngineError::Raised {
            sqlstate: alloc::borrow::Cow::Borrowed("0A000"),
            message: String::from(refused),
        });
    }
    Ok(())
}

/// Each `new.c` / `old.c` in `command` names a column of the rule's table.
fn pseudo_columns(mut command: Statement, columns: &[String]) -> Result<(), EngineError> {
    crate::rule_rows::each_expr(&mut command, &mut |e| known(e, columns))
}

/// Each call in `e` over constants has a form that takes it.
fn taken(e: &mut Expr, cat: &Catalog) -> Result<(), EngineError> {
    e.for_each_node_mut(
        &mut |n| match crate::operand_types::constant_calls::refusal(n, cat) {
            Some(err) => Err(EngineError::Eval(err)),
            None => Ok(()),
        },
        &mut |sub| crate::substitute::walk_select_exprs_mut(sub, &mut |inner| taken(inner, cat)),
    )
}

fn known(e: &mut Expr, columns: &[String]) -> Result<(), EngineError> {
    e.for_each_node_mut(
        &mut |n| {
            if let Expr::Column(c) = n
                && let Some(q) = c.qualifier.as_deref()
                && (q.eq_ignore_ascii_case("new") || q.eq_ignore_ascii_case("old"))
                && !columns.iter().any(|col| col.eq_ignore_ascii_case(&c.name))
            {
                return Err(EngineError::Unsupported(format!(
                    "column {}.{} does not exist",
                    q.to_ascii_lowercase(),
                    c.name
                )));
            }
            Ok(())
        },
        &mut |sub| {
            crate::substitute::walk_select_exprs_mut(sub, &mut |inner| known(inner, columns))
        },
    )
}
