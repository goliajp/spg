//! A MySQL name longer than MySQL keeps. MySQL 9 refuses a database, table,
//! column or index name over 64 characters where it is made or a table is
//! named, with 1059 `Identifier name '…' is too long`; an alias may be
//! longer, and a column a query names that long is only unknown.

use spg_sql::ast::{SelectStatement, Statement, TableRef};
use spg_sql::mysql_show::MysqlShown;

use crate::EngineError;

/// The most characters MySQL keeps of a name.
const MAX: usize = 64;

pub(crate) fn check(name: &str) -> Result<(), EngineError> {
    let parts = [
        spg_sql::namespace::schema_of(name),
        spg_sql::namespace::bare_of(name),
    ];
    match parts.into_iter().find(|p| p.chars().count() > MAX) {
        Some(part) => Err(EngineError::Unsupported(alloc::format!(
            "Identifier name '{part}' is too long"
        ))),
        None => Ok(()),
    }
}

fn tables(s: &SelectStatement) -> Result<(), EngineError> {
    let refs = s
        .from
        .iter()
        .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)));
    for t in refs {
        table_ref(t)?;
    }
    for (_, u) in &s.unions {
        tables(u)?;
    }
    Ok(())
}

fn table_ref(t: &TableRef) -> Result<(), EngineError> {
    match &t.lateral_subquery {
        Some(q) => tables(q),
        None if t.table_fn_call.is_none() && t.unnest_expr.is_none() => check(&t.name),
        None => Ok(()),
    }
}

/// Refuse `stmt` when it makes or names a table, column, index or
/// database by a name longer than MySQL keeps.
pub(crate) fn refuse_long_names(stmt: &Statement) -> Result<(), EngineError> {
    match stmt {
        Statement::CreateTable(c) => {
            check(&c.name)?;
            c.columns.iter().try_for_each(|col| check(&col.name))
        }
        Statement::CreateIndex(c) => {
            check(&c.name)?;
            check(&c.table)
        }
        Statement::NoOpPreventedInTransaction { name: Some(n), .. } => check(n),
        Statement::Select(s) => tables(s),
        Statement::Insert(i) => check(&i.table),
        Statement::Update(u) => check(&u.table),
        Statement::Delete(d) => check(&d.table),
        Statement::DropDatabase { name, .. } => check(name),
        Statement::MysqlDatabase(d) => d.name.iter().try_for_each(|n| check(n)),
        Statement::MysqlShow(s) => match &s.what {
            MysqlShown::CreateDatabase { name, .. } | MysqlShown::Tables(Some(name)) => check(name),
            _ => Ok(()),
        },
        Statement::DropTable { names, .. } => names.iter().try_for_each(|n| check(n)),
        _ => Ok(()),
    }
}
