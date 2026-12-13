//! Describing a prepared statement, with the analysis PostgreSQL does at
//! Parse: a parameter handed to a function has the type declared for it.

mod untyped_signs;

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
        untyped_signs::refuse(stmt, &[])?;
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
        let types = parameter_type_names(oids);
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
        untyped_signs::refuse(stmt, types)?;
        let typed = with_typed_arguments(stmt, types);
        self.analyse(typed.as_ref().unwrap_or(stmt))?;
        let (params, mut columns) = self.describe_prepared(stmt);
        if let Some(typed) = typed {
            columns = self.describe_columns(&typed);
        }
        Ok((params, columns))
    }

    /// The result shape with the protocol types already resolved at Parse.
    #[must_use]
    pub fn describe_columns_declared(&self, stmt: &Statement, oids: &[u32]) -> Vec<ColumnSchema> {
        let typed = with_typed_arguments(stmt, &parameter_type_names(oids));
        self.describe_columns(typed.as_ref().unwrap_or(stmt))
    }

    fn analyse(&self, stmt: &Statement) -> Result<(), EngineError> {
        let Statement::Select(s) = stmt else {
            self.validate_dml(stmt, self.active_catalog())?;
            // utility statements are analysed when they run, as on PostgreSQL;
            // CREATE TABLE AS and CREATE MATERIALIZED VIEW analyse their query
            if matches!(
                stmt,
                Statement::Insert(_)
                    | Statement::Update(_)
                    | Statement::Delete(_)
                    | Statement::Merge(_)
                    | Statement::Explain(_)
                    | Statement::CreateMaterializedView(_)
            ) {
                crate::collate_assign::check_statement(self, stmt)?;
            }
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
        if s.from.is_none() && !self.sess().speaks_mysql {
            crate::column_check::refuse_unbound_projection_columns(s)?;
        }
        self.validate_function_names(s)?;
        self.validate_literal_coercions(s)?;
        self.validate_function_arity(s)?;
        self.validate_cast_targets(s)?;
        self.validate_predicate_is_boolean(s)?;
        let mysql = self.sess().speaks_mysql;
        crate::operand_types::check(s, &crate::select::from_columns(cat, s), cat, mysql)?;
        // after the operand types, as in `validate_before_scan`: PG refuses `n COLLATE x`
        // over an int before it looks `x` up
        crate::collate_assign::check_select(self, s)?;
        self.validate_subquery_qualified_columns(s)?;
        self.validate_builtin_sums(s)
    }
}

fn parameter_type_names(oids: &[u32]) -> Vec<String> {
    oids.iter()
        .map(|&oid| crate::system_catalog::builtin_type_name(i64::from(oid)).unwrap_or_default())
        .collect()
}

/// `stmt` with each declared parameter of a call or named operator cast to its type;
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

/// Keep the type of EXECUTE arguments that are substituted as string literals.
/// PostgreSQL discards type modifiers on parameters, so a `varchar(3)` parameter
/// keeps all of `'abcdef'`.
pub(crate) fn type_string_parameters(
    stmt: &mut Statement,
    types: &[String],
    values: &[spg_storage::Value<'_>],
) {
    let typed = |n: &mut Expr| {
        if let Expr::Placeholder(p) = *n
            && let i = usize::from(p).wrapping_sub(1)
            && let Some(spg_storage::Value::Text(text) | spg_storage::Value::Json(text)) =
                values.get(i)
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
            match n {
                Expr::FunctionCall { args, .. } => args.iter_mut().for_each(arg),
                Expr::UserOperator { left, right, .. } => {
                    if let Some(left) = left {
                        arg(left);
                    }
                    arg(right);
                }
                _ => {}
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
