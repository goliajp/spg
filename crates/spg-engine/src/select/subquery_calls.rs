//! The calls of a query and of its subqueries, judged before the scan with
//! the columns and whole rows of the queries around them in scope:
//! `(select nosuch(b))` over `FROM fa b` names `fa` as PostgreSQL 18.6 does,
//! where the row, once substituted, has no type left to name.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, Literal, SelectItem, SelectStatement};
use spg_sql::namespace::bare_of;
use spg_storage::{Catalog, ColumnSchema, DataType, Table};

use super::{collect_function_calls, static_arg_type};
use crate::eval::{EvalError, NO_FUNCTION_HINT};
use crate::{Engine, EngineError};

/// Each subquery of `stmt`'s list, WHERE and HAVING, and each LATERAL one
/// of its FROM.
fn subqueries(stmt: &SelectStatement) -> Vec<&SelectStatement> {
    let mut subs: Vec<&SelectStatement> = Vec::new();
    let items = stmt.items.iter().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    });
    for e in items.chain(&stmt.where_).chain(&stmt.having) {
        super::collect_subqueries(e, &mut subs);
    }
    if let Some(from) = &stmt.from {
        let refs = core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table));
        subs.extend(
            refs.filter(|t| t.lateral)
                .filter_map(|t| t.lateral_subquery.as_deref()),
        );
    }
    subs
}

/// What a query's calls may name: the FROM items of the query and of those
/// around it, innermost first.
#[derive(Default)]
struct Around<'c> {
    /// The row type each has as a whole row, by the name it goes by.
    rows: Vec<(String, String)>,
    /// Those a bare name reads: no column has the name.
    bare: Vec<(String, String)>,
    /// The table each reads; `None` for any other item.
    items: Vec<(String, Option<&'c Table>)>,
    cat: Option<&'c Catalog>,
}

impl<'c> Around<'c> {
    /// `self` with the items of `stmt`, a query inside it. A column of any
    /// level takes a bare name before a whole row of any level does.
    fn within(&self, stmt: &SelectStatement, cat: &'c Catalog) -> Self {
        let tables = (stmt.from.iter())
            .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)));
        let mut items: Vec<_> = tables
            .map(|t| {
                let named = t.alias.as_deref().unwrap_or(bare_of(&t.name));
                (String::from(named), cat.get_written(&t.name, t.qualified))
            })
            .collect();
        items.extend(self.items.iter().cloned());
        let mut rows = crate::row_typeof::from_row_types(stmt, cat);
        rows.extend(self.rows.iter().cloned());
        let mut bare = rows.clone();
        bare.retain(|(n, _)| {
            let is = |c: &ColumnSchema| c.name.eq_ignore_ascii_case(n);
            !(items.iter().filter_map(|i| i.1)).any(|t| t.schema().columns.iter().any(is))
        });
        let cat = Some(cat);
        Self {
            rows,
            bare,
            items,
            cat,
        }
    }

    /// The rows a call's arguments may be: `b.*` is the row of `b` whatever
    /// column is named `b`.
    fn rows_for(&self, args: &[Expr]) -> &[(String, String)] {
        let starred = |a: &Expr| matches!(a, Expr::Column(c) if c.token.is_whole_row());
        if args.iter().any(starred) {
            &self.rows
        } else {
            &self.bare
        }
    }

    /// The stored column `c` reads, where no item of unknown columns comes
    /// before it.
    fn column(&self, c: &ColumnName) -> Option<&'c ColumnSchema> {
        // a row a WITH query gives is held there as text
        let held = |t: &Table| {
            self.cat
                .is_some_and(|c| c.is_statement_table(&t.schema().name))
        };
        let find = |t: &'c Table| {
            let col = (t.schema().columns.iter()).find(|s| s.name == c.name)?;
            Some((col.ty != DataType::Text || !held(t)).then_some(col))
        };
        if let Some(q) = &c.qualifier {
            let item = (self.items.iter()).find(|(n, _)| n.eq_ignore_ascii_case(bare_of(q)))?;
            return find(item.1?)?;
        }
        for (_, table) in &self.items {
            if let Some(found) = find((*table)?) {
                return found;
            }
        }
        None
    }

    /// The type of an argument known to be no row.
    fn non_row_type(&self, a: &Expr) -> Option<String> {
        match a {
            Expr::Column(c) if !c.token.is_whole_row() => {
                let col = self.column(c)?;
                if col.user_composite_type.is_some() {
                    return None;
                }
                let user = (col.user_domain_type.as_ref()).or(col.user_enum_type.as_ref());
                Some(user.map_or_else(
                    || crate::conversions::pg_type_name_for_error(col.ty),
                    |t| String::from(bare_of(t)),
                ))
            }
            Expr::Literal(Literal::Integer(_) | Literal::Bool(_)) => static_arg_type(a, &[]),
            _ => None,
        }
    }

    /// A built-in taking only a `record` where a value of another known type
    /// is given: `row_to_json(x)` over an `int` column `x`.
    fn refused_for_no_row(&self, name: &str, args: &[Expr]) -> Option<EngineError> {
        const ONLY_RECORDS: [&str; 5] = [
            "hash_record",
            "hash_record_extended",
            "record_out",
            "record_send",
            "row_to_json",
        ];
        ONLY_RECORDS.binary_search(&name).ok()?;
        self.non_row_type(args.first()?)?;
        let types: Option<Vec<String>> = (args.iter())
            .map(|a| self.non_row_type(a).or_else(|| static_arg_type(a, &[])))
            .collect();
        Some(EngineError::Eval(EvalError::TypeMismatch {
            detail: alloc::format!(
                "function {name}({}) does not exist{NO_FUNCTION_HINT}",
                types?.join(", ")
            ),
        }))
    }
}

impl Engine {
    /// A function name nothing answers to, refused before the scan, as PG
    /// refuses it whether or not a row reaches the call. The name is judged
    /// against `KNOWN_FUNCTION_NAMES`, derived from the dispatch itself
    /// (`probe_knows_name`); only a call whose arguments all have a static
    /// type is refused, since the message names the signature.
    ///
    /// # Errors
    /// `function <name>(<types>) does not exist`, PostgreSQL's wording.
    pub(crate) fn validate_function_names(
        &self,
        stmt: &SelectStatement,
    ) -> Result<(), EngineError> {
        self.function_names_within(stmt, &Around::default())
    }

    fn function_names_within(
        &self,
        stmt: &SelectStatement,
        outer: &Around<'_>,
    ) -> Result<(), EngineError> {
        crate::row_stars::refuse_nested(stmt)?;
        let mut calls: Vec<(String, Vec<Expr>)> = Vec::new();
        for it in &stmt.items {
            if let SelectItem::Expr { expr, .. } = it {
                collect_function_calls(expr, &mut calls);
            }
        }
        let order_by = stmt.order_by.iter().map(|o| &o.expr);
        // a JOIN's ON is analysed whether or not a pair of rows reaches it
        let on = (stmt.from.iter()).flat_map(|f| f.joins.iter().filter_map(|j| j.on.as_ref()));
        for e in stmt
            .where_
            .iter()
            .chain(&stmt.having)
            .chain(order_by)
            .chain(on)
        {
            collect_function_calls(e, &mut calls);
        }
        let (cat, mysql) = (self.active_catalog(), self.sess().speaks_mysql);
        crate::json_args::refuse_from(cat, stmt, mysql)?;
        self.unresolved_from_call(stmt).map_or(Ok(()), Err)?;
        let subs = subqueries(stmt);
        if calls.is_empty() && subs.is_empty() {
            return Ok(());
        }
        let around = outer.within(stmt, cat);
        for sub in subs {
            self.function_names_within(sub, &around)?;
        }
        let cols = crate::describe::columns::named(cat, stmt);
        for (name, args) in calls {
            // a `(x).*` left unexpanded is of no record type
            if name == "__record_expand" {
                if let Some(ty) = args.first().and_then(|a| static_arg_type(a, &cols)) {
                    return Err(EngineError::Eval(EvalError::TypeMismatch {
                        detail: alloc::format!("type {ty} is not composite"),
                    }));
                }
                continue;
            }
            // `WHERE CURRENT OF c` names a cursor, not a function
            if name == spg_sql::parser::CURRENT_OF {
                continue;
            }
            let refused = crate::json_args::refuse(&name, &args, &cols, mysql)
                .or_else(|| self.unresolved_call_in(&name, &args, &cols, around.rows_for(&args)));
            let user = || !cat.functions_on_path(&name).is_empty();
            let no_row = || (around.refused_for_no_row(&name, &args)).filter(|_| !user());
            if let Some(e) = refused.or_else(no_row) {
                return Err(e);
            }
        }
        Ok(())
    }
}
