//! `pg_type_is_visible`, `pg_function_is_visible`, `pg_table_is_visible`:
//! whether the object an oid names is the one its bare name reaches on
//! the search path. psql's `\dT`, `\df` and `\d` list only what these
//! call visible, and they answered NULL for every user type and function
//! — so `\dT` and `\df` listed none (PostgreSQL 18.6: `t` on the path,
//! `f` off it).

use crate::eval::EvalContext;

/// `None`: the oid names nothing, and the answer is NULL.
pub(super) fn is_visible(func: &str, oid: i64, ctx: &EvalContext<'_>) -> Option<bool> {
    let cat = ctx.catalog;
    match func {
        "pg_type_is_visible" if !crate::system_catalog::builtin_type_oid_exists(oid) => {
            let cat = cat?;
            let key = cat.object_for_oid(spg_storage::OidClass::Type, u32::try_from(oid).ok()?)?;
            let bare = spg_sql::namespace::bare_of(key);
            Some(cat.user_type_key(bare).as_deref() == Some(key))
        }
        "pg_function_is_visible" if oid >= 16_384 => {
            let cat = cat?;
            let key =
                cat.object_for_oid(spg_storage::OidClass::Function, u32::try_from(oid).ok()?)?;
            let def = cat.function_by_key(key)?;
            let types = spg_storage::function_arg_types(&def.args_repr);
            let reached = cat
                .functions_on_path(def.bare_name())
                .into_iter()
                .find(|f| spg_storage::function_arg_types(&f.args_repr) == types);
            Some(
                reached.is_some_and(|f| {
                    spg_storage::function_signature_key(&f.name, &f.args_repr) == key
                }),
            )
        }
        "pg_table_is_visible" if oid >= 16_384 => {
            crate::system_catalog::relation_is_visible(cat?, oid)
        }
        _ => super::oid_names_something(oid, ctx).then_some(true),
    }
}
