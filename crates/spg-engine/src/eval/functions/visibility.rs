//! `pg_type_is_visible`, `pg_function_is_visible`, `pg_table_is_visible`:
//! whether the object an oid names is the one its bare name reaches on
//! the search path. psql's `\dT`, `\df` and `\d` list only what these
//! call visible, and they answered NULL for every user type and function
//! — so `\dT` and `\df` listed none (PostgreSQL 18.6: `t` on the path,
//! `f` off it).

use spg_storage::Value;

use crate::eval::EvalContext;

/// `None`: the oid names nothing, and the answer is NULL.
pub(super) fn is_visible(func: &str, oid: i64, ctx: &EvalContext<'_>) -> Option<bool> {
    let cat = ctx.catalog;
    match func {
        "pg_type_is_visible" if oid >= 16_384 => {
            let cat = cat?;
            let key = cat.object_for_oid(spg_storage::OidClass::Type, u32::try_from(oid).ok()?)?;
            let bare = spg_sql::namespace::bare_of(key);
            let reached = crate::reg_names::shadows_built_in(cat, key);
            Some(reached.unwrap_or_else(|| cat.user_type_key(bare).as_deref() == Some(key)))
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
        _ => match builtin_schema(func, oid, cat?) {
            Some(ns) => Some(schema_on_path(cat?, ns)),
            // a function outside the lists, an aggregate or an extension's
            None if func == "pg_function_is_visible" => {
                super::oid_names_something(oid, ctx).then_some(true)
            }
            None => None,
        },
    }
}

/// The schema of the object `oid` in the catalog `func` asks about, read
/// from that catalog's rows; `None` for an oid it does not hold.
fn builtin_schema(func: &str, oid: i64, cat: &spg_storage::Catalog) -> Option<i64> {
    use crate::system_catalog as sc;
    // the lists of built-ins that are all in pg_catalog, before building a
    // whole catalog per call
    let in_pg_catalog = match func {
        "pg_type_is_visible" => sc::builtin_type_oid_exists(oid),
        "pg_table_is_visible" => sc::CATALOG_RELATIONS.iter().any(|r| r.1 == oid),
        "pg_operator_is_visible" => sc::builtin_operators().any(|o| o.0 == oid),
        _ => false,
    };
    if in_pg_catalog {
        return Some(11);
    }
    // information_schema's own relations, without building pg_class
    let mut info = spg_sql::catalog_registry::INFORMATION_SCHEMA_RELATIONS.iter();
    if func == "pg_table_is_visible" && info.any(|r| r.1 == oid) {
        return Some(spg_sql::catalog_registry::INFORMATION_SCHEMA_OID);
    }
    let roles = crate::role_directory::RoleDirectory::for_shape_only();
    let ((schema, rows), column) = match func {
        "pg_function_is_visible" => {
            let row = sc::builtin_proc::row_of(cat, oid)?;
            (
                (sc::builtin_proc::pg_proc_schema(), alloc::vec![row]),
                "pronamespace",
            )
        }
        "pg_type_is_visible" => (sc::synth_pg_type(cat, &roles), "typnamespace"),
        "pg_table_is_visible" => (
            sc::synth_pg_class(cat, (0, Some(oid)), &roles),
            "relnamespace",
        ),
        "pg_operator_is_visible" => (sc::synth_pg_operator(cat, &roles), "oprnamespace"),
        "pg_opclass_is_visible" => (sc::synth_pg_opclass(cat), "opcnamespace"),
        "pg_opfamily_is_visible" => (sc::synth_pg_opfamily(cat), "opfnamespace"),
        "pg_statistics_obj_is_visible" => (
            sc::pg_statistic_ext::synth_pg_statistic_ext(cat, &roles),
            "stxnamespace",
        ),
        "pg_ts_config_is_visible" => (sc::synth_pg_ts_config(cat, &roles), "cfgnamespace"),
        "pg_ts_dict_is_visible" => (sc::synth_pg_ts_dict(cat, &roles), "dictnamespace"),
        "pg_ts_parser_is_visible" => (sc::synth_pg_ts_parser(cat), "prsnamespace"),
        "pg_ts_template_is_visible" => (sc::synth_pg_ts_template(cat), "tmplnamespace"),
        _ => return None,
    };
    let at = schema.iter().position(|c| c.name == column)?;
    let row = rows
        .iter()
        .find(|r| r.values.first() == Some(&Value::BigInt(oid)))?;
    match row.values.get(at)? {
        Value::BigInt(ns) => Some(*ns),
        _ => None,
    }
}

/// An object in `pg_catalog` is always found; one elsewhere when its
/// schema is on the search path.
fn schema_on_path(cat: &spg_storage::Catalog, ns: i64) -> bool {
    ns == 11
        || crate::system_catalog::schema_name_for_oid(cat, ns)
            .is_some_and(|name| cat.effective_search_path().contains(&name))
}
