//! The column names a FROM supplies, item by item, so that one item whose
//! columns cannot be listed leaves those beside it known, and where a
//! reference in a nested statement resolves by them.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Cte, CteBody, Expr, SelectItem, SelectStatement, TableRef};
use spg_sql::namespace::bare_of;
use spg_storage::Catalog;

/// What every name is read against.
#[derive(Clone, Copy)]
pub(crate) struct Names<'a> {
    pub(crate) catalog: &'a Catalog,
    // MySQL compares column names without case, and names an expression as written
    pub(crate) mysql: bool,
}

/// Column names in order, `all` of them when none is missing.
#[derive(Clone, Default)]
pub(crate) struct Columns {
    list: Vec<String>,
    all: bool,
}

/// One FROM item: the name it answers to and its columns.
pub(crate) struct Item {
    pub(crate) name: String,
    columns: Columns,
    stored: bool,
}

/// The WITH queries a statement can name, with their columns: its own
/// first, then those of the statements around it.
#[derive(Clone, Copy)]
pub(crate) struct With<'s> {
    pub(crate) queries: &'s [(String, Columns)],
    pub(crate) outer: Option<&'s With<'s>>,
}

impl With<'_> {
    fn columns(&self, name: &str) -> Option<&Columns> {
        core::iter::successors(Some(self), |w| w.outer)
            .flat_map(|w| w.queries)
            .find_map(|(n, columns)| (n == name).then_some(columns))
    }
}

/// The FROM scopes a reference stands in, innermost first.
pub(crate) struct Level<'s> {
    pub(crate) from: &'s [Item],
    pub(crate) outer: Option<&'s Level<'s>>,
}

/// Where a statement stands: the columns and the WITH queries it can name.
#[derive(Clone, Copy, Default)]
pub(crate) struct Place<'s> {
    pub(crate) level: Option<&'s Level<'s>>,
    pub(crate) with: Option<&'s With<'s>>,
}

impl Place<'_> {
    /// Whether a scope here is known to supply `c`.
    pub(crate) fn supplies(&self, names: Names<'_>, c: &ColumnName) -> bool {
        core::iter::successors(self.level, |l| l.outer).any(|l| names.supplied(c, l.from))
    }

    /// The same, or could: a column of it cannot be listed.
    pub(crate) fn may_supply(&self, names: Names<'_>, c: &ColumnName) -> bool {
        let mut levels = core::iter::successors(self.level, |l| l.outer);
        self.supplies(names, c)
            || c.qualifier.is_none() && levels.any(|l| l.from.iter().any(|i| !i.columns.all))
    }
}

impl<'a> Names<'a> {
    pub(crate) const fn postgres(catalog: &'a Catalog) -> Self {
        let mysql = false;
        Self { catalog, mysql }
    }
}

impl Names<'_> {
    pub(crate) fn same(&self, a: &str, b: &str) -> bool {
        if self.mysql {
            a.eq_ignore_ascii_case(b)
        } else {
            a == b
        }
    }

    /// Whether one of `items` supplies `c`.
    pub(crate) fn supplied(&self, c: &ColumnName, items: &[Item]) -> bool {
        match &c.qualifier {
            Some(q) => (items.iter()).any(|i| self.same(&i.name, bare_of(q))),
            None => items.iter().any(|i| {
                i.columns.list.iter().any(|n| self.same(n, &c.name))
                    || i.stored && crate::select::SYSTEM_COLUMNS.contains(&c.name.as_str())
            }),
        }
    }

    /// The name a select list gives `e` without an alias.
    pub(crate) fn output(&self, e: &Expr) -> String {
        output(e, self.mysql)
    }

    /// The names `items` give of their own; a column's is its own name.
    pub(crate) fn outputs(&self, items: &[SelectItem]) -> Item {
        let list = items.iter().filter_map(|i| match i {
            SelectItem::Expr { alias: Some(a), .. } => Some(a.clone()),
            SelectItem::Expr { expr, .. } if !matches!(expr, Expr::Column(_)) => {
                Some(self.output(expr))
            }
            _ => None,
        });
        Item {
            name: String::new(),
            columns: Columns {
                list: list.collect(),
                all: true,
            },
            stored: false,
        }
    }

    /// Every name the FROM and the aliases of `s` supply, or `None` when one
    /// cannot be listed.
    pub(crate) fn all_of(&self, s: &SelectStatement) -> Option<BTreeSet<String>> {
        let queries = &self.with(&s.ctes, None);
        let outer = None;
        let mut out: BTreeSet<String> = self.outputs(&s.items).columns.list.into_iter().collect();
        for t in tables(s) {
            let item = self.item(t, Some(&With { queries, outer }));
            if !item.columns.all {
                return None;
            }
            out.extend(item.columns.list);
            if item.stored {
                out.extend(crate::select::SYSTEM_COLUMNS.map(String::from));
            }
        }
        Some(out)
    }

    /// The queries of one WITH clause with their columns. A RECURSIVE one
    /// may name those after it, so it takes as many passes as queries.
    pub(crate) fn with(&self, ctes: &[Cte], outer: Option<&With<'_>>) -> Vec<(String, Columns)> {
        let mut out: Vec<(String, Columns)> = Vec::new();
        let recursive = ctes.iter().any(|c| c.recursive);
        for pass in 0..if recursive { ctes.len() } else { 1 } {
            for (i, cte) in ctes.iter().enumerate() {
                let queries = out.as_slice();
                let columns = self.cte(cte, &With { queries, outer });
                if pass == 0 {
                    out.push((cte.name.clone(), columns));
                } else {
                    out[i].1 = columns;
                }
            }
        }
        out
    }

    fn cte(&self, cte: &Cte, with: &With<'_>) -> Columns {
        let columns = match &cte.body {
            CteBody::Select(body) => self.select(body, Some(with)),
            _ => {
                let named = TableRef {
                    name: cte.name.clone(),
                    ..Default::default()
                };
                self.described(&named, &[cte])
            }
        };
        renamed(columns, &cte.column_overrides)
    }

    /// The columns `s` puts out.
    fn select(&self, s: &SelectStatement, outer: Option<&With<'_>>) -> Columns {
        let queries = &self.with(&s.ctes, outer);
        let with = Some(&With { queries, outer });
        let mut from = Vec::new();
        if (s.items.iter()).any(|i| !matches!(i, SelectItem::Expr { .. })) {
            from.extend(tables(s).map(|t| self.item(t, with)));
        }
        let mut list = Vec::new();
        let mut all = !s.items.is_empty();
        for i in &s.items {
            let star = match i {
                SelectItem::Expr { alias: Some(a), .. } => {
                    list.push(a.clone());
                    continue;
                }
                SelectItem::Expr { expr, .. } => {
                    list.push(self.output(expr));
                    continue;
                }
                SelectItem::Wildcard => None,
                SelectItem::QualifiedWildcard(q) => Some(q),
            };
            let of = |f: &&Item| star.is_none_or(|q| f.name.eq_ignore_ascii_case(q));
            let mut read = from.iter().filter(of).peekable();
            all &= read.peek().is_some();
            for f in read {
                list.extend_from_slice(&f.columns.list);
                all &= f.columns.all;
            }
        }
        Columns { list, all }
    }

    pub(crate) fn item(&self, t: &TableRef, with: Option<&With<'_>>) -> Item {
        let query = with
            .filter(|_| !t.qualified && t.names_a_relation())
            .and_then(|w| w.columns(&t.name));
        let mut stored = false;
        let columns = if let Some(body) = &t.lateral_subquery {
            self.select(body, with)
        } else if let Some(columns) = query {
            columns.clone()
        } else if let Some(table) = self.catalog.get_written(&t.name, t.qualified) {
            stored = true;
            let columns = table.schema().columns.iter();
            Columns {
                list: columns.map(|c| c.name.clone()).collect(),
                all: true,
            }
        } else {
            self.described(t, &[])
        };
        Item {
            name: t.alias.clone().unwrap_or_else(|| bare_of(&t.name).into()),
            columns: renamed(columns, &t.unnest_column_aliases),
            stored,
        }
    }

    fn described(&self, t: &TableRef, ctes: &[&Cte]) -> Columns {
        // without its alias list, which names only the first columns
        let bare = TableRef {
            unnest_column_aliases: Vec::new(),
            ..t.clone()
        };
        if let Some(columns) = crate::table_fn_shape::item_columns_in(self.catalog, &bare) {
            return Columns {
                list: columns,
                all: true,
            };
        }
        let typing = crate::describe_sample::Typing::Static;
        let columns = crate::describe::relation_columns(t, self.catalog, typing, ctes, 0);
        Columns {
            all: columns.is_some(),
            list: columns.into_iter().flatten().map(|c| c.name).collect(),
        }
    }
}

pub(crate) fn output(e: &Expr, mysql: bool) -> String {
    match e {
        Expr::Column(c) => c.name.clone(),
        e => crate::select::default_output_name(e, mysql),
    }
}

impl crate::Engine {
    pub(crate) fn scope_names(&self) -> Names<'_> {
        Names {
            catalog: self.active_catalog(),
            mysql: self.sess().speaks_mysql,
        }
    }
}

pub(crate) fn tables(s: &SelectStatement) -> impl Iterator<Item = &TableRef> {
    let from = s.from.iter();
    from.flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)))
}

// an alias list renames by position, and names those that could not be listed
fn renamed(mut columns: Columns, names: &[String]) -> Columns {
    let listed = names.len().min(columns.list.len());
    columns.list[..listed].clone_from_slice(&names[..listed]);
    columns.list.extend_from_slice(&names[listed..]);
    columns
}
