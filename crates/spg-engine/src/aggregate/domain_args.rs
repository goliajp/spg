//! A column of a domain over an enum, which PostgreSQL 18.6's `min` and
//! `max` do not take: theirs is `anyenum`, which a domain does not match,
//! so PG answers `function max(md) does not exist`.

use spg_storage::{Catalog, ColumnSchema};

use crate::eval::{EvalError, NO_FUNCTION_HINT};

/// Refuse `name(col)` when `name` is min or max and `col` a domain's over
/// an enum.
pub(crate) fn refuse_domain_enum(
    name: &str,
    col: Option<&ColumnSchema>,
    cat: Option<&Catalog>,
) -> Result<(), EvalError> {
    let domain = col.and_then(|c| c.user_domain_type.as_deref());
    let over_enum = |d: &str| cat.and_then(|c| c.domain_enum_base(d)).is_some();
    match domain {
        Some(domain) if matches!(name, "min" | "max") && over_enum(domain) => {
            Err(EvalError::TypeMismatch {
                detail: alloc::format!(
                    "function {name}({}) does not exist{NO_FUNCTION_HINT}",
                    spg_sql::namespace::display_key(domain)
                ),
            })
        }
        _ => Ok(()),
    }
}

/// [`refuse_domain_enum`] for each min and max of a statement.
pub(super) fn refuse_specs(
    specs: &[super::AggSpec],
    cols: &[ColumnSchema],
    cat: Option<&Catalog>,
) -> Result<(), EvalError> {
    let builtin = |s: &&super::AggSpec| matches!(s.kind, super::AggKind::Min | super::AggKind::Max);
    for spec in specs.iter().filter(builtin) {
        let col = match &spec.arg {
            Some(spg_sql::ast::Expr::Column(c)) => super::schema_col(cols, c),
            _ => None,
        };
        refuse_domain_enum(&spec.name, col, cat)?;
    }
    Ok(())
}
