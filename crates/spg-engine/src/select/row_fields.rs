//! `(x).*` of a value of a composite type: a column, a domain over one, a
//! cast to one, or a function's result. PostgreSQL 18.6 expands it into one
//! column per field, named after the field; a function's fields then run as
//! target-list calls, so its rows line up with any other set beside them.

use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, SelectItem, SelectStatement};

use crate::{Engine, EngineError};

impl Engine {
    /// Every `(x).*` of a composite value in `s`, its subqueries, CTEs and
    /// set operations, as the value's fields.
    pub(crate) fn expand_row_fields(&self, s: &mut SelectStatement) {
        let row_of = |e: &Expr| match e {
            Expr::FunctionCall { name, args, .. } if name == "__record_expand" => {
                args.first().cloned()
            }
            _ => None,
        };
        let marked = s.items.iter().any(|i| {
            matches!(i, SelectItem::Expr { expr: Expr::FunctionCall { name, .. }, .. } if name == "__record_expand")
        });
        let items = if marked {
            core::mem::take(&mut s.items)
        } else {
            Vec::new()
        };
        for item in items {
            let row = match &item {
                SelectItem::Expr { expr, .. } => row_of(expr),
                _ => None,
            };
            match row.and_then(|row| self.row_fields_of(&row, s).ok()) {
                Some(fields) => s.items.extend(fields),
                None => s.items.push(item),
            }
        }
        for cte in &mut s.ctes {
            if let spg_sql::ast::CteBody::Select(q) = &mut cte.body {
                self.expand_row_fields(q);
            }
        }
        if let Some(from) = &mut s.from {
            let tables = core::iter::once(&mut from.primary)
                .chain(from.joins.iter_mut().map(|j| &mut j.table));
            for t in tables {
                if let Some(q) = t.lateral_subquery.as_deref_mut() {
                    self.expand_row_fields(q);
                }
            }
        }
        for (_, q) in &mut s.unions {
            self.expand_row_fields(q);
        }
    }

    /// `s` with its `(x).*` items as the value's fields, when it has one: a
    /// statement a routine runs reaches the read core without the pre-pass.
    pub(crate) fn row_fields_expanded(&self, s: &SelectStatement) -> Option<SelectStatement> {
        let marked = |i: &SelectItem| matches!(i, SelectItem::Expr { expr: Expr::FunctionCall { name, .. }, .. } if name == "__record_expand");
        if !s.items.iter().any(marked) {
            return None;
        }
        let mut out = s.clone();
        self.expand_row_fields(&mut out);
        (!out.items.iter().any(marked)).then_some(out)
    }

    /// `row`'s fields as select items, refused when `row` is of no
    /// composite type.
    pub(crate) fn row_fields_of(
        &self,
        row: &Expr,
        stmt: &SelectStatement,
    ) -> Result<Vec<SelectItem>, EngineError> {
        let item = |expr: Expr, alias: &str| SelectItem::Expr {
            expr,
            alias: Some(alias.into()),
        };
        if let Expr::FunctionCall { name, args, .. } = row {
            let field = |f: alloc::string::String| Expr::FieldAccess {
                base: alloc::boxed::Box::new(row.clone()),
                field: f,
            };
            // a call of no record type stays marked, to be refused
            let cols =
                crate::table_fn_shape::record_columns(name, args, self.active_catalog(), &[])
                    .ok_or_else(|| EngineError::Unsupported("not a record".into()))?;
            let fields = cols
                .into_iter()
                .map(|c| item(field(c.name.clone()), &c.name));
            return Ok(fields.collect());
        }
        let cat = self.active_catalog();
        let named = match row {
            Expr::Column(c) => super::from_columns(cat, stmt)
                .iter()
                .find(|col| col.name.eq_ignore_ascii_case(&c.name))
                .and_then(|col| col.user_composite_type.clone())
                .or_else(|| derived_row_type(cat, stmt, &c.name)),
            Expr::Cast {
                target: CastTarget::Named(t),
                ..
            } => cat.user_type_key(t).map(|k| {
                cat.domain_composite_base(&k)
                    .map_or(k.clone(), alloc::string::String::from)
            }),
            _ => None,
        };
        // a derived table or a renamed relation, `(t).*` as `t.*` lists it
        if let (None, Expr::Column(c)) = (&named, row)
            && c.qualifier.is_none()
            && names_an_item(stmt, &c.name)
            && !item_column(cat, stmt, &c.name)
        {
            return Ok(alloc::vec![SelectItem::QualifiedWildcard(c.name.clone())]);
        }
        let Some(def) = named
            .as_deref()
            .and_then(|n| crate::plpgsql::row_types::composite_def(cat, n))
        else {
            return Err(EngineError::Unsupported(
                "(<expr>).* expands a function's record — it needs a function call".into(),
            ));
        };
        Ok(def
            .fields
            .iter()
            .map(|(field, _)| SelectItem::Expr {
                expr: Expr::FieldAccess {
                    base: alloc::boxed::Box::new(row.clone()),
                    field: field.clone(),
                },
                alias: Some(field.clone()),
            })
            .collect())
    }
}

/// Whether `name` is what one of `stmt`'s FROM items is called.
fn names_an_item(stmt: &SelectStatement, name: &str) -> bool {
    let Some(from) = stmt.from.as_ref() else {
        return false;
    };
    let mut items = core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table));
    items.any(|t| {
        t.alias
            .as_deref()
            .unwrap_or(spg_sql::namespace::bare_of(&t.name))
            .eq_ignore_ascii_case(name)
    })
}

/// Whether a column of `stmt`'s FROM items, as far as they are known, is
/// called `name`.
fn item_column(cat: &spg_storage::Catalog, stmt: &SelectStatement, name: &str) -> bool {
    let Some(from) = stmt.from.as_ref() else {
        return false;
    };
    let ctes: Vec<&spg_sql::ast::Cte> = stmt.ctes.iter().collect();
    let typing = crate::describe::Typing::Static;
    let items = core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table));
    items
        .filter_map(|t| crate::describe::relation_columns(t, cat, typing, &ctes, 0))
        .flatten()
        .any(|col| col.name.eq_ignore_ascii_case(name))
}

/// The row type `name` stands for in `stmt`'s FROM: a relation it names as
/// a whole row, or the whole row a derived table or CTE column holds.
fn derived_row_type(
    cat: &spg_storage::Catalog,
    stmt: &SelectStatement,
    name: &str,
) -> Option<alloc::string::String> {
    let from = stmt.from.as_ref()?;
    let items = || core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table));
    let named = items().find(|t| {
        let shown = t
            .alias
            .as_deref()
            .unwrap_or(spg_sql::namespace::bare_of(&t.name));
        shown.eq_ignore_ascii_case(name) && crate::qualify::is_plain_relation_ref(t)
    });
    if let Some(t) = named {
        // a system catalog is read under the name it is materialised as
        let system = t
            .name
            .strip_prefix("__spg_")
            .filter(|_| cat.get(&t.name).is_none());
        return Some(alloc::string::String::from(system.unwrap_or(&t.name)));
    }
    let ctes: Vec<&spg_sql::ast::Cte> = stmt.ctes.iter().collect();
    let typing = crate::describe::Typing::Static;
    items()
        .filter_map(|t| crate::describe::relation_columns(t, cat, typing, &ctes, 0))
        .flatten()
        .find(|col| col.name.eq_ignore_ascii_case(name))?
        .user_composite_type
}
