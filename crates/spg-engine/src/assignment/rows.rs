//! A row constructor written into a column of a composite type: it must
//! have the type's number of fields, and each field's settled type must
//! go into the field it lands in, as PostgreSQL checks before any row is
//! read.

use alloc::boxed::Box;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_sql::element_position::Element;
use spg_sql::namespace::display_key;
use spg_storage::{Catalog, CompositeDef};

use super::{Scope, Src, settled};
use crate::EngineError;
use crate::conversions::pg_type_name_for_error;

fn refused(key: &str, detail: &str) -> EngineError {
    EngineError::Eval(crate::eval::EvalError::TypeMismatch {
        detail: alloc::format!(
            "cannot cast type record to {}\nDETAIL:  {detail}",
            display_key(key)
        ),
    })
}

/// Check `fields`, the arguments of `ROW(…)`, against composite `key`.
pub(super) fn fit_row(
    fields: &[Expr],
    comp: &CompositeDef,
    key: &str,
    scope: &Scope<'_>,
    cat: &Catalog,
) -> Result<(), EngineError> {
    let want = comp.fields.len();
    if fields.len() != want {
        let many = if fields.len() > want { "many" } else { "few" };
        return Err(refused(
            key,
            &alloc::format!("Input has too {many} columns."),
        ));
    }
    let made: Vec<bool> = (0..want)
        .map(|i| comp.field_user_types.get(i).is_some_and(Option::is_some))
        .collect();
    for (k, (e, (_, to))) in fields.iter().zip(&comp.fields).enumerate() {
        let Some(Src::Builtin(from)) = settled(e, scope, cat) else {
            continue;
        };
        if made[k] || crate::casts::assignable(from, *to) {
            continue;
        }
        let detail = alloc::format!(
            "Cannot cast type {} to {} in column {}.",
            pg_type_name_for_error(from),
            pg_type_name_for_error(*to),
            k + 1
        );
        return Err(EngineError::Located {
            at: Element::Field { of: None, k },
            inner: Box::new(refused(key, &detail)),
        });
    }
    Ok(())
}
