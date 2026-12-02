//! MySQL's `CREATE DATABASE` and `ALTER DATABASE`, `SCHEMA` being the same
//! word there.

use alloc::string::String;
use core::fmt;

use crate::mysql_column::MysqlTableOptions;

#[derive(Debug, Clone, PartialEq)]
pub struct MysqlDatabase {
    pub create: bool,
    pub if_not_exists: bool,
    /// `None` is the session's, which only ALTER may mean.
    pub name: Option<String>,
    /// Its character set and collation; a database has no comment.
    pub options: MysqlTableOptions,
}

impl fmt::Display for MysqlDatabase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.create { "CREATE" } else { "ALTER" })?;
        f.write_str(" DATABASE")?;
        if self.if_not_exists {
            f.write_str(" IF NOT EXISTS")?;
        }
        if let Some(n) = &self.name {
            write!(f, " `{}`", n.replace('`', "``"))?;
        }
        write!(f, "{}", self.options)
    }
}
