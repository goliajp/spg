//! Where each column of a MySQL result is read from, which MySQL's column
//! definition names (schema, table, source table and column) and flags by
//! the source column's keys. Read from the statement and the catalog after
//! it runs; a column it cannot place is left without, as an expression's is.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, SelectItem, SelectStatement, Statement, TableRef};
use spg_storage::{Catalog, ColumnSchema, DataType, MysqlIntWidth, MysqlOrigin};

/// MySQL's column definition flags.
const PRI_KEY: u16 = 0x0002;
const UNIQUE_KEY: u16 = 0x0004;
const MULTIPLE_KEY: u16 = 0x0008;
const UNSIGNED: u16 = 0x0020;
const AUTO_INCREMENT: u16 = 0x0200;
const NO_DEFAULT_VALUE: u16 = 0x1000;
const PART_KEY: u16 = 0x4000;

/// Views and derived tables nest at most this deep before giving up.
pub(crate) const DEPTH: usize = 8;

/// What reading origins needs: the catalog, the session's database and
/// the dialect a view's body is read in.
pub(crate) struct Ctx<'a> {
    pub(crate) cat: &'a Catalog,
    db: &'a str,
    pub(crate) dialect: spg_sql::lexer::Dialect,
}

/// Each column of `columns`, the result of `sql`, given its origin.
pub(crate) fn fill(
    columns: &mut [ColumnSchema],
    sql: &str,
    dialect: spg_sql::lexer::Dialect,
    cat: &Catalog,
    db: &str,
) {
    let Ok(Statement::Select(s)) = spg_sql::parser::parse_statement_with(sql, dialect) else {
        return;
    };
    let cx = Ctx { cat, db, dialect };
    let Some(origins) = of_select(&s, &cx, 0) else {
        return;
    };
    if origins.len() != columns.len() {
        return;
    }
    for (c, (_, o)) in columns.iter_mut().zip(origins) {
        keep_int_type(c, o.as_ref());
        c.mysql_origin = o.map(Box::new);
    }
    // a computed column is NOT NULL when MySQL finds it cannot be NULL
    let items = from_items(&s);
    let read = |c: &ColumnName| crate::mysql_not_null::column_not_null(c, &s, &cx, 0);
    let num_column = |c: &ColumnName| {
        let o = column(c, &items, &cx, 0)?;
        let unsigned = o.flags & UNSIGNED != 0;
        crate::mysql_dec_type::Num::column(o.int_width, o.decimal, unsigned)
    };
    let int_column = |c: &ColumnName| match num_column(c)? {
        crate::mysql_dec_type::Num::Int(i) => Some(i),
        crate::mysql_dec_type::Num::Dec { .. } => None,
    };
    let mut at = 0;
    for item in &s.items {
        at += match item {
            SelectItem::Expr {
                expr: Expr::Column(_),
                ..
            } => 1,
            SelectItem::Expr { expr, .. } => {
                columns[at].nullable = !crate::mysql_not_null::not_null(expr, &read);
                keep_int_type(&mut columns[at], kept(expr, &items, &cx).as_ref());
                crate::mysql_int_type::apply(expr, &mut columns[at], &int_column);
                crate::mysql_dec_type::apply(expr, &mut columns[at], &num_column);
                1
            }
            SelectItem::Wildcard => (items.iter())
                .filter_map(|t| columns_of(t, &cx, 0))
                .map(|c| c.len())
                .sum(),
            SelectItem::QualifiedWildcard(q) => {
                (items.iter().find(|t| shown(t).eq_ignore_ascii_case(q)))
                    .and_then(|t| columns_of(t, &cx, 0))
                    .map_or(0, |c| c.len())
            }
        };
    }
}

/// MySQL's integer type of a column read from an integer column: its width and UNSIGNED.
fn keep_int_type(c: &mut ColumnSchema, o: Option<&MysqlOrigin>) {
    if let Some(o) = o.filter(|o| o.int_width.is_some()) {
        c.mysql_int_width = o.int_width;
        c.is_unsigned |= o.flags & UNSIGNED != 0;
    }
}

/// The source column whose integer type `MAX`, `MIN` and a scalar subquery keep.
fn kept(e: &Expr, items: &[&TableRef], cx: &Ctx<'_>) -> Option<MysqlOrigin> {
    match e {
        Expr::FunctionCall { name, args, .. }
            if name.eq_ignore_ascii_case("max") || name.eq_ignore_ascii_case("min") =>
        {
            match args.first()? {
                Expr::Column(c) => column(c, items, cx, 0),
                _ => None,
            }
        }
        Expr::ScalarSubquery(s) => of_select(s, cx, 1)?.into_iter().next()?.1,
        _ => None,
    }
}

pub(crate) fn from_items(s: &SelectStatement) -> Vec<&TableRef> {
    (s.from.iter())
        .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)))
        .collect()
}

type Named = (String, Option<MysqlOrigin>);

/// Per output column of one plain SELECT, its name and origin.
fn of_select(s: &SelectStatement, cx: &Ctx<'_>, depth: usize) -> Option<Vec<Named>> {
    if !s.unions.is_empty() || depth > DEPTH {
        return None;
    }
    let items = from_items(s);
    let mut out = Vec::new();
    for item in &s.items {
        match item {
            SelectItem::Wildcard => {
                for t in &items {
                    out.extend(columns_of(t, cx, depth)?);
                }
            }
            SelectItem::QualifiedWildcard(q) => {
                let t = items.iter().find(|t| shown(t).eq_ignore_ascii_case(q))?;
                out.extend(columns_of(t, cx, depth)?);
            }
            SelectItem::Expr { expr, alias } => {
                let origin = match expr {
                    Expr::Column(c) => column(c, &items, cx, depth),
                    _ => None,
                };
                let name = alias.clone().or_else(|| match expr {
                    Expr::Column(c) => Some(c.name.clone()),
                    _ => None,
                });
                out.push((name.unwrap_or_default(), origin));
            }
        }
    }
    Some(out)
}

/// The name a FROM item goes by: its alias, else its table's.
pub(crate) fn shown(t: &TableRef) -> &str {
    t.alias
        .as_deref()
        .unwrap_or_else(|| spg_sql::namespace::bare_of(&t.name))
}

/// The origin of a column reference among `items`.
fn column(c: &ColumnName, items: &[&TableRef], cx: &Ctx<'_>, depth: usize) -> Option<MysqlOrigin> {
    let candidates = items.iter().filter(|t| {
        c.qualifier
            .as_deref()
            .is_none_or(|q| shown(t).eq_ignore_ascii_case(q))
    });
    candidates
        .filter_map(|t| columns_of(t, cx, depth))
        .find_map(|cols| {
            cols.into_iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(&c.name))
        })?
        .1
}

/// Each column a FROM item gives, by name, with its origin.
fn columns_of(t: &TableRef, cx: &Ctx<'_>, depth: usize) -> Option<Vec<Named>> {
    let (cat, db) = (cx.cat, cx.db);
    if let Some(sub) = &t.lateral_subquery {
        // a derived table names itself, its columns' sources stay theirs
        let alias = String::from(shown(t));
        let cols = of_select(sub, cx, depth + 1)?;
        return Some(
            cols.into_iter()
                .map(|(n, o)| {
                    (
                        n,
                        o.map(|o| MysqlOrigin {
                            table: alias.clone(),
                            ..o
                        }),
                    )
                })
                .collect(),
        );
    }
    if !t.names_a_relation() {
        return None;
    }
    // a stored view body writes `public.t`, which MySQL reads as database `public`
    let bare = spg_sql::namespace::bare_of(&t.name);
    if let Some(table) = cat.get(&t.name).or_else(|| cat.get(bare)) {
        let org_table = String::from(spg_sql::namespace::bare_of(&t.name));
        let cols = &table.schema().columns;
        return Some(
            (cols.iter().enumerate())
                .map(|(pos, col)| {
                    let origin = MysqlOrigin {
                        db: String::from(db),
                        table: String::from(shown(t)),
                        org_table: org_table.clone(),
                        org_name: col.name.clone(),
                        flags: key_flags(table, pos, col),
                        int_width: col.mysql_int_width.or(match col.ty {
                            DataType::SmallInt => Some(MysqlIntWidth::Small),
                            DataType::Int => Some(MysqlIntWidth::Int),
                            DataType::BigInt => Some(MysqlIntWidth::Big),
                            _ => None,
                        }),
                        decimal: match col.ty {
                            DataType::Numeric { precision, scale } if precision > 0 => {
                                Some((precision, u16::try_from(scale).unwrap_or(0)))
                            }
                            _ => None,
                        },
                    };
                    (col.name.clone(), Some(origin))
                })
                .collect(),
        );
    }
    let view = cat.view(&t.name).or_else(|| cat.view(bare))?;
    // a view is the table of its columns; one it computes names no schema
    let body = spg_sql::parser::parse_statement_with(&view.body, cx.dialect).ok()?;
    let Statement::Select(body) = body else {
        return None;
    };
    let inner = of_select(&body, cx, depth + 1)?;
    let names = crate::describe::describe_view_columns(cat, &view.name);
    let name = String::from(spg_sql::namespace::bare_of(&t.name));
    Some(
        (inner.into_iter().zip(names))
            .map(|((_, o), col)| {
                let origin = MysqlOrigin {
                    db: if o.is_some() {
                        String::from(db)
                    } else {
                        String::new()
                    },
                    table: String::from(shown(t)),
                    org_table: name.clone(),
                    org_name: col.name.clone(),
                    flags: o.as_ref().map_or(0, |o| o.flags),
                    int_width: o.as_ref().and_then(|o| o.int_width),
                    decimal: o.and_then(|o| o.decimal),
                };
                (col.name, Some(origin))
            })
            .collect(),
    )
}

/// A table column's MySQL key flags.
fn key_flags(table: &spg_storage::Table, pos: usize, col: &ColumnSchema) -> u16 {
    let mut flags = match crate::system_catalog::mysql_column_key(table, pos) {
        "PRI" => PRI_KEY,
        "UNI" => UNIQUE_KEY,
        "MUL" => MULTIPLE_KEY,
        _ => 0,
    };
    let keyed = (table.schema().uniqueness_constraints.iter()).any(|uc| uc.columns.contains(&pos))
        || table.indices().iter().any(|i| i.column_position == pos);
    if keyed {
        flags |= PART_KEY;
    }
    if col.is_unsigned {
        flags |= UNSIGNED;
    }
    if col.auto_increment {
        flags |= AUTO_INCREMENT;
    } else if !col.nullable && col.default.is_none() && col.runtime_default.is_none() {
        flags |= NO_DEFAULT_VALUE;
    }
    flags
}
