use spg_sql::element_position::{catalog_operator_at, element_position};
use spg_sql::lexer::Dialect;

use crate::{EngineError, eval::EvalError};

/// Built-in operator expressions can lose their schema when they lower to
/// the built-in's AST. Recover the spelling where the diagnostic points.
pub(super) fn qualify_error(error: &mut EngineError, sql: &str, position: Option<usize>) {
    let detail = match error {
        EngineError::Located { at, inner } => {
            qualify_error(inner, sql, element_position(sql, Dialect::PG, at));
            return;
        }
        EngineError::At { token, inner } => {
            let at = token
                .index()
                .and_then(|i| spg_sql::parser::syntax_error_position(sql, Dialect::PG, i));
            qualify_error(inner, sql, at.or(position));
            return;
        }
        EngineError::Eval(EvalError::TypeMismatch { detail }) => detail,
        EngineError::Unsupported(detail) => detail,
        _ => return,
    };
    let Some(signature) = detail
        .strip_prefix("operator does not exist: ")
        .or_else(|| detail.strip_prefix("operator is not unique: "))
        .and_then(|rest| rest.lines().next())
    else {
        return;
    };
    let Some(symbol) = signature
        .split(' ')
        .find(|word| !word.is_empty() && word.chars().all(|c| "+-*/<>=~!@#%^&|`?".contains(c)))
    else {
        return;
    };
    if catalog_operator_at(sql, symbol, position) {
        let offset = symbol.as_ptr() as usize - detail.as_ptr() as usize;
        detail.insert_str(offset, "pg_catalog.");
    }
}
