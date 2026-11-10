//! The name PostgreSQL gives an index created without one.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CreateIndexStatement, Expr};
use spg_storage::ColumnSchema;

use super::truncate_ident;
use crate::Engine;

impl Engine {
    /// A key that reads no column (`((1 + 1))`) is anchored on the table's
    /// first one, which every index is stored under; its keys are the
    /// expression's.
    pub(super) fn anchor_constant_keys(&self, stmt: &mut CreateIndexStatement) {
        let first = (self
            .active_catalog()
            .get_written(&stmt.table, stmt.table_qualified))
        .and_then(|t| t.schema().columns.first().map(|c| c.name.clone()));
        let Some(first) = first else {
            return;
        };
        for column in core::iter::once(&mut stmt.column).chain(stmt.extra_columns.iter_mut()) {
            if column.is_empty() {
                column.clone_from(&first);
            }
        }
    }

    /// `<table>_<label1>_<label2>…_idx` for an unnamed `CREATE INDEX`, as
    /// PostgreSQL 18.6 names it: a key column by its name, an expression as
    /// a select item over it is named (a call by its function, `extract`,
    /// `case`, a cast by what it casts), else `expr`; INCLUDE columns label
    /// too, and a clash within the relation appends a counter (`_idx1`, …).
    pub(super) fn choose_auto_index_name(&self, stmt: &CreateIndexStatement) -> String {
        let cols = (self
            .active_catalog()
            .get_written(&stmt.table, stmt.table_qualified))
        .map(|t| t.schema().columns.clone())
        .unwrap_or_default();
        let label = |expression: Option<&Expr>, column: &str| match expression {
            Some(e) => expr_label(e, &cols).unwrap_or_else(|| String::from("expr")),
            None => String::from(column),
        };
        let mut labels: Vec<String> = alloc::vec![label(stmt.expression.as_ref(), &stmt.column)];
        for (i, column) in stmt.extra_columns.iter().enumerate() {
            labels.push(label(
                stmt.extra_expressions.get(i).and_then(Option::as_ref),
                column,
            ));
        }
        labels.extend(stmt.included_columns.iter().cloned());
        let table = spg_sql::namespace::bare_of(&stmt.table);
        let mut base = alloc::format!("{table}_{}_idx", labels.join("_"));
        // PG truncates the generated name to NAMEDATALEN-1 (63) bytes.
        truncate_ident(&mut base);
        // a repeat collides in the relation's own index list, as PG's names show
        let existing: Vec<String> = self
            .active_catalog()
            .get_written(&stmt.table, stmt.table_qualified)
            .map(|t| t.indices().iter().map(|i| i.name.clone()).collect())
            .unwrap_or_default();
        if !existing.iter().any(|n| *n == base) {
            return base;
        }
        let mut counter = 1u32;
        loop {
            let mut cand = alloc::format!("{base}{counter}");
            truncate_ident(&mut cand);
            if !existing.iter().any(|n| *n == cand) {
                return cand;
            }
            counter += 1;
        }
    }
}

/// An expression's label, as a select item over it is named: a call by its
/// function, a cast by what it casts or else by its type.
fn expr_label(e: &Expr, cols: &[ColumnSchema]) -> Option<String> {
    match e {
        Expr::FunctionCall { name, .. } => {
            Some(spg_sql::namespace::bare_of(name).to_ascii_lowercase())
        }
        Expr::Extract { .. } => Some(String::from("extract")),
        Expr::Cast { expr, .. } if let Some(inner) = expr_label(expr, cols) => Some(inner),
        _ => crate::describe::describe_expr(e, cols)
            .map(|s| s.name)
            .filter(|n| n != "?column?"),
    }
}
