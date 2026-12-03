//! A function returning `record` in FROM, whose columns the query names
//! and types itself: `f() AS (a int, b text)`. PostgreSQL 18.6 wants the
//! list for such a function, refuses it for any other, and refuses a row
//! whose columns do not have the types the list gives.

use super::*;

/// A refusal of the call as it is written.
fn refused(code: &'static str, message: String) -> EngineError {
    EngineError::Raised {
        sqlstate: code.into(),
        message,
    }
}

/// Whether two types are the one PostgreSQL would compare them as: SPG
/// holds every string type as text.
fn same_type(a: DataType, b: DataType) -> bool {
    let name = |t| crate::conversions::pg_type_name_for_error(t);
    let text = |t| ["text", "character varying", "character", "name"].contains(&name(t).as_str());
    a == b || (text(a) && text(b))
}

impl Engine {
    /// A user function in FROM: its set or its one row, shaped by the
    /// column definition list a function returning `record` takes.
    pub(super) fn user_fn_item(
        &self,
        name: &str,
        args: &[spg_sql::ast::Expr],
        t: &TableRef,
    ) -> Result<(alloc::vec::Vec<Row<'static>>, alloc::vec::Vec<ColumnSchema>), EngineError> {
        let alias = t.alias.as_deref();
        let def = self
            .active_catalog()
            .functions_on_path(name)
            .into_iter()
            .next();
        let schema = spg_sql::namespace::schema_of(name);
        if def.is_none() && !self.active_catalog().schema_exists(schema) {
            return Err(crate::schema_acl::schema_missing(schema));
        }
        let returns = def
            .map(|d| d.returns.trim().to_ascii_uppercase())
            .unwrap_or_default();
        let record = (returns == "RECORD" || returns == "SETOF RECORD")
            && def.is_some_and(|d| crate::plpgsql::out_params(d).is_empty());
        let how = match (record, t.column_defs.is_empty()) {
            (true, true) => Some("required"),
            (false, false) => Some("only allowed"),
            _ => None,
        };
        if let Some(how) = how {
            let m = alloc::format!(
                "a column definition list is {how} for functions returning \"record\""
            );
            let inner = alloc::boxed::Box::new(refused("42601", m));
            return Err(EngineError::At {
                token: t.token,
                inner,
            });
        }
        let (rows, cols) = if self.returns_a_set(name) {
            self.exec_setof_user_function(name, args, alias)?
        } else {
            self.scalar_fn_row(name, args, alias)?
        };
        if !record {
            return Ok((rows, cols));
        }
        let types: alloc::vec::Vec<Option<DataType>> = t
            .column_defs
            .iter()
            .map(|(_, ty)| {
                let null = alloc::boxed::Box::new(spg_sql::ast::Expr::Literal(
                    spg_sql::ast::Literal::Null,
                ));
                let cast = spg_sql::ast::Expr::Cast {
                    expr: null,
                    target: ty.clone(),
                };
                crate::describe::describe_expr_type(&cast, &[])
            })
            .collect();
        let shaped = rows
            .into_iter()
            .map(|row| self.record_row(def, row, &t.column_defs, &types))
            .collect::<Result<_, _>>()?;
        let column = |((n, _), ty): (&(String, spg_sql::ast::CastTarget), &Option<DataType>)| {
            ColumnSchema::new(n.clone(), ty.unwrap_or(DataType::Text), true)
        };
        Ok((
            shaped,
            t.column_defs.iter().zip(&types).map(column).collect(),
        ))
    }

    /// One row of a record function, its fields checked against the list.
    fn record_row(
        &self,
        def: Option<&spg_storage::FunctionDef>,
        row: Row<'static>,
        defs: &[(String, spg_sql::ast::CastTarget)],
        types: &[Option<DataType>],
    ) -> Result<Row<'static>, EngineError> {
        // a row RETURN NEXT gave whole is its fields
        let values = match row.values.as_slice() {
            [Value::Composite(f)] => f.iter().map(|(_, v)| v.clone()).collect(),
            _ => row.values,
        };
        let wrong = |detail: String| {
            let mut message =
                alloc::format!("wrong record type supplied in RETURN NEXT\nDETAIL:  {detail}");
            if let Some(context) = def.and_then(return_next_frame) {
                message.push_str(&alloc::format!("\nCONTEXT:  {context}"));
            }
            refused("42804", message)
        };
        if values.len() != defs.len() {
            return Err(wrong(alloc::format!(
                "Number of returned columns ({}) does not match expected column count ({}).",
                values.len(),
                defs.len()
            )));
        }
        for (i, (v, ((col, _), ty))) in values.iter().zip(defs.iter().zip(types)).enumerate() {
            if let (Some(got), Some(want)) = (v.data_type(), *ty)
                && !same_type(got, want)
            {
                let name = crate::conversions::pg_type_name_for_error;
                return Err(wrong(alloc::format!(
                    "Returned type {} does not match expected type {} in column \"{col}\" (position {}).",
                    name(got),
                    name(want),
                    i + 1
                )));
            }
        }
        Ok(Row::new(values))
    }
}

/// `PL/pgSQL function f() line N at RETURN NEXT`, for the body's first
/// RETURN NEXT.
fn return_next_frame(def: &spg_storage::FunctionDef) -> Option<String> {
    let block = spg_sql::parse_function_body(def.body.trim_end()).ok()?;
    let line = first_return_next(&block.statements)?;
    let label = crate::plpgsql::routine_label(def);
    Some(alloc::format!(
        "PL/pgSQL function {label} line {line} at RETURN NEXT"
    ))
}

fn first_return_next(stmts: &[spg_sql::ast::PlPgSqlStmt]) -> Option<u32> {
    use spg_sql::ast::PlPgSqlStmtKind as K;
    stmts.iter().find_map(|s| match &s.kind {
        K::ReturnNext(_) | K::ReturnNextOut => Some(s.line),
        K::Block(b) => first_return_next(&b.statements),
        K::If {
            branches,
            else_branch,
        } => branches
            .iter()
            .find_map(|(_, b)| first_return_next(b))
            .or_else(|| first_return_next(else_branch)),
        K::While { body, .. }
        | K::ForRange { body, .. }
        | K::Loop { body, .. }
        | K::ForEach { body, .. }
        | K::ForQuery { body, .. }
        | K::ForCursor { body, .. }
        | K::ForExecute { body, .. } => first_return_next(body),
        _ => None,
    })
}

/// The columns of the one table scanned that `t`'s call names by its alias,
/// left bare as the scan's schema has them.
pub(super) fn unqualify(t: &mut TableRef, alias: Option<&str>) {
    for a in t.table_fn_call.iter_mut().flat_map(|c| c.1.iter_mut()) {
        let Ok(()) = a.for_each_node_mut::<core::convert::Infallible>(
            &mut |n| {
                if let Expr::Column(c) = n
                    && let (Some(q), Some(alias)) = (&c.qualifier, alias)
                    && q.eq_ignore_ascii_case(alias)
                {
                    c.qualifier = None;
                }
                Ok(())
            },
            &mut |_| Ok(()),
        );
    }
}
