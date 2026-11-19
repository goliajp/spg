//! `INSERT INTO w (id, c.a, c.b) VALUES (…)`: an INSERT column list that
//! names fields of a composite column, as PostgreSQL 18.6 takes it. Each
//! row's values for one column's fields become one value for the column,
//! built field by field, so `(id, c)` is what the INSERT then writes.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CallSyntax, ColumnName, Expr, InsertStatement, Literal, SrcToken};
use spg_sql::parser::FIELD_SEP;

use crate::EngineError;

pub(crate) fn fold(s: &mut InsertStatement, cat: &spg_storage::Catalog) -> Result<(), EngineError> {
    let Some(cols) = &s.columns else {
        return Ok(());
    };
    if !cols.iter().any(|c| c.contains(FIELD_SEP)) {
        return Ok(());
    }
    let table = cat.get_written(&s.table, s.table_qualified);
    let s_table = table.map(|t| t.schema());
    // each entry's column in the new list, and the field it names
    let mut columns: Vec<String> = Vec::new();
    let mut plan: Vec<(usize, Option<String>)> = Vec::new();
    for c in cols {
        let (base, field) = match c.split_once(FIELD_SEP) {
            Some((b, f)) => (b, Some(String::from(f))),
            None => (c.as_str(), None),
        };
        if let (Some(t), Some(f)) = (s_table, &field) {
            check_field(cat, t, base, f)?;
        }
        // a whole column beside a field of it is the column twice
        let whole = |(at, f): &(usize, Option<String>)| {
            columns[*at] == base && (f.is_none() || field.is_none())
        };
        if plan.iter().any(whole) {
            return Err(EngineError::Unsupported(alloc::format!(
                "column \"{base}\" specified more than once"
            )));
        }
        let at = match columns.iter().position(|n| n == base) {
            Some(i) => i,
            None => {
                columns.push(String::from(base));
                columns.len() - 1
            }
        };
        plan.push((at, field));
    }
    // a SELECT's rows are folded once read, when the INSERT runs again with them as values; a
    // row of another length is refused as it was written
    if s.select_source.is_some() || s.rows.iter().any(|r| r.len() != plan.len()) {
        return Ok(());
    }
    for row in &mut s.rows {
        let mut out: Vec<Option<Expr>> = alloc::vec![None; columns.len()];
        for (value, (at, field)) in row.drain(..).zip(&plan) {
            out[*at] = Some(match field {
                None => value,
                Some(f) => {
                    // the first field starts from a NULL of the column's type
                    let base = out[*at]
                        .take()
                        .unwrap_or_else(|| typed_null(s_table, &columns[*at]));
                    Expr::FunctionCall {
                        syntax: CallSyntax::Written,
                        name: String::from("__field_assign"),
                        args: alloc::vec![base, Expr::Literal(Literal::String(f.clone())), value],
                    }
                }
            });
        }
        *row = out
            .into_iter()
            .map(|e| e.unwrap_or(Expr::Literal(Literal::Null)))
            .collect();
    }
    s.columns = Some(columns);
    Ok(())
}

/// `NULL::<type of column>`, which a field assignment starts from; a column of no composite
/// type is left to the assignment's own refusal.
fn typed_null(table: Option<&spg_storage::TableSchema>, column: &str) -> Expr {
    let ty = table
        .and_then(|t| t.columns.iter().find(|c| c.name == column))
        .and_then(|c| c.user_composite_type.clone());
    match ty {
        Some(key) => Expr::Cast {
            expr: alloc::boxed::Box::new(Expr::Literal(Literal::Null)),
            target: spg_sql::ast::CastTarget::Named(key),
        },
        None => Expr::Column(ColumnName {
            token: SrcToken::NONE,
            qualifier: None,
            name: String::from(column),
        }),
    }
}

/// PostgreSQL's refusals of a field target: a column the table lacks, one of no composite type,
/// a field the type lacks.
fn check_field(
    cat: &spg_storage::Catalog,
    table: &spg_storage::TableSchema,
    column: &str,
    field: &str,
) -> Result<(), EngineError> {
    let Some(col) = table.columns.iter().find(|c| c.name == column) else {
        return Err(EngineError::Unsupported(alloc::format!(
            "column \"{column}\" of relation \"{}\" does not exist",
            spg_sql::namespace::relname(&table.name)
        )));
    };
    let def = (col.user_composite_type.as_deref())
        .filter(|_| col.ty != spg_storage::DataType::TextArray)
        .and_then(|k| Some((k, crate::plpgsql::row_types::composite_def(cat, k)?)));
    let Some((key, def)) = def else {
        let ty = crate::eval::pg_typeof_name_for_datatype(col.ty).unwrap_or("unknown");
        return Err(EngineError::Unsupported(alloc::format!(
            "cannot assign to field \"{field}\" of column \"{column}\" because its type {ty} is not a composite type"
        )));
    };
    if def.fields.iter().any(|(f, _)| f == field) {
        return Ok(());
    }
    Err(EngineError::Unsupported(alloc::format!(
        "cannot assign to field \"{field}\" of column \"{column}\" because there is no such column in data type {}",
        spg_sql::namespace::display_key(key)
    )))
}

/// An UPDATE's field targets (`SET c.f = …`), refused before a row is read as PostgreSQL
/// refuses them; `SET t.col` names a column `t`, which a target table of that name hints at.
pub(crate) fn check_update(
    s: &spg_sql::ast::UpdateStatement,
    cat: &spg_storage::Catalog,
) -> Result<(), EngineError> {
    let Some(t) = cat.get_written(&s.table, s.table_qualified) else {
        return Ok(());
    };
    for (column, e) in &s.assignments {
        let mut fields = Vec::new();
        let mut at = e;
        while let Expr::FunctionCall { name, args, .. } = at
            && name == "__field_assign"
            && let [base, Expr::Literal(Literal::String(f)), _] = args.as_slice()
        {
            fields.push(f);
            at = base;
        }
        let named = |n: &str| n.eq_ignore_ascii_case(spg_sql::namespace::bare_of(&s.table));
        let target = named(column)
            || s.alias
                .as_deref()
                .is_some_and(|a| a.eq_ignore_ascii_case(column));
        let missing = !t.schema().columns.iter().any(|c| &c.name == column);
        // in the order written, the innermost first
        for field in fields.iter().rev() {
            match check_field(cat, t.schema(), column, field) {
                Err(e) if missing && target => {
                    return Err(EngineError::Hinted {
                        hint: String::from(
                            "HINT:  SET target columns cannot be qualified with the relation name.",
                        ),
                        inner: alloc::boxed::Box::new(e),
                    });
                }
                other => other?,
            }
        }
    }
    Ok(())
}
