//! DDL that never has to wait once it has written: its table lock comes
//! first, and what could wait later (a function it calls, a check of
//! another table's rows) is not in it. It is never taken back to run again.

use spg_sql::ast::{AlterTableTarget, ColumnDef, Expr, Statement};

/// Whether `stmt` is of a form known not to wait after its first write; no
/// event trigger is there to run a function around it.
pub(super) fn never_waits_after_writing(stmt: &Statement) -> bool {
    match stmt {
        // no other table is looked at, and the new one has no row to check
        Statement::CreateTable(s) => {
            s.foreign_keys.is_empty()
                && s.inherits.is_empty()
                && s.like_specs.is_empty()
                && s.partition_by.is_none()
                && s.partition_of.is_none()
                && s.columns.iter().all(calls_nothing)
        }
        // every row gets the same constant, and a literal calls nothing that waits
        Statement::AlterTable(s) => s.targets.iter().all(|t| {
            matches!(t, AlterTableTarget::AddColumn { column, position: None, .. }
                if calls_nothing(column)
                    && column.check.is_none()
                    && !column.is_unique
                    && !column.is_primary_key
                    && !column.auto_increment)
        }),
        _ => false,
    }
}

/// The column's type is built in and no value of it is computed.
fn calls_nothing(c: &ColumnDef) -> bool {
    c.user_type_ref.is_none()
        && c.generated_stored_expr.is_none()
        && c.on_update_runtime.is_none()
        && (c.default.as_ref()).is_none_or(|d| matches!(d, Expr::Literal(_)))
}

#[cfg(test)]
mod tests {
    use super::never_waits_after_writing;

    #[test]
    fn a_default_that_calls_a_function_may_wait_after_writing() {
        for (sql, never) in [
            ("ALTER TABLE t ADD COLUMN w int DEFAULT f()", false),
            (
                "ALTER TABLE t ADD COLUMN v int, ADD COLUMN w int DEFAULT f()",
                false,
            ),
            ("CREATE TABLE t (w int DEFAULT f())", false),
            ("ALTER TABLE t ADD COLUMN w int DEFAULT 5", true),
            ("ALTER TABLE t ADD COLUMN v int, ADD COLUMN w int", true),
            ("CREATE TABLE t (w int DEFAULT 5)", true),
        ] {
            let stmt = spg_sql::parser::parse_statement(sql).unwrap();
            assert_eq!(never_waits_after_writing(&stmt), never, "{sql}");
        }
    }
}
