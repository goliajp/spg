//! A function that writes, called in FROM: run once before the statement,
//! as PostgreSQL 18.6 calls it once, and read as the rows it returned, the
//! one row of its value when it returns no set.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CallSyntax, Expr, Literal, SelectItem, SelectStatement, UnionKind};
use spg_storage::{FunctionDef, Value};

use super::sql_bodies::as_plpgsql_setof;
use crate::{Engine, EngineError, triggers};

impl Engine {
    /// Each such FROM item of `s` made the rows it returned. A call whose
    /// arguments read an earlier item's columns is left as it is.
    pub(super) fn resolve_writing_from_items(
        &mut self,
        s: &mut SelectStatement,
    ) -> Result<(), EngineError> {
        let Some(from) = s.from.as_mut() else {
            return Ok(());
        };
        let items =
            core::iter::once(&mut from.primary).chain(from.joins.iter_mut().map(|j| &mut j.table));
        for t in items {
            let Some((name, args)) = t.table_fn_call.as_deref().cloned() else {
                continue;
            };
            let cat = self.active_catalog();
            let writes = cat
                .functions_on_path(&name)
                .iter()
                .any(|f| super::writes_in(cat, f) || as_plpgsql_setof(f).is_some());
            if !writes {
                continue;
            }
            let bare = String::from(spg_sql::namespace::bare_of(&name));
            let column = t.alias.clone().unwrap_or_else(|| bare.clone());
            let table = if self.returns_a_set(&name) {
                let Some((def, rows)) = self.writing_set(&name, &args)? else {
                    continue;
                };
                let names = crate::select::returns_table_columns(&def.returns).map_or_else(
                    || alloc::vec![column],
                    |c| c.into_iter().map(|c| c.name).collect(),
                );
                rows_table(&names, rows)?
            } else {
                let call = Expr::FunctionCall {
                    syntax: CallSyntax::Written,
                    name,
                    args,
                };
                let Some(value) = self.writing_call_value(&call, &[])? else {
                    continue;
                };
                row_select(alloc::vec![value], Some(&[column]))
            };
            t.table_fn_call = None;
            t.lateral_subquery = Some(Box::new(table));
        }
        Ok(())
    }

    /// A call in a list of a set-returning function that writes: run now,
    /// and made `unnest` of the values it returned, the rows PostgreSQL 18.6
    /// expands it to (a `TABLE (…)` function's rows as records). `None` for
    /// any other call.
    pub(super) fn writing_set_call(&mut self, call: &Expr) -> Result<Option<Expr>, EngineError> {
        let Expr::FunctionCall { name, args, .. } = call else {
            return Ok(None);
        };
        let cat = self.active_catalog();
        // `Some(None)` for a TABLE function, `Some(Some(t))` for SETOF of base type t
        let shape = |f: &&FunctionDef| {
            let declared = f.returns.trim();
            if crate::select::returns_table_columns(declared).is_some() {
                return Some(None);
            }
            let elem = declared
                .get(..6)
                .filter(|h| h.eq_ignore_ascii_case("setof "));
            elem.map(|_| String::from(declared[6..].trim()))
                .filter(|t| {
                    crate::plpgsql::row_type(cat, t).is_none() && !t.eq_ignore_ascii_case("record")
                })
                .map(Some)
        };
        let Some(elem) = cat.functions_on_path(name).iter().find_map(|f| shape(f)) else {
            return Ok(None);
        };
        let Some((_, rows)) = self.writing_set(name, args)? else {
            return Ok(None);
        };
        let mut cells = Vec::with_capacity(rows.len());
        for row in rows {
            let mut fields = row
                .into_iter()
                .map(super::value_expr)
                .collect::<Result<Vec<_>, _>>()?;
            cells.push(match elem {
                Some(_) => fields.swap_remove(0),
                None => Expr::FunctionCall {
                    syntax: CallSyntax::Written,
                    name: String::from("row"),
                    args: fields,
                },
            });
        }
        let array = match elem {
            Some(elem) => Expr::Cast {
                expr: Box::new(Expr::Array(cells)),
                target: spg_sql::ast::CastTarget::Named(alloc::format!("{elem}[]")),
            },
            None => Expr::Array(cells),
        };
        Ok(Some(Expr::FunctionCall {
            syntax: CallSyntax::Catalog,
            name: String::from("unnest"),
            args: alloc::vec![array],
        }))
    }

    /// `(f(…)).field` of a `TABLE (…)` function that writes: run now, and
    /// made `unnest` of that column of the rows it returned, as PostgreSQL
    /// 18.6 expands it. `None` for any other expression.
    pub(super) fn writing_set_field(&mut self, e: &Expr) -> Result<Option<Expr>, EngineError> {
        let Expr::FieldAccess { base, field } = e else {
            return Ok(None);
        };
        let Expr::FunctionCall { name, args, .. } = &**base else {
            return Ok(None);
        };
        let cat = self.active_catalog();
        let defs = cat.functions_on_path(name);
        let writes = defs
            .iter()
            .any(|f| super::writes_in(cat, f) || as_plpgsql_setof(f).is_some());
        let columns = defs
            .iter()
            .find_map(|f| crate::select::returns_table_columns(&f.returns));
        let Some(columns) = columns.filter(|_| writes) else {
            return Ok(None);
        };
        let Some(at) = columns
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(field))
        else {
            return Ok(None);
        };
        let ty = crate::conversions::pg_type_name_for_error(columns[at].ty);
        let Some((_, rows)) = self.writing_set(name, args)? else {
            return Ok(None);
        };
        let cell = |row: Vec<Value<'static>>| {
            super::value_expr(row.into_iter().nth(at).unwrap_or(Value::Null))
        };
        let cells = rows.into_iter().map(cell).collect::<Result<_, _>>()?;
        let array = Expr::Cast {
            expr: Box::new(Expr::Array(cells)),
            target: spg_sql::ast::CastTarget::Named(alloc::format!("{ty}[]")),
        };
        Ok(Some(Expr::FunctionCall {
            syntax: CallSyntax::Catalog,
            name: String::from("unnest"),
            args: alloc::vec![array],
        }))
    }

    /// The rows the set-returning function `name` that writes returns for
    /// `args`, run now with the engine writable; `None` when an argument
    /// reads a column, or the one they choose does not write.
    fn writing_set(
        &mut self,
        name: &str,
        args: &[Expr],
    ) -> Result<Option<(FunctionDef, Vec<Vec<Value<'static>>>)>, EngineError> {
        let mut columns = Vec::new();
        for a in args {
            crate::explain::collect_column_refs(a, &mut columns);
        }
        if !columns.is_empty() {
            return Ok(None);
        }
        let mut values = Vec::with_capacity(args.len());
        for a in args {
            values.push(self.value_of(a.clone(), &[])?);
        }
        let def = self.called_function(name, (args, &[]), &values)?;
        let def = match super::sql_bodies::as_plpgsql_setof_reading(
            def,
            crate::fn_body::reading::Path::Session(self),
        ) {
            Some(d) => d,
            None if super::writes_in(self.active_catalog(), def) => def.clone(),
            // another of the name writes, not this one
            None => return Ok(None),
        };
        let mut block = crate::plpgsql::with_arguments(
            &def,
            values.clone(),
            crate::fn_body::reading::Path::Session(self),
        )?;
        self.with_session_facts(Some(&def), &mut block);
        let sink = core::cell::RefCell::new(Vec::new());
        self.ran_writing_call = true;
        let routine = crate::plpgsql::routine_label(&def);
        let _stored = crate::replay_mode::running_stored(def.older_release);
        self.run_plpgsql_live((&routine, true), |h| {
            h.trace.body_of(&def);
            let source = triggers::moved_path::Source::Wrapped(def.body.trim_end());
            h.trace.reads(source, &block);
            triggers::call_plpgsql_scalar_live(
                &def.name,
                &block,
                (&[], &values),
                h.dts,
                Some(h.select_into),
                Some(h.for_query),
                Some(&sink),
                Some(h.notices),
                (Some((h.write, h.savepoint)), Some(h.trace)),
            )
        })?;
        Ok(Some((def, sink.into_inner())))
    }
}

/// `rows` as a query answering them under `names`; no row at all, a query
/// answering none.
fn rows_table(
    names: &[String],
    rows: Vec<Vec<Value<'static>>>,
) -> Result<SelectStatement, EngineError> {
    let mut branches = Vec::with_capacity(rows.len());
    for row in rows {
        let cells = row
            .into_iter()
            .map(super::value_expr)
            .collect::<Result<_, _>>()?;
        branches.push(row_select(cells, None));
    }
    let mut branches = branches.into_iter();
    let Some(mut first) = branches.next() else {
        let nulls = names.iter().map(|_| Expr::Literal(Literal::Null)).collect();
        let mut none = row_select(nulls, Some(names));
        none.where_ = Some(Expr::Literal(Literal::Bool(false)));
        return Ok(none);
    };
    for (item, name) in first.items.iter_mut().zip(names) {
        if let SelectItem::Expr { alias, .. } = item {
            *alias = Some(name.clone());
        }
    }
    first.unions = branches.map(|b| (UnionKind::All, b)).collect();
    Ok(first)
}

/// A query of one row of `cells`, named `names` when given.
fn row_select(cells: Vec<Expr>, names: Option<&[String]>) -> SelectStatement {
    let name = |i: usize| names.and_then(|n| n.get(i).cloned());
    let items = (cells.into_iter().enumerate())
        .map(|(i, expr)| SelectItem::Expr {
            expr,
            alias: name(i),
        })
        .collect();
    SelectStatement {
        items,
        ..SelectStatement::default()
    }
}
