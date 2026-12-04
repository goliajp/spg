//! `LOCK TABLE` and MySQL's `LOCK TABLES` / `UNLOCK TABLES`, as text.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use super::Statement;

pub(super) fn fmt(stmt: &Statement, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match stmt {
        Statement::LockTable {
            names,
            mode,
            nowait,
        } => {
            write!(
                f,
                "LOCK TABLE {} IN {} MODE",
                names.join(", "),
                mode.sql_words()
            )?;
            if *nowait {
                f.write_str(" NOWAIT")?;
            }
            Ok(())
        }
        Statement::MysqlLockTables(tables) if tables.is_empty() => f.write_str("UNLOCK TABLES"),
        Statement::MysqlLockTables(tables) => {
            let each: Vec<String> = (tables.iter())
                .map(|(t, w)| alloc::format!("{t} {}", if *w { "WRITE" } else { "READ" }))
                .collect();
            write!(f, "LOCK TABLES {}", each.join(", "))
        }
        _ => unreachable!("not a LOCK statement"),
    }
}
