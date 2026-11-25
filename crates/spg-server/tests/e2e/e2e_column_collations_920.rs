//! 9.2.0 — a COLLATE on a column whose type takes none is refused, an
//! enum's included, at the COLLATE it is written in; an array type and a
//! column's constraints may carry one. Expected values are PostgreSQL
//! 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_collation_is_where_its_type_takes_one() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    let cases: &[(&str, &str)] = &[
        ("create type mood as enum ('a', 'b')", ""),
        (
            "create table c1 (m mood collate \"C\")",
            "ERROR:  42804: collations are not supported by type mood",
        ),
        (
            "create table c2 (i int collate \"C\")",
            "ERROR:  42804: collations are not supported by type integer",
        ),
        (
            "create table c3 (t text collate \"C\", j jsonb collate \"C\")",
            "ERROR:  42804: collations are not supported by type jsonb",
        ),
        ("create domain dt as text collate \"C\"", ""),
        ("create table c4 (d dt)", ""),
        (
            "create table c5 (d int[] collate \"C\")",
            "ERROR:  42804: collations are not supported by type integer[]",
        ),
        ("create table c6 (d text[] collate \"C\")", ""),
        (
            "select 1::int collate \"C\"",
            "ERROR:  42804: collations are not supported by type integer",
        ),
        ("select 'x'::text collate \"C\"", "x"),
        ("create table c7 (i int)", ""),
        (
            "alter table c7 alter column i type bigint collate \"C\"",
            "ERROR:  42804: collations are not supported by type bigint",
        ),
        (
            "alter table c7 add column m mood collate \"C\"",
            "ERROR:  42804: collations are not supported by type mood",
        ),
        (
            "create table c16 (d text[] collate \"C\", e text not null collate \"C\", f text default 'x' collate pg_catalog.\"default\")",
            "",
        ),
        (
            "select attname, collname from pg_attribute a left join pg_collation c on c.oid = a.attcollation where attrelid = 'c16'::regclass and attnum > 0 order by attnum",
            "d|C\ne|C\nf|default",
        ),
        (
            "create table c19 (m int not null collate \"C\")",
            "ERROR:  42804: collations are not supported by type integer",
        ),
    ];
    for (sql, want) in cases {
        match want.strip_prefix("ERROR:  ") {
            Some(msg) => {
                let (code, got, position) = refused(&mut s, sql);
                assert_eq!(
                    format!("{code}: {got}"),
                    msg.lines().next().unwrap(),
                    "{sql}"
                );
                assert!(position.is_some(), "{sql}");
            }
            None => assert_eq!(ok(&mut s, sql).join("\n"), *want, "{sql}"),
        }
    }
}

#[test]
fn the_column_its_collate_is_on_is_pointed_at() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    let sql = "CREATE TABLE c3 (t text COLLATE \"C\", j jsonb COLLATE \"C\")";
    let (_, _, position) = refused(&mut s, sql);
    assert_eq!(
        position,
        Some((sql.rfind("COLLATE").unwrap() + 1).to_string())
    );
}
