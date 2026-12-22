//! A call whose name some user function has, judged from its arguments'
//! declared types: refused where no function or several take it, and an
//! untyped string read as the parameter type of the one it reaches, as
//! PostgreSQL 18.6 does when it analyses the statement.

use spg_sql::ast::{Expr, Literal};
use spg_sql::element_position::Element;
use spg_storage::{Catalog, ColumnSchema};

use crate::EngineError;
use crate::default_text::user_call_args;

pub(super) fn check(
    name: &str,
    args: &[Expr],
    cols: &[ColumnSchema],
    cat: &Catalog,
) -> Result<(), EngineError> {
    if let Some(err) = user_call_args::refused(cat, name, args, cols) {
        return Err(EngineError::Eval(err));
    }
    let Some(params) = user_call_args::reached_params(cat, name, args, cols) else {
        return Ok(());
    };
    for (a, p) in args.iter().zip(params) {
        if let Expr::Literal(Literal::String(text)) = a {
            super::operators::read_as(text, p)?;
        }
    }
    Ok(())
}

/// `err`, raised over `exprs` (in the order written), at the call it is
/// about: the server finds that call in the text.
pub(super) fn located<'e>(
    err: EngineError,
    exprs: impl Iterator<Item = &'e Expr>,
    cols: &[ColumnSchema],
    cat: &Catalog,
) -> EngineError {
    let EngineError::Eval(e) = &err else {
        return err;
    };
    let message = alloc::format!("{e}");
    if !message.contains("function ") {
        return err;
    }
    let mut earlier: alloc::vec::Vec<alloc::string::String> = alloc::vec::Vec::new();
    let mut at = None;
    for e in exprs {
        crate::describe::walk_expr(e, &mut |n| {
            let Expr::FunctionCall { name, args, .. } = n else {
                return;
            };
            if at.is_some() {
                return;
            }
            let same = user_call_args::refused(cat, name, args, cols)
                .or_else(|| super::constant_calls::refusal(n, cat))
                .is_some_and(|r| alloc::format!("{r}") == message);
            if same {
                let nth = earlier.iter().filter(|w| *w == name).count();
                at = Some((name.clone(), nth));
            }
            earlier.push(name.clone());
        });
    }
    match at {
        Some((word, nth)) if !spg_sql::namespace::is_qualified(&word) => EngineError::Located {
            at: Element::Call { word, nth },
            inner: alloc::boxed::Box::new(err),
        },
        _ => err,
    }
}
