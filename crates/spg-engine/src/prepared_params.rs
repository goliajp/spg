//! An `EXECUTE` argument takes the type its `PREPARE` declared, as a
//! written cast would give it, less any type modifier: PostgreSQL keeps
//! `2.25` for a `numeric(5,1)` parameter.

use alloc::string::String;

use spg_sql::ast::Expr;
use spg_storage::{Row, Value};

use crate::{Engine, EngineError};

impl Engine {
    /// `v` as the declared type `ty`; `v` itself when `ty` does not read
    /// as a cast target.
    pub(crate) fn as_declared(
        &self,
        v: Value<'static>,
        ty: &str,
    ) -> Result<Value<'static>, EngineError> {
        let bare = without_modifier(ty);
        let cast = spg_sql::parser::parse_expression(&alloc::format!("$1::{bare}"));
        let Ok(cast @ Expr::Cast { .. }) = cast else {
            return Ok(v);
        };
        let empty = alloc::vec::Vec::new();
        let one = [v];
        let mut ctx = self.ev_ctx(&empty, None);
        ctx.params = &one;
        crate::eval::eval_expr(&cast, &Row::new(alloc::vec::Vec::new()), &ctx)
            .map_err(EngineError::Eval)
    }
}

/// The declared type name `ty` without its modifier: `varchar(3)` is `varchar`.
pub(crate) fn without_modifier(ty: &str) -> String {
    let mut bare = String::new();
    let mut depth = 0u32;
    for c in ty.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            c if depth == 0 => bare.push(c),
            _ => {}
        }
    }
    bare
}
