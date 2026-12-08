//! 9.2.0 — information_schema names a collation `CREATE COLLATION` made
//! by its own schema and name, as PostgreSQL 18.6 does, not by the locale
//! it performs: in `columns`, `domains`, `collations` and
//! `collation_character_set_applicability`. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn information_schema_names_a_user_collation_by_its_schema() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create schema s", ""),
            (
                "create collation s.sc (provider = icu, locale = 'de-DE')",
                "",
            ),
            (
                "create collation public.pc (provider = icu, locale = 'de-DE')",
                "",
            ),
            ("create domain dd as text collate s.sc", ""),
            (
                "create table t2 (a text collate s.sc, b text collate pg_catalog.\"C\", c text collate pc, d dd, e text collate \"en-US-x-icu\", f text)",
                "",
            ),
            (
                "select column_name, collation_catalog is not null, collation_schema, collation_name from information_schema.columns where table_name = 't2' order by ordinal_position",
                "a|t|s|sc\nb|t|pg_catalog|C\nc|t|public|pc\nd|t|s|sc\ne|t|pg_catalog|en-US-x-icu\nf|f|NULL|NULL",
            ),
            (
                "select domain_name, collation_schema, collation_name from information_schema.domains where domain_name = 'dd'",
                "dd|s|sc",
            ),
            (
                "select collation_schema, collation_name, pad_attribute from information_schema.collations where collation_schema <> 'pg_catalog' order by 2",
                "public|pc|NO PAD\ns|sc|NO PAD",
            ),
            (
                "select collation_schema, collation_name, character_set_name from information_schema.collation_character_set_applicability where collation_schema <> 'pg_catalog' order by 2",
                "public|pc|UTF8\ns|sc|UTF8",
            ),
        ],
    );
}
