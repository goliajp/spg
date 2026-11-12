//! The clock calls a user function answers instead of the clock.

use alloc::string::String;
use alloc::vec::Vec;

use super::ahead_of_catalog;

/// The names of the argument-less user functions a search path puts ahead
/// of `pg_catalog`: a `now()` among them is the user's, not the clock's.
/// `pg_catalog` has no function behind a clock keyword, so a called
/// `"current_date"()` is the user's from anywhere on the path.
pub(crate) fn clock_names_taken(cat: &spg_storage::Catalog, raw: Option<&str>) -> Vec<String> {
    let ahead = ahead_of_catalog(raw);
    let path = crate::acl::schema_gate::path::entries(raw.unwrap_or("\"$user\", public"));
    cat.functions()
        .values()
        .filter(|f| {
            let schema = spg_sql::namespace::schema_of(&f.name);
            let keyword = matches!(
                spg_sql::namespace::bare_of(&f.name),
                "current_date"
                    | "current_time"
                    | "current_timestamp"
                    | "localtime"
                    | "localtimestamp"
            );
            let seen = if keyword { &path } else { &ahead };
            seen.iter().any(|s| s.eq_ignore_ascii_case(schema))
                && spg_storage::signature::identity_types(&f.args_repr).is_empty()
        })
        .map(|f| String::from(spg_sql::namespace::bare_of(&f.name)))
        .collect()
}
