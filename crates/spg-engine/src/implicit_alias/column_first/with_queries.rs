//! The WITH queries a level sees, each held as no more than the names of
//! its columns: a body is described once, where it stands, so one that
//! reads a relation of its own name is not taken for reading itself.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Cte, CteBody, Expr, Literal, SelectItem, SelectStatement};
use spg_storage::Catalog;

use crate::describe_sample::Typing;

/// `cte` with a select list of its columns for a body; an empty list where
/// they cannot be told, which hides a relation of the name all the same.
pub(super) fn named(cat: &Catalog, cte: &Cte, seen: &[Cte]) -> Cte {
    let columns = columns(cat, cte, seen).unwrap_or_default();
    let item = |name| SelectItem::Expr {
        expr: Expr::Literal(Literal::Null),
        alias: Some(name),
    };
    held(
        &cte.name,
        SelectStatement {
            items: columns.into_iter().map(item).collect(),
            ..SelectStatement::default()
        },
    )
}

/// `cte`, whose body is yet to be reached.
pub(super) fn unknown(cte: &Cte) -> Cte {
    held(&cte.name, SelectStatement::default())
}

fn held(name: &str, body: SelectStatement) -> Cte {
    Cte {
        name: String::from(name),
        body: CteBody::Select(body),
        recursive: false,
        column_overrides: Vec::new(),
        search: None,
        cycle: None,
        view: None,
        materialized: None,
    }
}

/// The first branch names a union's columns, a recursive one's too.
fn columns(cat: &Catalog, cte: &Cte, seen: &[Cte]) -> Option<Vec<String>> {
    let around: Vec<&Cte> = seen.iter().collect();
    let typing = Typing::Static;
    let cols = match &cte.body {
        CteBody::Select(s) => {
            let mut first = s.clone();
            first.unions.clear();
            crate::describe::describe_select_columns(&first, cat, typing, &around, 0)
        }
        _ => crate::describe::with_query_columns(cte, cat, typing, 0)?,
    };
    let names: Vec<String> = cols.into_iter().map(|c| c.name).collect();
    let given = &cte.column_overrides;
    let rest = names.into_iter().skip(given.len());
    let names: Vec<String> = given.iter().cloned().chain(rest).collect();
    (!names.is_empty()).then_some(names)
}
