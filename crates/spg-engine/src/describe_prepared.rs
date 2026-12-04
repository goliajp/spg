//! Describing a prepared statement, with the analysis PostgreSQL does at
//! Parse: a parameter handed to a function has the type declared for it.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, Literal, SelectStatement, Statement};
use spg_storage::ColumnSchema;

use crate::substitute::{
    walk_delete_exprs_mut, walk_insert_exprs_mut, walk_select_exprs_mut, walk_update_exprs_mut,
};
use crate::{Engine, EngineError};

impl Engine {
    /// Describe a prepared `Statement` without executing it: `(parameter_oids,
    /// output_columns)`, where no columns means no row shape (`NoData`).
    ///
    /// A statement PostgreSQL refuses at Parse (an unknown relation or column) is refused here too,
    /// by the same checks the read path runs before executing, so Describe and Execute cannot
    /// disagree; otherwise a driver or schema browser is handed an invented column.
    ///
    /// # Errors
    /// Whatever the validation says: an unknown relation, an unknown
    /// column, a function called with the wrong arity.
    pub fn describe_prepared_checked(
        &self,
        stmt: &Statement,
    ) -> Result<(Vec<u32>, Vec<ColumnSchema>), EngineError> {
        self.analyse(stmt)?;
        Ok(self.describe_prepared(stmt))
    }

    /// [`Self::describe_prepared_checked`] with the parameter types a Parse
    /// message declares, by oid (0 for none), which the columns and the
    /// functions a parameter is given to are checked against.
    ///
    /// # Errors
    /// As above.
    pub fn describe_prepared_declared(
        &self,
        stmt: &Statement,
        oids: &[u32],
    ) -> Result<(Vec<u32>, Vec<ColumnSchema>), EngineError> {
        let name = |o: &u32| crate::system_catalog::builtin_type_name(i64::from(*o));
        let types: Vec<String> = oids.iter().map(|o| name(o).unwrap_or_default()).collect();
        let described = self.describe_prepared_typed(stmt, &types)?;
        self.check_declared_params(stmt, oids)?;
        Ok(described)
    }

    /// [`Self::describe_prepared_checked`], parameter `$n` declared as
    /// `types[n - 1]`, or not at all where that is missing or empty.
    pub(crate) fn describe_prepared_typed(
        &self,
        stmt: &Statement,
        types: &[String],
    ) -> Result<(Vec<u32>, Vec<ColumnSchema>), EngineError> {
        match with_typed_arguments(stmt, types) {
            Some(typed) => self.analyse(&typed)?,
            None => self.analyse(stmt)?,
        }
        Ok(self.describe_prepared(stmt))
    }

    fn analyse(&self, stmt: &Statement) -> Result<(), EngineError> {
        let Statement::Select(s) = stmt else {
            self.validate_dml(stmt, self.active_catalog())?;
            return self.refuse_nested_types(stmt);
        };
        // The catalog `describe_prepared` will answer against, chosen the same way, so the
        // check and the shape are taken from one view of the world. A system view the engine
        // cannot materialise fails here with the message the read path gives it.
        let staged = if crate::system_catalog::select_references_meta_view(s) {
            Some(self.meta_view_catalog(s)?)
        } else {
            None
        };
        let cat = staged.as_ref().unwrap_or_else(|| self.active_catalog());
        self.validate_from_relations(s, cat)?;
        self.validate_clause_columns_in(s, cat)?;
        self.validate_function_names(s)?;
        self.validate_literal_coercions(s)?;
        self.validate_function_arity(s)?;
        self.validate_cast_targets(s)?;
        self.validate_predicate_is_boolean(s)?;
        let mysql = self.sess().speaks_mysql;
        crate::operand_types::check(s, &crate::select::from_columns(cat, s), cat, mysql)?;
        self.validate_subquery_qualified_columns(s)?;
        self.validate_builtin_sums(s)
    }
}

/// `stmt` with each declared parameter a call is given cast to its type;
/// `None` when no type is declared.
fn with_typed_arguments(stmt: &Statement, types: &[String]) -> Option<Statement> {
    if types.iter().all(String::is_empty) {
        return None;
    }
    let mut stmt = stmt.clone();
    let declared = |a: &mut Expr| declare(a, types);
    let mut each = |e: &mut Expr| in_expr(e, &declared);
    let walked = match &mut stmt {
        Statement::Select(s) => walk_select_exprs_mut(s, &mut each).and_then(|()| {
            crate::from_call_args::each_call_mut(s, &mut |call| {
                call.1.iter_mut().for_each(|a| declare(a, types));
                Ok(())
            })
        }),
        Statement::Insert(i) => walk_insert_exprs_mut(i, &mut each),
        Statement::Update(u) => walk_update_exprs_mut(u, &mut each),
        Statement::Delete(d) => walk_delete_exprs_mut(d, &mut each),
        _ => return None,
    };
    walked.ok().map(|()| stmt)
}

/// `stmt` with each declared parameter a call is given and EXECUTE binds to
/// NULL cast to its type, which a NULL value cannot carry: which function
/// the call reaches depends on it (`num_nulls($1, $1)` with `$1` an
/// integer reaches a user's `num_nulls(int, int)`), as on PostgreSQL 18.6.
pub(crate) fn type_null_arguments(
    stmt: &mut Statement,
    types: &[String],
    values: &[spg_storage::Value<'_>],
) {
    let typed = |a: &mut Expr| {
        if let Expr::Placeholder(n) = *a
            && let i = usize::from(n).wrapping_sub(1)
            && matches!(values.get(i), Some(spg_storage::Value::Null))
            && let Some(t) = types
                .get(i)
                .filter(|t| !matches!(t.as_str(), "" | "unknown"))
            && let Ok(Expr::Cast { target, .. }) =
                spg_sql::parser::parse_expression(&alloc::format!("NULL::{t}"))
        {
            *a = Expr::Cast {
                expr: Box::new(Expr::Placeholder(n)),
                target,
            };
        }
    };
    let mut each = |e: &mut Expr| in_expr(e, &typed);
    let _ = match stmt {
        Statement::Select(s) => walk_select_exprs_mut(s, &mut each).and_then(|()| {
            crate::from_call_args::each_call_mut(s, &mut |call| {
                call.1.iter_mut().for_each(&typed);
                Ok(())
            })
        }),
        Statement::Insert(i) => walk_insert_exprs_mut(i, &mut each),
        Statement::Update(u) => walk_update_exprs_mut(u, &mut each),
        Statement::Delete(d) => walk_delete_exprs_mut(d, &mut each),
        _ => Ok(()),
    };
}

/// `stmt` with each parameter EXECUTE binds to a string bound in as that
/// string cast to the parameter's declared type, less any modifier as PostgreSQL
/// drops it (`varchar(3)` keeps all of `'abcdef'`): substituted bare it is an
/// untyped constant, and `tags || $1` with `$1` text would read it as an
/// array, as PostgreSQL 18.6 does not.
pub(crate) fn type_text_parameters(
    stmt: &mut Statement,
    types: &[String],
    values: &[spg_storage::Value<'_>],
) {
    let typed = |n: &mut Expr| {
        if let Expr::Placeholder(p) = *n
            && let i = usize::from(p).wrapping_sub(1)
            && let Some(spg_storage::Value::Text(text)) = values.get(i)
            && let Some(t) = types
                .get(i)
                .filter(|t| !matches!(t.as_str(), "" | "unknown"))
        {
            *n = Expr::Cast {
                expr: Box::new(Expr::Literal(Literal::String(String::from(&**text)))),
                target: CastTarget::Named(crate::prepared_params::without_modifier(t)),
            };
        }
    };
    let mut each = |e: &mut Expr| every_node(e, &typed);
    let _ = match stmt {
        Statement::Select(s) => walk_select_exprs_mut(s, &mut each),
        Statement::Insert(i) => walk_insert_exprs_mut(i, &mut each).and_then(|()| {
            i.select_source
                .as_mut()
                .map_or(Ok(()), |s| walk_select_exprs_mut(s, &mut each))
        }),
        Statement::Update(u) => walk_update_exprs_mut(u, &mut each),
        Statement::Delete(d) => walk_delete_exprs_mut(d, &mut each),
        _ => Ok(()),
    };
}

/// The types `oids` inferred for parameters no one declared, the string types
/// left out: one is also what a place nothing types falls back to (`jcol @>
/// $1` is jsonb to PostgreSQL), so a value bound there stays untyped.
pub(crate) fn inferred_bind_oids(mut oids: Vec<u32>) -> Vec<u32> {
    for o in &mut oids {
        if matches!(o, 19 | 25 | 1042 | 1043) {
            *o = 0;
        }
    }
    oids
}

/// A string bound to a parameter of oid `oid`, one of the string types, cast
/// to it: bare it would be an untyped constant.
pub(crate) fn typed_text(oid: u32, text: &str) -> Expr {
    let name = match oid {
        19 => "name",
        25 => "text",
        1042 => "bpchar",
        _ => "varchar",
    };
    Expr::Cast {
        expr: Box::new(Expr::Literal(Literal::String(String::from(text)))),
        target: CastTarget::Named(String::from(name)),
    }
}

fn every_node(e: &mut Expr, on: &dyn Fn(&mut Expr)) -> Result<(), EngineError> {
    e.for_each_node_mut(
        &mut |n| {
            on(n);
            Ok(())
        },
        &mut |sub: &mut SelectStatement| walk_select_exprs_mut(sub, &mut |e| every_node(e, on)),
    )
}

fn in_expr(e: &mut Expr, arg: &dyn Fn(&mut Expr)) -> Result<(), EngineError> {
    e.for_each_node_mut(
        &mut |n| {
            if let Expr::FunctionCall { args, .. } = n {
                args.iter_mut().for_each(arg);
            }
            Ok(())
        },
        &mut |sub: &mut SelectStatement| walk_select_exprs_mut(sub, &mut |e| in_expr(e, arg)),
    )
}

fn declare(a: &mut Expr, types: &[String]) {
    if let Expr::Placeholder(n) = *a
        && let Some(t) = types.get(usize::from(n).wrapping_sub(1))
        && !matches!(t.as_str(), "" | "unknown")
    {
        *a = Expr::Cast {
            expr: Box::new(Expr::Literal(Literal::Null)),
            target: CastTarget::Named(t.clone()),
        };
    }
}
