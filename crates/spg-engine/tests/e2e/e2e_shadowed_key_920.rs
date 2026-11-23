//! 9.2.0 — a table's catalog key names that table, whatever the session's
//! search path would make of the same spelling.
//!
//! `public.t` is keyed `t`, and several places looked keys up by NAME, which
//! walks the search path: with `sa` ahead of `public`, `t` reached `sa.t`.

use crate::e2e_engine_handles_920::{cells, root, write, write_in};

/// A transaction that ran DDL commits by installing, for every table it
/// did not touch, the latest committed one — looked up by key.
#[test]
fn a_commit_keeps_a_shadowed_table_its_own() {
    let r = root();
    let mut a = r.connect();
    for sql in [
        "CREATE SCHEMA sa",
        "CREATE TABLE public.t (a int)",
        "CREATE TABLE sa.t (b text)",
        "INSERT INTO public.t VALUES (1), (2)",
        "INSERT INTO sa.t VALUES ('x')",
    ] {
        write(&mut a, sql);
    }
    let tx = a.alloc_tx_id();
    write_in(&mut a, tx, "SET search_path = sa, public").unwrap();
    write_in(&mut a, tx, "BEGIN").unwrap();
    write_in(&mut a, tx, "CREATE TABLE sa.other (c int)").unwrap();
    write_in(&mut a, tx, "COMMIT").unwrap();
    let mut b = r.connect();
    assert_eq!(
        cells(
            &mut b,
            "SELECT string_agg(a::text, ',' ORDER BY a) FROM public.t"
        ),
        "1,2"
    );
    assert_eq!(cells(&mut b, "SELECT string_agg(b, ',') FROM sa.t"), "x");
}

/// Every catalog answers about `public.t` when asked by its OID or by
/// `public`, with `sa.t` ahead of it on the path. PostgreSQL 18.6's answers;
/// the published 9.1.0 reported `sa.t`'s column, constraint and index.
#[test]
fn a_shadowed_table_is_described_as_itself() {
    let r = root();
    let mut a = r.connect();
    for sql in [
        "CREATE SCHEMA sa",
        "CREATE TABLE public.t (a int PRIMARY KEY CHECK (a > 0))",
        "CREATE TABLE sa.t (b text UNIQUE)",
        "INSERT INTO public.t VALUES (1), (2)",
        "INSERT INTO sa.t VALUES ('x')",
        "SET search_path = sa, public",
    ] {
        write(&mut a, sql);
    }
    for (sql, want) in [
        (
            "SELECT string_agg(attname, ',' ORDER BY attnum) FROM pg_attribute \
             WHERE attrelid = 'public.t'::regclass AND attnum > 0",
            "a",
        ),
        (
            "SELECT string_agg(conname, ',' ORDER BY conname) FROM pg_constraint \
             WHERE conrelid = 'public.t'::regclass",
            "t_a_check,t_a_not_null,t_pkey",
        ),
        (
            "SELECT string_agg(i.indexrelid::regclass::text, ',') FROM pg_index i \
             WHERE i.indrelid = 'public.t'::regclass",
            "t_pkey",
        ),
        (
            "SELECT string_agg(column_name, ',') FROM information_schema.columns \
             WHERE table_schema = 'public' AND table_name = 't'",
            "a",
        ),
    ] {
        assert_eq!(cells(&mut a, sql), want, "{sql}");
    }
    // A bare ANALYZE covers both tables, each as itself.
    write(&mut a, "ANALYZE");
    assert_eq!(
        cells(
            &mut a,
            "SELECT string_agg(schemaname || '.' || attname, ',' ORDER BY schemaname) \
             FROM pg_stats WHERE tablename = 't'"
        ),
        "public.a,sa.b"
    );
}

/// `ANALYZE t` names the table the path reaches, and only that one.
#[test]
fn analyze_by_a_bare_name_takes_the_table_the_path_reaches() {
    let r = root();
    let mut a = r.connect();
    for sql in [
        "CREATE SCHEMA sa",
        "CREATE TABLE public.t (a int)",
        "CREATE TABLE sa.t (b text)",
        "INSERT INTO public.t VALUES (1)",
        "INSERT INTO sa.t VALUES ('x')",
        "SET search_path = sa, public",
        "ANALYZE t",
    ] {
        write(&mut a, sql);
    }
    assert_eq!(
        cells(
            &mut a,
            "SELECT string_agg(schemaname || '.' || attname, ',') FROM pg_stats WHERE tablename = 't'"
        ),
        "sa.b"
    );
}
