//! 9.2.0 — a type's name reads with its schema only when the search path
//! would not find it bare, and a bare built-in name is the built-in type.
//!
//! `'bl.mood'::regtype` kept `bl.` with `bl` on the path, a `public` type
//! another schema hid read bare, and `'int4'::regtype` named a user type
//! `bl.int4` ahead of `integer`. Expected values are PostgreSQL 18.6's.

use crate::common;
use crate::e2e_error_position_900::{open, run};
use crate::e2e_table_locks_920::ok;

#[test]
fn regtype_reads_as_the_path_sees_it() {
    let dir = common::tmp_base().join(format!("spg-e2e-regtype-vis-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE SCHEMA bl",
        "CREATE TYPE bl.mood AS ENUM ('a')",
        "CREATE TYPE public.color AS ENUM ('r')",
        "CREATE TYPE bl.int4 AS ENUM ('x')",
        "CREATE TYPE bl.color AS ENUM ('g')",
        "SET search_path = bl, public",
    ] {
        run(&mut s, sql);
    }
    // casts first: before any regtype column exists, a value keeps the
    // name the cast gave it
    for (sql, want) in [
        (
            "SELECT 'bl.mood'::regtype, 'mood'::regtype, 'public.color'::regtype, \
             'color'::regtype, 'bl.int4'::regtype, 'int4'::regtype",
            "mood|mood|public.color|color|bl.int4|integer",
        ),
        (
            "SELECT 'mood[]'::regtype, 'public.color[]'::regtype",
            "mood[]|public.color[]",
        ),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    // a stored value is named against the path of the statement reading it
    run(&mut s, "RESET search_path");
    run(&mut s, "CREATE TABLE rt (t regtype)");
    run(
        &mut s,
        "INSERT INTO rt VALUES ('bl.mood'), ('public.color'), ('bl.color')",
    );
    let read = "SELECT string_agg(t::text, ',' ORDER BY t::oid) FROM rt";
    assert_eq!(ok(&mut s, read), ["bl.mood,color,bl.color"]);
    run(&mut s, "SET search_path = bl, public");
    assert_eq!(ok(&mut s, read), ["mood,public.color,color"]);
}
