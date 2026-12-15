//! MySQL's SHOW statements that list things, with their `FROM db`, `LIKE`
//! and `WHERE`.

use alloc::boxed::Box;
use alloc::string::String;
use core::fmt;

use crate::ast::Expr;

#[derive(Debug, Clone, PartialEq)]
pub enum MysqlShown {
    /// `SHOW [FULL] COLUMNS FROM t`, `DESC t`.
    Columns(String),
    /// `SHOW [FULL] TABLES [FROM db]`.
    Tables(Option<String>),
    /// `SHOW {DATABASES | SCHEMAS} LIKE 'pattern'`.
    Databases,
    /// `SHOW CREATE {DATABASE | SCHEMA} [IF NOT EXISTS] db`.
    CreateDatabase { name: String, if_not_exists: bool },
    /// `SHOW TRIGGERS [FROM db]`, its LIKE over the table's name.
    Triggers(Option<String>),
    /// `SHOW CREATE TRIGGER name`, or the key of one in a named database.
    CreateTrigger(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct MysqlShow {
    pub what: MysqlShown,
    pub full: bool,
    /// Over the statement's own columns: `LIKE 'p'` is `LIKE` of the first.
    pub filter: Option<MysqlShowFilter>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MysqlShowFilter {
    Like(String),
    Where(Box<Expr>),
}

impl fmt::Display for MysqlShow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.full { "SHOW FULL " } else { "SHOW " })?;
        match &self.what {
            MysqlShown::Columns(t) => write!(f, "COLUMNS FROM {t}")?,
            MysqlShown::Databases => f.write_str("DATABASES")?,
            MysqlShown::Tables(database) | MysqlShown::Triggers(database) => {
                f.write_str(if matches!(self.what, MysqlShown::Tables(_)) {
                    "TABLES"
                } else {
                    "TRIGGERS"
                })?;
                if let Some(name) = database {
                    write!(f, " FROM `{}`", name.replace('`', "``"))?;
                }
            }
            MysqlShown::CreateDatabase {
                name,
                if_not_exists,
            } => {
                let exists = if *if_not_exists { "IF NOT EXISTS " } else { "" };
                write!(f, "CREATE DATABASE {exists}`{}`", name.replace('`', "``"))?;
            }
            MysqlShown::CreateTrigger(name) => {
                let (db, bare) = (
                    crate::namespace::database_of(name),
                    crate::namespace::bare_of(name),
                );
                f.write_str("CREATE TRIGGER ")?;
                if let Some(db) = db.filter(|d| !d.is_empty()) {
                    write!(f, "`{}`.", db.replace('`', "``"))?;
                }
                write!(f, "`{}`", bare.replace('`', "``"))?;
            }
        }
        match &self.filter {
            None => Ok(()),
            Some(MysqlShowFilter::Like(p)) => write!(f, " LIKE '{}'", p.replace('\'', "''")),
            Some(MysqlShowFilter::Where(e)) => write!(f, " WHERE {e}"),
        }
    }
}
