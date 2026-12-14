//! Where each column of a MySQL result is read from, which MySQL's column definition names (schema,
//! table, source table and column) and flags by the source column's keys. Read from the statement
//! and the catalog after it runs; a column it cannot place is left without, as an expression's is.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use crate::show::{ColumnKey, Leads};

use spg_sql::ast::{ColumnName, Expr, SelectItem, SelectStatement, Statement, TableRef};
use spg_storage::{Catalog, ColumnSchema, DataType, MysqlIntWidth, MysqlOrigin};

/// MySQL's column definition flags.
const PRI_KEY: u16 = 0x0002;
const UNIQUE_KEY: u16 = 0x0004;
const MULTIPLE_KEY: u16 = 0x0008;
pub(crate) const UNSIGNED: u16 = 0x0020;
const AUTO_INCREMENT: u16 = 0x0200;
pub(crate) const NO_DEFAULT_VALUE: u16 = 0x1000;
const PART_KEY: u16 = 0x4000;

/// Views and derived tables nest at most this deep before giving up.
pub(crate) const DEPTH: usize = 8;

/// What reading origins needs: the catalog, the session's database and
/// the dialect a view's body is read in.
pub(crate) struct Ctx<'a> {
    pub(crate) cat: &'a Catalog,
    pub(crate) db: &'a str,
    pub(crate) dialect: spg_sql::lexer::Dialect,
    /// The statement's WITH queries, which name FROM items before tables do.
    pub(crate) ctes: &'a [&'a spg_sql::ast::Cte],
    /// The session's `collation_connection`.
    pub(crate) connection: &'a str,
}

/// Each column of `columns`, the result of `sql`, given its origin.
pub(crate) fn fill(columns: &mut [ColumnSchema], sql: &str, engine: &crate::Engine) {
    let dialect = engine.sql_dialect();
    let Ok(Statement::Select(s)) = spg_sql::parser::parse_statement_with(sql, dialect) else {
        return;
    };
    let ctes: Vec<&spg_sql::ast::Cte> = s.ctes.iter().collect();
    let cx = Ctx {
        cat: engine.active_catalog(),
        db: engine.session_param("spg.database").unwrap_or("spg"),
        dialect,
        ctes: &ctes,
        connection: (engine.session_param("collation_connection"))
            .unwrap_or(crate::collate::MYSQL_DEFAULT_CONNECTION_COLLATION),
    };
    if !s.unions.is_empty() {
        return crate::mysql_union::fill(columns, &s, &cx);
    }
    let Some(origins) = of_select(&s, &cx, 0) else {
        return;
    };
    if origins.len() != columns.len() {
        return;
    }
    for (c, (_, o)) in columns.iter_mut().zip(origins) {
        crate::mysql_derived::keep_int_type(c, o.as_ref());
        c.mysql_origin = o.map(Box::new);
    }
    let items = from_items(&s);
    let text = crate::mysql_derived::result::literal_texts(&s, sql, dialect);
    let mut at = 0;
    for (i, item) in s.items.iter().enumerate() {
        at += match item {
            SelectItem::Expr {
                expr: Expr::Column(c),
                ..
            } => {
                // what a derived table or a view computes keeps its MySQL type outside
                if let Some((e, inner)) = crate::mysql_derived::computed(c, &s, &cx, 0) {
                    crate::mysql_derived::result::column(&e, &inner, &cx, &mut columns[at], false);
                } else if crate::mysql_derived::grouped(&s) {
                    // a grouped query reads its keys back, as NOT NULL as their columns
                    columns[at].nullable = !crate::mysql_not_null::column_not_null(c, &s, &cx, 0);
                }
                1
            }
            SelectItem::Expr { expr, .. } => {
                crate::mysql_derived::result::column(expr, &s, &cx, &mut columns[at], true);
                crate::mysql_derived::result::written_len(expr, text(i), &mut columns[at]);
                1
            }
            SelectItem::Wildcard => {
                (items.iter()).fold(0, |n, t| n + starred(t, &s, &cx, &mut columns[at + n..]))
            }
            SelectItem::QualifiedWildcard(q) => {
                (items.iter().find(|t| shown(t).eq_ignore_ascii_case(q)))
                    .map_or(0, |t| starred(t, &s, &cx, &mut columns[at..]))
            }
        };
    }
}

/// The columns `t` gives a `*` or `t.*`, the first of `columns`: a regexp
/// call a derived table, a WITH query or a view computes keeps its MySQL
/// type, as one read by name does. How many columns it gives.
fn starred(t: &TableRef, s: &SelectStatement, cx: &Ctx<'_>, columns: &mut [ColumnSchema]) -> usize {
    let names = columns_of(t, cx, 0).unwrap_or_default();
    for ((name, _), c) in names.iter().zip(columns.iter_mut()) {
        let named = ColumnName::qualified(shown(t), name.as_str());
        if let Some((e, inner)) = crate::mysql_derived::computed(&named, s, cx, 0)
            && let Expr::FunctionCall { name, args, .. } = &e
            && crate::mysql_derived::regexp_shape::of_item(name, args, &inner, cx, |s| s.wire())
                .is_some()
        {
            crate::mysql_derived::result::column(&e, &inner, cx, c, false);
        }
    }
    names.len()
}

pub(crate) fn from_items(s: &SelectStatement) -> Vec<&TableRef> {
    (s.from.iter())
        .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)))
        .collect()
}

pub(crate) type Named = (String, Option<MysqlOrigin>);

/// Per output column of one plain SELECT, its name and origin.
pub(crate) fn of_select(s: &SelectStatement, cx: &Ctx<'_>, depth: usize) -> Option<Vec<Named>> {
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
pub(crate) fn column(
    c: &ColumnName,
    items: &[&TableRef],
    cx: &Ctx<'_>,
    depth: usize,
) -> Option<MysqlOrigin> {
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
pub(crate) fn columns_of(t: &TableRef, cx: &Ctx<'_>, depth: usize) -> Option<Vec<Named>> {
    let (cat, db) = (cx.cat, cx.db);
    // a derived table or a WITH query names itself; its columns' sources stay
    // theirs, and one it computes is its own, of no source table
    let body = match &t.lateral_subquery {
        Some(sub) => Some((**sub).clone()),
        None => crate::mysql_derived::cte_body(t, cx),
    };
    if let Some(body) = body {
        let alias = String::from(shown(t));
        let cols = of_select(&body, cx, depth + 1)?;
        let into = |n: &str, o: Option<MysqlOrigin>| match o {
            Some(o) => MysqlOrigin {
                table: alias.clone(),
                ..o
            },
            None => MysqlOrigin {
                db: String::new(),
                table: alias.clone(),
                org_table: String::new(),
                org_name: String::from(n),
                flags: 0,
                int_width: None,
                decimal: None,
                members: None,
                zerofill: None,
            },
        };
        return Some(
            cols.into_iter()
                .map(|(n, o)| (n.clone(), Some(into(&n, o))))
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
        // `dv.t` is in database `dv`, whichever the session is in
        let named_db = spg_sql::namespace::database_of(&t.name).filter(|d| !d.is_empty());
        let cols = &table.schema().columns;
        let keys = crate::show::column_keys(cat, table);
        return Some(
            (cols.iter().enumerate())
                .map(|(pos, col)| {
                    let origin = MysqlOrigin {
                        db: String::from(named_db.unwrap_or(db)),
                        table: String::from(shown(t)),
                        org_table: org_table.clone(),
                        org_name: col.name.clone(),
                        flags: key_flags(keys[pos], col),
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
                        members: col.mysql_members(),
                        zerofill: crate::show::column_text::zerofill(col),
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
                    decimal: o.as_ref().and_then(|o| o.decimal),
                    zerofill: o.as_ref().and_then(|o| o.zerofill),
                    members: o.and_then(|o| o.members),
                };
                (col.name, Some(origin))
            })
            .collect(),
    )
}

/// A table column's MySQL key flags.
fn key_flags(key: ColumnKey, col: &ColumnSchema) -> u16 {
    let mut flags = match key.leads {
        Leads::Primary => PRI_KEY,
        Leads::Unique => UNIQUE_KEY,
        Leads::Multiple => MULTIPLE_KEY,
        Leads::None => 0,
    };
    if key.part {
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
