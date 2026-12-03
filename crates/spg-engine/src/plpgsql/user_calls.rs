//! The calls in a PL/pgSQL body whose name is both a built-in's and a user
//! function's: the row evaluator has no catalog to choose by, so the
//! engine evaluates an expression making one, as PostgreSQL 18.6 resolves
//! every call of a body.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    Expr, FunctionArgType, Literal, PlPgSqlBlock, PlPgSqlDeclare, PlPgSqlStmtKind as K,
    ReturnTarget,
};
use spg_storage::{Catalog, Value};

/// The local holding those names, separated by spaces.
const USER_CALLS: &str = "\0user calls";

/// [`USER_CALLS`] as `body` needs it declared; `None` when it makes no such
/// call.
pub(crate) fn declared(cat: &Catalog, body: &PlPgSqlBlock) -> Option<PlPgSqlDeclare> {
    if cat.functions().is_empty() {
        return None;
    }
    let names = core::cell::RefCell::new(Vec::<String>::new());
    let note = |e: &Expr| {
        crate::describe::walk_expr(e, &mut |n| {
            if let Expr::FunctionCall { name, .. } = n
                && !names.borrow().contains(name)
                && crate::default_text::builtin_procs::is_name(name)
                && cat.path_has_function(name)
            {
                names.borrow_mut().push(name.clone());
            }
        });
    };
    let defaults = |b: &PlPgSqlBlock| {
        (b.declarations.iter().filter_map(|d| d.default.as_ref())).for_each(note);
    };
    defaults(body);
    crate::writing_calls::block_any(body, &|k| {
        match k {
            K::Block(b) => defaults(b),
            K::Assign { value: e, .. }
            | K::Return(ReturnTarget::Expr(e))
            | K::ReturnNext(e)
            | K::ReturnQueryExecute { sql: e }
            | K::While { condition: e, .. }
            | K::ForEach { array: e, .. }
            | K::Exit { when: Some(e), .. }
            | K::Continue { when: Some(e), .. } => note(e),
            K::If { branches, .. } => branches.iter().for_each(|(e, _)| note(e)),
            K::Case {
                selector, branches, ..
            } => {
                selector.iter().for_each(note);
                branches.iter().flat_map(|(w, _)| w).for_each(note);
            }
            K::Raise {
                args,
                detail,
                hint,
                options,
                ..
            } => (args.iter().chain(detail).chain(hint))
                .chain(options.iter().map(|(_, e)| e))
                .for_each(note),
            K::Assert { condition, message } => {
                core::iter::once(condition).chain(message).for_each(note);
            }
            K::ForRange { start, end, .. } => [start, end].into_iter().for_each(note),
            K::ExecuteDynamic { sql, using, .. }
            | K::ForExecute {
                sql_expr: sql,
                using,
                ..
            } => core::iter::once(sql).chain(using).for_each(note),
            _ => {}
        }
        false
    });
    let names = names.into_inner();
    (!names.is_empty()).then(|| PlPgSqlDeclare {
        name: String::from(USER_CALLS),
        ty: FunctionArgType::Raw("text".into()),
        default: Some(Expr::Literal(Literal::String(names.join(" ")))),
        constant: false,
        not_null: false,
        collation: None,
        line: 0,
        default_text: None,
    })
}

/// Whether `e` makes one of the calls `locals` names.
pub(crate) fn made_by(e: &Expr, locals: &BTreeMap<String, Value<'_>>) -> bool {
    let Some(Value::Text(names)) = locals.get(USER_CALLS) else {
        return false;
    };
    let mut found = false;
    crate::describe::walk_expr(e, &mut |n| {
        if let Expr::FunctionCall { name, .. } = n {
            found |= names.split(' ').any(|w| w == name);
        }
    });
    found
}
