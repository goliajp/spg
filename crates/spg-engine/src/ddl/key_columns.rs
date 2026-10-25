//! Under MySQL a column name matches whatever its case, and a key names its
//! columns as the table declares them: `KEY (abc)` over a column declared
//! `Abc` is a key on `Abc`, as MySQL 9.7.2 takes it.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::TableConstraint;

fn respell<'a>(names: &mut [String], declared: impl Fn(&str) -> Option<&'a str>) {
    for name in names {
        if let Some(d) = declared(name) {
            *name = String::from(d);
        }
    }
}

fn key_columns(tc: &mut TableConstraint) -> Option<&mut Vec<String>> {
    match tc {
        TableConstraint::PrimaryKey { columns, .. }
        | TableConstraint::Unique { columns, .. }
        | TableConstraint::Index { columns, .. }
        | TableConstraint::FulltextIndex { columns, .. } => Some(columns),
        _ => None,
    }
}

/// Every key column of `tc` respelled as one of `columns` spells it.
pub(super) fn respell_constraint<'a>(
    tc: &mut TableConstraint,
    columns: impl Iterator<Item = &'a str> + Clone,
) {
    if let Some(names) = key_columns(tc) {
        respell(names, |n| {
            columns.clone().find(|c| c.eq_ignore_ascii_case(n))
        });
    }
}

/// Every key column of a CREATE INDEX respelled as one of `columns`.
fn respell_index<'a>(
    stmt: &mut spg_sql::ast::CreateIndexStatement,
    columns: impl Iterator<Item = &'a str> + Clone,
) {
    let declared = |n: &str| columns.clone().find(|c| c.eq_ignore_ascii_case(n));
    respell(core::slice::from_mut(&mut stmt.column), declared);
    respell(&mut stmt.extra_columns, declared);
    respell(&mut stmt.included_columns, declared);
}

/// Every key column of a CREATE TABLE respelled as its columns declare.
pub(super) fn respell_create_table(stmt: &mut spg_sql::ast::CreateTableStatement) {
    let declared: Vec<String> = stmt.columns.iter().map(|c| c.name.clone()).collect();
    for tc in &mut stmt.table_constraints {
        respell_constraint(tc, declared.iter().map(String::as_str));
    }
}

impl crate::Engine {
    /// Under MySQL, a CREATE INDEX's columns respelled as its table declares them.
    pub(super) fn respell_index_columns(&self, stmt: &mut spg_sql::ast::CreateIndexStatement) {
        let Some(t) = (self.active_catalog()).get_written(&stmt.table, stmt.table_qualified) else {
            return;
        };
        if self.sess().speaks_mysql {
            let declared: Vec<String> = t.schema().columns.iter().map(|c| c.name.clone()).collect();
            respell_index(stmt, declared.iter().map(String::as_str));
        }
    }
}
