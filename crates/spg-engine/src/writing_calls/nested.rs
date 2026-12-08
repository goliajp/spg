//! A function that writes only through a call it makes: `return inner_w(x)`.
//! It writes all the same, and runs as one that does, whole, where the call
//! it makes can be run.

use spg_storage::{Catalog, FunctionDef, Value};

use super::writes;
use crate::eval::EvalError;

/// Whether `e` is, under its contexts, a call that writes left to its caller.
pub(crate) fn is_writing_call_error(e: &EvalError) -> bool {
    match e {
        EvalError::WritingCall { .. } => true,
        EvalError::InContext { inner, .. } => is_writing_call_error(inner),
        _ => false,
    }
}

/// A function that writes, or whose body calls one, a few calls deep.
pub(crate) fn writes_in(cat: &Catalog, f: &FunctionDef) -> bool {
    fn through(cat: &Catalog, f: &FunctionDef, depth: u8) -> bool {
        if writes(f) {
            return true;
        }
        let Ok(tokens) = spg_sql::lexer::tokenize_stored(&f.body) else {
            return false;
        };
        depth > 0
            && tokens.windows(2).any(|w| match w {
                [
                    spg_sql::lexer::Token::Ident(g),
                    spg_sql::lexer::Token::LParen,
                ] => (cat.functions_on_path(g).iter()).any(|d| through(cat, d, depth - 1)),
                _ => false,
            })
    }
    through(cat, f, 4)
}

/// `e` as `def`'s own call to run, when under its contexts it is a call that
/// writes which `def`'s body made.
pub(crate) fn as_callers(e: EvalError, def: &FunctionDef, args: &[Value<'static>]) -> EvalError {
    if !is_writing_call_error(&e) {
        return e;
    }
    EvalError::WritingCall {
        def: alloc::boxed::Box::new(def.clone()),
        args: args.to_vec(),
    }
}
