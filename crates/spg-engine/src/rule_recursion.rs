//! A statement whose rules would rewrite it into itself is refused before
//! anything runs, as PostgreSQL's rewriter refuses it (`42P17 infinite
//! recursion detected in rules for relation "a"`), whatever the data and
//! whatever the rules' conditions.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Statement;

use crate::{Engine, EngineError};

impl Engine {
    /// Follow the commands `table`'s `event` rules carry, and theirs; a
    /// table reached again while its own rules are being followed is the
    /// recursion.
    pub(crate) fn check_rule_recursion(&self, table: &str, event: &str) -> Result<(), EngineError> {
        self.follow_rules(table, event, &mut Vec::new())
    }

    fn follow_rules(
        &self,
        table: &str,
        event: &str,
        path: &mut Vec<String>,
    ) -> Result<(), EngineError> {
        let rules = self.snapshot_rules(table, event);
        if rules.iter().all(|r| r.commands.is_empty()) {
            return Ok(());
        }
        if path.iter().any(|t| t == table) {
            return Err(EngineError::Unsupported(alloc::format!(
                "infinite recursion detected in rules for relation \"{}\"",
                spg_sql::namespace::bare_of(table)
            )));
        }
        path.push(String::from(table));
        for command in rules.iter().flat_map(|r| &r.commands) {
            let Ok(stmt) = spg_sql::parser::parse_stored_statement(command) else {
                continue;
            };
            let (next, next_event) = match &stmt {
                Statement::Insert(i) => (&i.table, "INSERT"),
                Statement::Update(u) => (&u.table, "UPDATE"),
                Statement::Delete(d) => (&d.table, "DELETE"),
                _ => continue,
            };
            self.follow_rules(next, next_event, path)?;
        }
        path.pop();
        Ok(())
    }
}
