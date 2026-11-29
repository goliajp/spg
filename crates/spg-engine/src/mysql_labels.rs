//! A MySQL result's column labels, as the statement wrote them.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, Statement, TableRef};
use spg_storage::{Catalog, ColumnSchema};

/// Each column of a MySQL SELECT's result relabelled as the statement
/// spells it, where it names the same column whatever the case: only the
/// case changes, never which name. A bare column of a view, a derived
/// table or a WITH query keeps the name its source gave it, as on MySQL 9
/// (`select def from v` answers the view's `Def`); a table's takes the
/// statement's spelling.
pub(crate) fn relabel(
    columns: &mut [ColumnSchema],
    sql: &str,
    dialect: spg_sql::lexer::Dialect,
    cat: &Catalog,
) {
    let Some(labels) = spg_sql::mysql_labels::mysql_select_labels(sql, dialect) else {
        return;
    };
    if labels.len() != columns.len() {
        return;
    }
    let mut spelled_by_source: Option<Vec<bool>> = None;
    for (i, (column, label)) in columns.iter_mut().zip(labels).enumerate() {
        // a NULL literal is `NULL` however it is spelled
        if column.result_kind == spg_storage::ResultKind::NullLiteral
            && column.name.eq_ignore_ascii_case("null")
        {
            column.name = "NULL".into();
            continue;
        }
        let Some(l) = label.filter(|l| column.name.eq_ignore_ascii_case(l) && column.name != *l)
        else {
            continue;
        };
        let kept = spelled_by_source.get_or_insert_with(|| source_named(sql, dialect, cat));
        if !kept.get(i).copied().unwrap_or(false) {
            column.name = l;
        }
    }
}

/// Per item of `sql`'s list, whether it is a bare column of a source other
/// than a table, whose name the result keeps.
fn source_named(sql: &str, dialect: spg_sql::lexer::Dialect, cat: &Catalog) -> Vec<bool> {
    let Ok(Statement::Select(s)) = spg_sql::parser::parse_statement_with(sql, dialect) else {
        return Vec::new();
    };
    let items: Vec<&TableRef> = (s.from.iter())
        .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)))
        .collect();
    let table = |t: &TableRef| t.names_a_relation() && cat.get(&t.name).is_some();
    let named = |t: &TableRef, q: &str| {
        t.alias
            .as_deref()
            .unwrap_or(&t.name)
            .eq_ignore_ascii_case(q)
    };
    let has = |t: &TableRef, c: &str| {
        (cat.get(&t.name)).is_some_and(|r| {
            r.schema()
                .columns
                .iter()
                .any(|k| k.name.eq_ignore_ascii_case(c))
        })
    };
    let kept = |e: &Expr| match e {
        Expr::Column(c) => match &c.qualifier {
            Some(q) => items.iter().any(|t| named(t, q) && !table(t)),
            None => !items.iter().any(|t| table(t) && has(t, &c.name)),
        },
        _ => false,
    };
    (s.items.iter())
        .map(|i| matches!(i, SelectItem::Expr { expr, alias: None } if kept(expr)))
        .collect()
}
