//! 9.2.0 — a collation a column, domain or composite type declares must be
//! a pg_collation row or one a user made, exactly as written, as
//! PostgreSQL 18.6 requires: a locale's other spelling (`de_DE.utf8`,
//! `en_US.UTF-8`) is 42704, looked up before the type is asked whether it
//! takes a collation. Expected values are PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

fn missing(name: &str) -> String {
    format!("ERROR:  42704: collation \"{name}\" for encoding \"UTF8\" does not exist")
}

#[test]
fn a_declared_collation_is_named_as_pg_collation_lists_it() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    let (de, de_utf8) = (missing("de_DE"), missing("de_DE.utf8"));
    let (en_utf8, c_utf8) = (missing("en_US.UTF-8"), missing("C.UTF-8"));
    check(
        &mut s,
        &[
            ("create table t (a text)", ""),
            ("create table t3 (f text collate \"de_DE\")", &de),
            ("create table t4 (f text collate \"de_DE.utf8\")", &de_utf8),
            ("create table t5 (f text collate \"en_US.UTF-8\")", &en_utf8),
            ("create table t8 (f text collate \"C.UTF-8\")", &c_utf8),
            ("create table t10 (f int collate \"de_DE.utf8\")", &de_utf8),
            (
                "alter table t add column b text collate \"de_DE.utf8\"",
                &de_utf8,
            ),
            (
                "alter table t alter column a type text collate \"de_DE.utf8\"",
                &de_utf8,
            ),
            ("create domain d1 as text collate \"de_DE.utf8\"", &de_utf8),
            (
                "create type ct as (x text collate \"de_DE.utf8\")",
                &de_utf8,
            ),
            (
                "create table t7 (f text collate \"en_US\", g text collate \"en_US.utf8\", h text collate \"C.utf8\", i text collate \"ucs_basic\", j text collate \"de-DE-x-icu\", k text collate \"default\", l text collate \"unicode\", m text collate \"pg_c_utf8\")",
                "",
            ),
            ("create table t9 (f text collate \"de-x-icu\")", ""),
        ],
    );
}
