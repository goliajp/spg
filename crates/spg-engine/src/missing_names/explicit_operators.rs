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

/// The operand types of an operator that does not exist, named as
/// `format_type` names them: a built-in type a relation's row type of its
/// name shadows on the search path shows with `pg_catalog`
/// (`operator does not exist: pg_catalog.text - integer`).
pub(super) fn qualify_operand_types(error: &mut EngineError, cat: &spg_storage::Catalog) {
    let detail = match error {
        EngineError::Located { inner, .. } | EngineError::At { inner, .. } => {
            qualify_operand_types(inner, cat);
            return;
        }
        EngineError::Eval(EvalError::TypeMismatch { detail }) => detail,
        EngineError::Unsupported(detail) => detail,
        _ => return,
    };
    let Some(head) = ["operator does not exist: ", "operator is not unique: "]
        .into_iter()
        .find(|h| detail.starts_with(h))
    else {
        return;
    };
    let end = detail.find('\n').unwrap_or(detail.len());
    let signature = &detail[head.len()..end];
    let named: alloc::vec::Vec<alloc::string::String> = signature
        .split(' ')
        .map(|word| crate::reg_names::built_in_shown_by_relation(cat, word))
        .collect();
    let named = named.join(" ");
    if named != signature {
        detail.replace_range(head.len()..end, &named);
    }
}
