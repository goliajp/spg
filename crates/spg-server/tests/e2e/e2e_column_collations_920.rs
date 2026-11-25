//! 9.2.0 — a COLLATE on a column whose type takes none is refused, an
//! enum's included, at the COLLATE it is written in; an array type and a
//! column's constraints may carry one. A domain keeps the COLLATE it
//! declares, and its columns and the casts to it collate by it. Expected
//! values are PostgreSQL 18.6's.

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

#[test]
fn an_enum_takes_no_collation() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create type mood as enum ('a', 'b')");
    ok(&mut s, "create table em (m mood)");
    for (sql, at) in [
        ("select 'a'::mood collate \"C\"", 18),
        ("select m collate \"C\" from em", 10),
        ("select 'a'::public.mood collate \"C\"", 25),
        ("select 1 from em order by 'a'::mood collate \"C\"", 37),
    ] {
        let (code, msg, position) = refused(&mut s, sql);
        assert_eq!(
            format!("{code}: {msg}"),
            "42804: collations are not supported by type mood",
            "{sql}"
        );
        assert_eq!(position, Some(at.to_string()), "{sql}");
    }
    assert_eq!(ok(&mut s, "select ('a'::mood)::text collate \"C\""), ["a"]);
}

#[test]
fn a_domain_keeps_its_collation() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let guard = crate::common::ChildGuard(child);
    ok(&mut s, "create type mood as enum ('a', 'b')");
    ok(&mut s, "create schema mood");
    for (sql, at, want) in [
        (
            "create domain dn as int collate \"C\"",
            "int",
            "42804: collations are not supported by type integer",
        ),
        (
            "create domain dm as mood collate \"C\"",
            "mood",
            "42804: collations are not supported by type mood",
        ),
        (
            "create domain mood.d as mood collate \"C\"",
            "mood collate",
            "42804: collations are not supported by type mood",
        ),
        (
            "create domain dd as text collate \"C\" collate \"POSIX\"",
            "collate \"POSIX\"",
            "42601: multiple COLLATE clauses not allowed",
        ),
    ] {
        let (code, msg, position) = refused(&mut s, sql);
        assert_eq!(format!("{code}: {msg}"), want, "{sql}");
        assert_eq!(
            position,
            Some((sql.find(at).unwrap() + 1).to_string()),
            "{sql}"
        );
    }
    for sql in [
        "create domain dc as text collate \"C\" default 'x'",
        "create domain dz as text not null collate \"C\"",
        "create domain dp as dc collate \"POSIX\"",
        "create domain dq as dc",
        "create domain de as text collate \"en_US\"",
        "create table t (a dc, b dc collate \"POSIX\", c dc[], d dq)",
        "insert into t values ('a', 'a', '{a}', 'a'), ('B', 'B', '{B}', 'B')",
        "alter table t add column e dc",
        "alter table t add column f text",
        "alter table t add column g text",
        "alter table t alter column f type dc",
        "alter table t alter column g type de",
        "update t set f = a, g = a",
        "checkpoint",
    ] {
        ok(&mut s, sql);
    }
    // what the domains keep is read back from the image after a kill
    drop(guard);
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let cases = [
        (
            "select typname, collname, typnotnull from pg_type t left join pg_collation c \
             on c.oid = t.typcollation where typname in ('dc', 'dp', 'dq', 'dz') order by 1",
            "dc|C|f\ndp|POSIX|f\ndq|C|f\ndz|C|t",
        ),
        (
            "select attname, collname from pg_attribute a left join pg_collation c \
             on c.oid = a.attcollation where attrelid = 't'::regclass and attnum > 0 order by attnum",
            "a|C\nb|POSIX\nc|C\nd|C\ne|C\nf|C\ng|en_US",
        ),
        (
            "select string_agg(a, ',' order by a), string_agg(b, ',' order by b), \
             string_agg(d, ',' order by d), string_agg(f, ',' order by f), \
             string_agg(g, ',' order by g) from t",
            "B,a|B,a|B,a|B,a|a,B",
        ),
        (
            "select collation for (a), collation for (a::text), collation for ('x'::dc), \
             collation for ('x'::dp) from t limit 1",
            "\"C\"|\"C\"|\"C\"|\"POSIX\"",
        ),
        (
            "select 'B'::dc < 'a', 'B'::dp < 'a'::text, upper('B'::dc) < 'a'",
            "t|t|t",
        ),
        (
            "select string_agg(x, ',' order by x), string_agg(y, ',' order by y) \
             from (values ('B'::dc, 'B'::de), ('a'::dc, 'a'::de)) v(x, y)",
            "B,a|a,B",
        ),
    ];
    for (sql, want) in cases {
        assert_eq!(ok(&mut s, sql).join("\n"), want, "{sql}");
    }
    let (code, msg, _) = refused(&mut s, "select 'B'::dc < 'a'::dp");
    assert_eq!(
        format!("{code}: {msg}"),
        "42P22: could not determine which collation to use for string comparison"
    );
}

#[test]
fn a_new_column_type_takes_a_collation_only_where_it_can() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create type mood as enum ('a', 'b')");
    ok(&mut s, "create domain di as int");
    ok(&mut s, "create table u (m text, n text, k text)");
    for (sql, shown) in [
        (
            "alter table u alter column m type mood collate \"C\"",
            "mood",
        ),
        ("alter table u alter column m type di collate \"C\"", "di"),
        (
            "alter table u alter column k type int collate \"C\"",
            "integer",
        ),
    ] {
        let (code, msg, _) = refused(&mut s, sql);
        assert_eq!(
            format!("{code}: {msg}"),
            format!("42804: collations are not supported by type {shown}"),
            "{sql}"
        );
    }
    ok(
        &mut s,
        "alter table u alter column n type text[] collate \"C\" using array[n]",
    );
    let got = ok(
        &mut s,
        "select attname, collname from pg_attribute a left join pg_collation c \
         on c.oid = a.attcollation where attrelid = 'u'::regclass and attnum > 0 order by attnum",
    );
    assert_eq!(got.join("\n"), "m|default\nn|C\nk|default");
}
