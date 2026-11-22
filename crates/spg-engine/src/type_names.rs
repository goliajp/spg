//! Whether a name is a built-in type's, for a host that has no catalog to
//! ask: a name that is not one may be a domain over the type an error names.

/// Whether `name` (`int4`, `text`, `character varying`, an extension's
/// `vector`) names a type that is not made with CREATE DOMAIN.
#[must_use]
pub fn is_builtin(name: &str) -> bool {
    crate::conversions::type_name_to_data_type(name).is_some()
        || crate::conversions::regtype_name_to_oid(name).is_some()
        || spg_sql::namespace::is_extension_type(name)
}
