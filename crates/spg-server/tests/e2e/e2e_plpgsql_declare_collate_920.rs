//! 9.2.0 — a PL/pgSQL variable declared with `COLLATE` compares under
//! that collation, as on PostgreSQL 18.6; a type with no collation and a
//! collation that does not exist are refused. SPG refused the declaration
//! as a syntax error. Without one, a body's text compares under the
//! database's collation; SPG compared it byte by byte.

use crate::common;
use crate::e2e_copy_903::{ok, open, rows, run};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_variable_compares_under_its_collation() {
    // a database whose own collation orders 'a' before 'B', so "C" differs
    let dir = unique_dir();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .env("SPG_LC_COLLATE", "en_US.utf8")
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for (sql, want) in [
        (
            "DO $$ DECLARE c text COLLATE \"C\" := 'a'; BEGIN RAISE NOTICE '%', c < 'B'; END $$",
            "f",
        ),
        (
            "DO $$ DECLARE c text COLLATE \"C\" := 'a'; d text COLLATE \"C\" := 'B'; \
             BEGIN RAISE NOTICE '%', c < d; END $$",
            "f",
        ),
        (
            "DO $$ DECLARE c text := 'a'; BEGIN RAISE NOTICE '% %', c < 'B', 'a'::text < 'B'; END $$",
            "t t",
        ),
        (
            "DO $$ DECLARE c varchar(5) COLLATE \"C\" NOT NULL := 'z'; BEGIN RAISE NOTICE '%', c; END $$",
            "z",
        ),
    ] {
        let r = run(&mut s, sql, "");
        assert!(r.error.is_none(), "{sql}: {:?}", r.error);
        assert_eq!(r.notices, [want], "{sql}");
    }
    ok(
        &mut s,
        "CREATE FUNCTION cl() RETURNS bool LANGUAGE plpgsql \
         AS $$ DECLARE c text COLLATE \"C\" := 'a'; BEGIN RETURN c < 'B'; END $$",
    );
    ok(
        &mut s,
        "CREATE FUNCTION dl() RETURNS bool LANGUAGE plpgsql \
         AS $$ DECLARE c text := 'a'; BEGIN RETURN c < 'B'; END $$",
    );
    assert_eq!(rows(&mut s, "SELECT cl(), dl()"), "f|t\n");
    for (sql, code, msg) in [
        (
            "DO $$ DECLARE c int COLLATE \"C\" := 1; BEGIN NULL; END $$",
            "42804",
            "collations are not supported by type integer",
        ),
        (
            "DO $$ DECLARE c text COLLATE \"nope\" := 'a'; BEGIN NULL; END $$",
            "42704",
            "collation \"nope\" for encoding \"UTF8\" does not exist",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
    }
}
