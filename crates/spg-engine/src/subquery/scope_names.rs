//! The column names a statement's own FROM scope makes visible, as
//! written: an unquoted `v` never names a quoted `"V"`.

use alloc::collections::BTreeSet;
use alloc::string::String;

use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, SelectStatement, TableRef};
use spg_sql::namespace::bare_of;

/// A statement's own scope: the column names it supplies, when they are
/// known, and the names of its FROM items, which hide an outer item of
/// the same name (`(select t.v from u t)` reads `u`'s `v`).
#[derive(Clone)]
pub(crate) struct Scope {
    pub(crate) names: Option<BTreeSet<String>>,
    items: Vec<String>,
}

impl Scope {
    pub(crate) fn of(s: &SelectStatement, cat: &spg_storage::Catalog) -> Self {
        let items = s
            .from
            .iter()
            .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)))
            .map(|t| t.alias.clone().unwrap_or_else(|| bare_of(&t.name).into()))
            .collect();
        Self {
            names: inner_scope_column_names(s, cat),
            items,
        }
    }

    /// The scope of one item known by `item`, with the columns `names`.
    pub(crate) fn of_item(item: String, names: BTreeSet<String>) -> Self {
        Self {
            names: Some(names),
            items: alloc::vec![item],
        }
    }

    pub(crate) fn items(&self) -> impl Iterator<Item = &String> {
        self.items.iter()
    }

    pub(crate) fn hides(&self, qualifier: &str) -> bool {
        let q = bare_of(qualifier);
        self.items.iter().any(|i| i.eq_ignore_ascii_case(q))
    }
}

/// The column names this statement's own FROM scope makes visible, or
/// `None` when they cannot all be determined. A bare name resolves
/// innermost first, so a name in both scopes is the inner one's: the set
/// has to be complete to decide anything. A FROM entry whose columns
/// this cannot enumerate (a view, a set-returning function, a WITH query
/// of an enclosing statement) makes the answer `None`, and a `None`
/// leaves bare names alone: naming an inner column as outer would splice
/// the wrong row's value in, which is silently wrong.
pub(crate) fn inner_scope_column_names(
    s: &SelectStatement,
    cat: &spg_storage::Catalog,
) -> Option<BTreeSet<String>> {
    fn add_table(t: &TableRef, cat: &spg_storage::Catalog, names: &mut BTreeSet<String>) -> bool {
        if t.xml_table.is_some() {
            let Ok(cols) = crate::select::xml_table::schema(t, Some(cat)) else {
                return false;
            };
            names.extend(cols.into_iter().map(|c| c.name));
            return true;
        }
        if let Some(body) = &t.lateral_subquery {
            // A derived body publishes its own items; a `*` among them
            // republishes whatever it selected from, so recurse.
            //
            // A body with NO items is a VALUES list, whose column names
            // live in the alias rather than the statement — unknowable
            // here, and an empty set would read as "the inner scope
            // supplies nothing", which is the opposite of the truth.
            if body.items.is_empty() {
                return false;
            }
            // `( … ) s(q)` renames the first columns
            let renamed = t.unnest_column_aliases.len();
            if body
                .items
                .iter()
                .take(renamed)
                .any(|i| !matches!(i, SelectItem::Expr { .. }))
            {
                return false;
            }
            names.extend(t.unnest_column_aliases.iter().cloned());
            for item in body.items.iter().skip(renamed) {
                match item {
                    SelectItem::Expr { alias: Some(a), .. } => {
                        names.insert(a.clone());
                    }
                    SelectItem::Expr {
                        expr: Expr::Column(c),
                        ..
                    } => {
                        names.insert(c.name.clone());
                    }
                    SelectItem::Wildcard | SelectItem::QualifiedWildcard(_) => {
                        let Some(inner) = inner_scope_column_names(body, cat) else {
                            return false;
                        };
                        names.extend(inner);
                    }
                    SelectItem::Expr { .. } => return false,
                }
            }
            return true;
        }
        // 7.38.1 S5.1 — a FROM-position table function's output
        // columns ARE knowable: the explicit alias column list wins,
        // and the builtins with a fixed shape publish it (pg_dump's
        // per-attribute pass needs `option_name` recognised as INNER
        // so the bare outer `attfdwoptions` next to it gets spliced).
        if let Some(call) = &t.table_fn_call {
            if !t.unnest_column_aliases.is_empty() {
                for c in &t.unnest_column_aliases {
                    names.insert(c.clone());
                }
                return true;
            }
            if call.0.eq_ignore_ascii_case("pg_options_to_table") {
                names.insert("option_name".into());
                names.insert("option_value".into());
                return true;
            }
            return false;
        }
        // `unnest(…)` / `generate_series(…)` publish their column list, else
        // one column named by the alias, else by the function
        if t.unnest_expr.is_some() || t.generate_series_args.is_some() {
            if t.unnest_column_aliases.is_empty() {
                let fallback = if t.generate_series_args.is_some() {
                    "generate_series"
                } else if t.name.is_empty() {
                    "unnest"
                } else {
                    t.name.as_str()
                };
                names.insert(t.alias.as_deref().unwrap_or(fallback).into());
            }
            names.extend(t.unnest_column_aliases.iter().cloned());
            if t.with_ordinality {
                names.insert("ordinality".into());
            }
            return true;
        }
        if t.name.is_empty() {
            return false;
        }
        let Some(tbl) = cat.get_written(&t.name, t.qualified) else {
            // A CTE, a view, or a name this catalog does not hold.
            return false;
        };
        for col in &tbl.schema().columns {
            names.insert(col.name.clone());
        }
        names.extend(crate::select::SYSTEM_COLUMNS.map(String::from));
        true
    }
    let mut names = BTreeSet::new();
    // with no FROM, the statement supplies no column at all
    if let Some(from) = &s.from {
        for t in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
            // a WITH query of this statement's publishes its items, as a
            // derived table does
            let with = s.ctes.iter().find(|c| !t.qualified && c.name == t.name);
            let derived;
            let t = match with.map(|c| (&c.body, c)) {
                Some((spg_sql::ast::CteBody::Select(body), c)) => {
                    derived = TableRef {
                        lateral_subquery: Some(alloc::boxed::Box::new(body.clone())),
                        unnest_column_aliases: if t.unnest_column_aliases.is_empty() {
                            c.column_overrides.clone()
                        } else {
                            t.unnest_column_aliases.clone()
                        },
                        ..Default::default()
                    };
                    &derived
                }
                _ => t,
            };
            if !add_table(t, cat, &mut names) {
                return None;
            }
        }
    }
    // The statement's own output aliases are in scope for ORDER BY /
    // HAVING and must not be mistaken for outer references.
    for item in &s.items {
        if let SelectItem::Expr { alias: Some(a), .. } = item {
            names.insert(a.clone());
        }
    }
    Some(names)
}
