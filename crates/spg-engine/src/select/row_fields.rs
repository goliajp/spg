//! `(x).*` of a value of a composite type: a column, a domain over one, or
//! a cast to one. PostgreSQL 18.6 expands it into one column per field,
//! named after the field; a function's record is expanded where the select
//! runs.

use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, SelectItem, SelectStatement};

use crate::{Engine, EngineError};

impl Engine {
    /// Every `(x).*` of a composite value in `s`, its subqueries, CTEs and
    /// set operations, as the value's fields.
    pub(crate) fn expand_row_fields(&self, s: &mut SelectStatement) {
        let row_of = |e: &Expr| match e {
            Expr::FunctionCall { name, args, .. } if name == "__record_expand" => args
                .first()
                .filter(|a| !matches!(a, Expr::FunctionCall { .. }))
                .cloned(),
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

    /// `row`'s fields as select items, refused when `row` is of no
    /// composite type.
    pub(crate) fn row_fields_of(
        &self,
        row: &Expr,
        stmt: &SelectStatement,
    ) -> Result<Vec<SelectItem>, EngineError> {
        let cat = self.active_catalog();
        let named = match row {
            Expr::Column(c) => super::from_columns(cat, stmt)
                .iter()
                .find(|col| col.name.eq_ignore_ascii_case(&c.name))
                .and_then(|col| col.user_composite_type.clone()),
            Expr::Cast {
                target: CastTarget::Named(t),
                ..
            } => cat.user_type_key(t).map(|k| {
                cat.domain_composite_base(&k)
                    .map_or(k.clone(), alloc::string::String::from)
            }),
            _ => None,
        };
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
