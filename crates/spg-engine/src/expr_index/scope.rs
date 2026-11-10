//! The user functions an index expression may call, gathered where the
//! table is borrowed mutably out of the catalog that holds them.

use spg_storage::Table;

/// 8.0.3 — a catalog holding only `cat`'s user functions, for evaluating
/// index expressions while the table is borrowed mutably out of `cat`.
///
/// An index over a user function (`CREATE INDEX … (norm_name(name))`)
/// was keyed by an evaluator with no catalog, so the call named a
/// function that "does not exist" and every INSERT into the table failed.
/// `None` unless one of `table`'s index expressions names a user function
/// (every table, `None` for all of them), so an ordinary INSERT pays for
/// one scan of its own index list and nothing else.
pub(crate) fn function_scope(
    cat: &spg_storage::Catalog,
    table: Option<&str>,
) -> Option<spg_storage::Catalog> {
    if cat.functions().is_empty() {
        return None;
    }
    let calls_user_function = |t: &Table| {
        t.indices()
            .iter()
            .filter_map(|i| i.expression.as_deref())
            .any(|src| {
                cat.functions().values().any(|f| {
                    src.contains(&alloc::format!("{}(", spg_sql::namespace::bare_of(&f.name)))
                })
            })
    };
    match table {
        Some(name) if !cat.get(name).is_some_and(calls_user_function) => return None,
        None if !cat
            .table_names()
            .iter()
            .any(|n| cat.get(n).is_some_and(calls_user_function)) =>
        {
            return None;
        }
        _ => {}
    }
    Some(function_scope_all(cat))
}

/// Every user function of `cat`, in a catalog of their own.
pub(crate) fn function_scope_all(cat: &spg_storage::Catalog) -> spg_storage::Catalog {
    let mut scope = spg_storage::Catalog::new();
    for def in cat.functions().values() {
        // A signature the source catalog already holds once cannot collide.
        let _ = scope.create_function(def.clone(), true);
    }
    let _ = scope.set_db_collation(cat.db_collation());
    // a call is resolved by name, in this database and on this path
    scope.set_database(cat.effective_database());
    scope.set_search_path(cat.effective_search_path());
    scope
}
