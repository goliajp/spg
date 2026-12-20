//! What a MySQL session may maintain, checked before the statement commits
//! the open transaction: one table once, and the privileges 9.7.4 asks of
//! each before it looks whether there is such a table. A grant on one
//! column counts as one on the table.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{MaintainedRelation, MysqlTableOperation, Statement};
use spg_sql::namespace::bare_of;
use spg_storage::priv_bits::{self, INSERT, SELECT};

use super::mysql::{INFORMATION_SCHEMA, TargetKind};
use crate::Engine;

/// What a statement wants of each table it names.
#[derive(Clone, Copy, PartialEq)]
enum Wanted {
    Any,
    Read,
    ReadAndInsert,
}

fn maintains(stmt: &Statement) -> Option<(&[MaintainedRelation], Wanted)> {
    Some(match stmt {
        Statement::Analyze(t) => (t, Wanted::ReadAndInsert),
        Statement::MysqlMaintain(MysqlTableOperation::Flush, _) => return None,
        Statement::MysqlMaintain(MysqlTableOperation::Check, t) => (t, Wanted::Any),
        Statement::MysqlMaintain(_, t) => (t, Wanted::ReadAndInsert),
        Statement::MysqlChecksum { tables, .. } => (tables, Wanted::Read),
        _ => return None,
    })
}

impl Engine {
    /// The refusal's errno and message.
    pub(crate) fn refuse_mysql_maintenance(&self, stmt: &Statement) -> Result<(), (u16, String)> {
        let Some((targets, wanted)) = maintains(stmt).filter(|_| self.sess().speaks_mysql) else {
            return Ok(());
        };
        for target in targets {
            self.require_mysql_maintenance(&target.name, wanted)?;
        }
        let mut seen = Vec::with_capacity(targets.len());
        for target in targets {
            let label = self.mysql_target(&target.name).label;
            if seen.contains(&label) {
                let name = bare_of(&target.name);
                return Err((1066, alloc::format!("Not unique table/alias: '{name}'")));
            }
            seen.push(label);
        }
        Ok(())
    }

    fn require_mysql_maintenance(&self, name: &str, wanted: Wanted) -> Result<(), (u16, String)> {
        let target = self.mysql_target(name);
        if target.label.starts_with("information_schema.") {
            let user = self.session_user();
            return Err(match (&target.kind, wanted) {
                (_, Wanted::ReadAndInsert) => {
                    (1044, Self::mysql_database_denied(user, INFORMATION_SCHEMA))
                }
                (TargetKind::Missing, _) => {
                    let name = bare_of(name).to_uppercase();
                    (
                        1109,
                        alloc::format!("Unknown table '{name}' in information_schema"),
                    )
                }
                _ => return Ok(()),
            });
        }
        let holds = |bit: u16| match self.mysql_relation_privs(name) {
            Some(held) => held & bit != 0,
            None => self.mysql_sees_missing(name, bit),
        };
        let missing = match wanted {
            Wanted::Any => {
                let any = (0..16).any(|b| priv_bits::ALL & 1 << b != 0 && holds(1 << b));
                if any { "" } else { "SELECT" }
            }
            Wanted::Read => {
                if holds(SELECT) {
                    ""
                } else {
                    "SELECT"
                }
            }
            Wanted::ReadAndInsert => match (holds(SELECT), holds(INSERT)) {
                (true, true) => "",
                (true, false) => "INSERT",
                (false, true) => "SELECT",
                (false, false) => "SELECT, INSERT",
            },
        };
        if missing.is_empty() {
            return Ok(());
        }
        Err((1142, self.mysql_command_denied(missing, name)))
    }
}
