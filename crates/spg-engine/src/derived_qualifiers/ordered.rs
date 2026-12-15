use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, TableRef};

use crate::{Engine, EngineError};

enum Work<'a> {
    Table(&'a TableRef),
    Catalog(&'a spg_storage::Table),
    Name(&'a SelectItem),
    Item(&'a SelectItem, &'a spg_sql::ast::FromClause),
    Finish(&'a TableRef, usize),
}

impl Engine {
    pub(crate) fn ordered_derived_columns(
        &self,
        source: &TableRef,
    ) -> Result<Option<Vec<String>>, EngineError> {
        let mut names = Vec::new();
        let mut pending = alloc::vec![Work::Table(source)];
        while let Some(task) = pending.pop() {
            match task {
                Work::Finish(t, start) => super::apply_derived_aliases(t, &mut names[start..])?,
                Work::Catalog(t) => names.extend(t.schema().columns.iter().map(|c| c.name.clone())),
                Work::Table(t) => {
                    crate::stack_depth::check()?;
                    pending.push(Work::Finish(t, names.len()));
                    if let Some(args) = t
                        .unnest_expr
                        .as_deref()
                        .and_then(crate::select::unnest_zip_args)
                    {
                        let Some(cols) = crate::select::unnest_zip::names(
                            args,
                            self.active_catalog(),
                            t.with_ordinality,
                        ) else {
                            return Ok(None);
                        };
                        names.extend(cols);
                        continue;
                    }
                    let Some(inner) = t
                        .lateral_subquery
                        .as_deref()
                        .filter(|q| q.ctes.is_empty() && t.alias.is_some() && !t.with_ordinality)
                    else {
                        return Ok(None);
                    };
                    for item in inner.items.iter().rev() {
                        match item {
                            SelectItem::Expr {
                                expr: Expr::FunctionCall { name, .. },
                                ..
                            } if name == "__record_expand" => return Ok(None),
                            SelectItem::Expr { .. } => pending.push(Work::Name(item)),
                            SelectItem::Wildcard | SelectItem::QualifiedWildcard(_) => {
                                let Some(from) = inner.from.as_ref().filter(|f| {
                                    !f.joins.iter().any(|j| j.natural || j.using_cols.is_some())
                                }) else {
                                    return Ok(None);
                                };
                                pending.push(Work::Item(item, from));
                            }
                        }
                    }
                }
                Work::Name(item) => {
                    if let SelectItem::Expr { expr, alias } = item {
                        names.push(
                            alias
                                .clone()
                                .unwrap_or_else(|| crate::select::default_output_name(expr, false)),
                        );
                    }
                }
                Work::Item(item, from) => {
                    let qualifier = match item {
                        SelectItem::QualifiedWildcard(q) => Some(q),
                        _ => None,
                    };
                    let mut found = qualifier.is_none();
                    for t in core::iter::once(&from.primary)
                        .chain(from.joins.iter().map(|j| &j.table))
                        .rev()
                    {
                        if qualifier.is_some_and(|q| q != t.alias.as_ref().unwrap_or(&t.name)) {
                            continue;
                        }
                        found = true;
                        if t.names_a_relation() {
                            let Some(table) =
                                self.active_catalog().get_written(&t.name, t.qualified)
                            else {
                                return Ok(None);
                            };
                            pending.push(Work::Catalog(table));
                        } else {
                            pending.push(Work::Table(t));
                        }
                    }
                    if !found {
                        return Ok(None);
                    }
                }
            }
        }
        Ok(Some(names))
    }
}
