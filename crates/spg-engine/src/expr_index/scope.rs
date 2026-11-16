//! The user functions an index expression may call, gathered where the
//! table is borrowed mutably out of the catalog that holds them.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::Table;

/// 8.0.3 — a catalog holding only `cat`'s user functions, for evaluating
/// index expressions while the table is borrowed mutably out of `cat`.
///
/// An index over a user function (`CREATE INDEX … (norm_name(name))`)
/// was keyed by an evaluator with no catalog, so the call named a
/// function that "does not exist" and every INSERT into the table failed.
/// `None` unless one of `table`'s index expressions names a user function,
/// so an ordinary INSERT pays for one scan of its own index list and
/// nothing else.
pub(crate) fn function_scope(
    cat: &spg_storage::Catalog,
    table: &str,
) -> Option<spg_storage::Catalog> {
    let sources = |t: &Table| {
        (t.indices().iter())
            .flat_map(|i| {
                i.expression
                    .iter()
                    .chain(i.extra_expressions.iter().flatten())
            })
            .cloned()
            .collect::<Vec<_>>()
    };
    scope_for(cat, table, cat.get(table).map(sources).unwrap_or_default())
}

/// The scope for an index on `table` about to be made from `written`, which
/// the table's index list does not hold yet.
pub(crate) fn new_index_scope<'e>(
    cat: &spg_storage::Catalog,
    table: &str,
    written: impl Iterator<Item = &'e spg_sql::ast::Expr>,
) -> Option<spg_storage::Catalog> {
    let held = cat.get(table).map(|t| t.indices().iter());
    let sources = (held.into_iter().flatten())
        .filter_map(|i| i.expression.clone())
        .chain(written.map(|e| alloc::format!("{e}")))
        .collect();
    scope_for(cat, table, sources)
}

/// Every user function of `cat`, in a catalog of their own, when `sources`
/// call one. When a function they reach reads relations, `cat` itself less
/// `writing`, the table borrowed mutably while the scope lives: sharing it
/// would copy it whole.
fn scope_for(
    cat: &spg_storage::Catalog,
    writing: &str,
    mut sources: Vec<String>,
) -> Option<spg_storage::Catalog> {
    let calls = |src: &str, f: &spg_storage::FunctionDef| {
        src.contains(&alloc::format!("{}(", spg_sql::namespace::bare_of(&f.name)))
    };
    let reads = |body: &str| {
        body.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|w| w.eq_ignore_ascii_case("from"))
    };
    // the functions the sources call, and those their bodies call in turn
    let mut reached: Vec<&spg_storage::FunctionDef> = Vec::new();
    while let Some(src) = sources.pop() {
        for f in cat.functions().values() {
            if !reached.iter().any(|r| core::ptr::eq(*r, f)) && calls(&src, f) {
                reached.push(f);
                sources.push(f.body.clone());
            }
        }
    }
    if reached.is_empty() {
        return None;
    }
    if reached.iter().any(|f| reads(&f.body)) {
        let mut scope = cat.clone();
        scope.drop_table(writing);
        return Some(scope);
    }
    let mut scope = spg_storage::Catalog::new();
    for def in cat.functions().values() {
        // A signature the source catalog already holds once cannot collide.
        let _ = scope.create_function(def.clone(), true);
    }
    let _ = scope.set_db_collation(cat.db_collation());
    // a call is resolved by name, in this database and on this path
    scope.set_database(cat.effective_database());
    scope.set_search_path(cat.effective_search_path());
    Some(scope)
}
