//! The names of the tables a statement makes for its own run in the catalog
//! it writes. A transaction's copy keeps the key of each as changed, and at
//! COMMIT that key must lead to no table another session has made: each
//! takes a name no relation can have, and a client reads the written one.

use alloc::string::String;

pub(crate) use spg_sql::namespace::read_by as written;
use spg_sql::namespace::statement_name;
use spg_storage::Catalog;

const TRANSITION: &str = "transition";

/// The name a WITH query written as `name` is held under, the next one while
/// `taken` or a table of `cat` has it: a query a function's body runs, say.
pub(crate) fn with_query(cat: &Catalog, name: &str, taken: impl Fn(&str) -> bool) -> String {
    free(cat, "with", written(name), taken)
}

/// The name a trigger's query over its transition table `name` takes when
/// the statement it is given to has a query of that name.
pub(crate) fn given(name: &str) -> String {
    statement_name("given", name)
}

/// The name a MERGE holds its unmatched source rows under.
pub(super) fn unmatched(cat: &Catalog) -> String {
    free(cat, "merge", "unmatched", |_| false)
}

/// The name a trigger's transition rows are held under, `rows` telling them
/// from every other statement's.
pub(crate) fn transition(rows: &str) -> String {
    statement_name(TRANSITION, rows)
}

/// Whether `name` is one of [`transition`].
pub(crate) fn is_transition(name: &str) -> bool {
    name.starts_with(&statement_name(TRANSITION, ""))
}

fn free(cat: &Catalog, kind: &str, name: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut held = statement_name(kind, name);
    let mut n = 0usize;
    while cat.get(&held).is_some() || taken(&held) {
        n += 1;
        held = statement_name(&alloc::format!("{kind}_{n}"), name);
    }
    held
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_name_is_free_and_shows_what_was_written() {
        let mut cat = Catalog::new();
        let first = with_query(&cat, "b", |_| false);
        let sibling = with_query(&cat, "b", |k| k == first);
        let made = spg_storage::TableSchema::new(first.clone(), alloc::vec::Vec::new());
        cat.create_statement_table(made, spg_storage::shadowing::MadeIn::Written)
            .unwrap();
        let under_it = with_query(&cat, "b", |_| false);
        assert_eq!(sibling, under_it);
        assert_ne!(first, sibling);
        for name in [&first, &sibling] {
            assert_eq!(written(name), "b");
            assert!(!is_transition(name));
        }
        assert_eq!(written("b"), "b");
        let held = transition("1_0_insert_new");
        assert!(is_transition(&held) && !is_transition("1_0_insert_new"));
        assert_ne!(unmatched(&cat), with_query(&cat, "unmatched", |_| false));
    }
}
