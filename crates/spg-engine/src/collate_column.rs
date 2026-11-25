//! Whether a column may declare the collation it does.

use crate::collate::not_collatable_error;

/// A column's declared collation, refused where its type takes none: an
/// enum's values are text here, and its type is still not collatable.
pub(crate) fn refuse_on_column(
    c: &spg_storage::ColumnSchema,
    cat: &spg_storage::Catalog,
) -> Result<(), crate::EngineError> {
    match c.collation_name {
        Some(_) => refuse_on_type(cat, c.ty, Some(c)),
        None => Ok(()),
    }
}

/// A COLLATE on type `ty`, which `user` declares when a user type was written.
pub(crate) fn refuse_on_type(
    cat: &spg_storage::Catalog,
    ty: spg_storage::DataType,
    user: Option<&spg_storage::ColumnSchema>,
) -> Result<(), crate::EngineError> {
    let declared = user.and_then(|c| {
        (c.user_domain_type.as_deref())
            .or(c.user_composite_type.as_deref())
            .or(c.user_enum_type.as_deref())
    });
    match crate::ddl::domain_type::not_collatable(cat, ty, declared) {
        Some(shown) => Err(not_collatable_error(&shown)),
        None => Ok(()),
    }
}

/// A COLLATE on an enum value, written as a cast to the enum or as an enum
/// column: refused as on the column, though the value is text underneath.
pub(crate) fn refuse_on_enum(
    e: &spg_sql::ast::Expr,
    cols: &[spg_storage::ColumnSchema],
    pg: Option<&spg_storage::Catalog>,
) -> Result<(), crate::EngineError> {
    use spg_sql::ast::{CastTarget, Expr};
    let named = match (e, pg) {
        (
            Expr::Cast {
                target: CastTarget::Named(n),
                ..
            },
            Some(cat),
        ) => cat
            .user_type_key(n)
            .filter(|k| cat.enum_types().contains_key(k)),
        (Expr::Column(c), _) => (cols.iter())
            .find(|s| s.name.eq_ignore_ascii_case(&c.name))
            .and_then(|s| s.user_enum_type.clone()),
        _ => None,
    };
    match named {
        Some(n) => Err(not_collatable_error(spg_sql::namespace::bare_of(&n))),
        None => Ok(()),
    }
}

/// What a query's columns cannot be stored as: an anonymous row type, or
/// no collation where two implicit ones conflicted (42P22), as a table's
/// column needs one.
pub(crate) fn refuse_unstorable(
    cols: &[spg_storage::ColumnSchema],
) -> Result<(), crate::EngineError> {
    crate::column_type::refuse_record_columns(cols)?;
    let Some(c) = cols
        .iter()
        .find(|c| c.collation_name.as_deref() == Some(crate::collate_derive::ABSENT))
    else {
        return Ok(());
    };
    let shown = crate::eval::pg_typeof_name_for_datatype(c.ty).unwrap_or("text");
    Err(crate::EngineError::Raised {
        sqlstate: "42P22".into(),
        message: alloc::format!(
            "no collation was derived for column \"{}\" with collatable type {shown}\nHINT:  Use \
             the COLLATE clause to set the collation explicitly.",
            c.name
        ),
    })
}
