//! What a string body's calls of its own routine reach: PostgreSQL 18.6
//! stores the routine before it reads the body, where a `RETURN` or `BEGIN
//! ATOMIC` body is read first.

use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use spg_sql::ast::{
    CreateFunctionStatement, Expr, FromClause, FunctionArgMode, FunctionReturn, Statement,
};
use spg_sql::namespace::{bare_of, schema_of};
use spg_storage::{Catalog, ColumnSchema};

use crate::default_text::Arg;
use crate::default_text::user_call_args::arg_kind;
use crate::default_text::user_resolve::{shown_type, takes};
use crate::eval::EvalError;
use crate::routine_qualified::walk_statement;
use crate::select::{dml_shape::dml_shaped_select, from_columns};
use crate::substitute::walk_select_exprs_mut;
use crate::{Engine, EngineError};

impl Engine {
    /// The name under which the body of `s`, to be stored as `key`, reaches
    /// the routine: none where its schema is not on the path it is read on.
    pub(super) fn reached_from_body<'k>(
        &self,
        s: &CreateFunctionStatement,
        key: &'k str,
    ) -> Option<&'k str> {
        let found = self.active_catalog().schema_on_path(schema_of(key));
        (found && !s.body_form.is_standard()).then(|| bare_of(key))
    }
}

/// `err`, raised by `stmt` of the body of `s`: a call no function takes, but
/// which `s`, a procedure the body reaches as `own`, takes, is refused as a
/// procedure called in a query.
pub(super) fn of_procedure(
    err: EngineError,
    s: &CreateFunctionStatement,
    own: Option<&str>,
    stmt: &Statement,
    cat: &Catalog,
) -> EngineError {
    let refused = match &err {
        EngineError::Located { inner, .. } => inner,
        other => other,
    };
    let (
        Some(name),
        FunctionReturn::Procedure,
        EngineError::Eval(EvalError::TypeMismatch { detail: said }),
    ) = (own, &s.returns, refused)
    else {
        return err;
    };
    let refused = calls(stmt, cat).into_iter().find_map(|(call, cols)| {
        let Expr::FunctionCall {
            name: called, args, ..
        } = &call
        else {
            return None;
        };
        let given = (args.iter())
            .map(|a| arg_kind(a, &cols, cat))
            .collect::<Option<Vec<Arg>>>()?;
        let types: Vec<String> = given.iter().map(|a| shown_type(cat, *a)).collect();
        let worded = alloc::format!("function {name}({}) does not exist", types.join(", "));
        (called == name && said.starts_with(&worded)).then_some((given, types))
    });
    let Some((given, types)) = refused else {
        return err;
    };
    let names = spg_storage::signature::identity_types(&crate::ddl::render_function_args(&s.args));
    let variadic = s.args.iter().any(|a| a.mode == FunctionArgMode::Variadic);
    let defaults = s.args.iter().filter(|a| a.default.is_some()).count();
    if !takes(cat, &names, variadic, defaults, &given) {
        return err;
    }
    let types: Vec<&str> = types.iter().map(String::as_str).collect();
    EngineError::Eval(EvalError::TypeMismatch {
        detail: crate::procedure::called_as_function(name, &types),
    })
}

/// A call and the columns in scope where it stands, the innermost first.
type Call = (Expr, Vec<ColumnSchema>);

/// Every call in `stmt`.
fn calls(stmt: &Statement, cat: &Catalog) -> Vec<Call> {
    let target = |table: (&str, bool), alias: Option<&str>, from: Option<&FromClause>| {
        from_columns(cat, &dml_shaped_select(table, alias, None, None, &[], from))
    };
    let cols = match stmt {
        Statement::Select(q) => from_columns(cat, q),
        Statement::Update(u) => {
            let from = u.from_sources.as_ref().map(|f| &f.from);
            target((&u.table, u.table_qualified), u.alias.as_deref(), from)
        }
        Statement::Delete(d) => {
            let from = d.using.as_ref().map(|f| &f.from);
            target((&d.table, d.table_qualified), d.alias.as_deref(), from)
        }
        _ => Vec::new().into(),
    };
    let found = RefCell::new(Vec::new());
    let _ = walk_statement(&mut stmt.clone(), &mut |e| gather(e, &cols, cat, &found));
    found.into_inner()
}

fn gather(
    e: &mut Expr,
    cols: &[ColumnSchema],
    cat: &Catalog,
    found: &RefCell<Vec<Call>>,
) -> Result<(), EngineError> {
    e.for_each_node_mut(
        &mut |n| {
            if matches!(n, Expr::FunctionCall { .. }) {
                found.borrow_mut().push((n.clone(), cols.to_vec()));
            }
            Ok(())
        },
        &mut |sub| {
            let mut inside = from_columns(cat, sub).into_owned();
            inside.extend_from_slice(cols);
            walk_select_exprs_mut(sub, &mut |x| gather(x, &inside, cat, found))
        },
    )
}
