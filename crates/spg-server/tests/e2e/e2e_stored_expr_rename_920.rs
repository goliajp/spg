//! A table's stored expressions follow a renamed or moved function or type.
//!
//! Defaults, generated columns, CHECK constraints, index keys and
//! predicates, policies and a domain's default kept the functions and types
//! they named by their old names: after `ALTER FUNCTION … RENAME TO` or
//! `ALTER TYPE … RENAME TO` every INSERT failed with "function … does not
//! exist" or "type … does not exist", `pg_get_expr` and
//! `pg_get_constraintdef` showed the old names, and `DROP FUNCTION` on the
//! renamed function went through while the table still called it.
//! Expected values are PostgreSQL 18.6's for the same statements; each state
//! is read again after the server is killed, and after a checkpoint and
//! another kill.

use std::net::TcpStream;

use crate::e2e_database_listing_900::open;

use crate::e2e_drop_column_920::{across_restarts, one, reconnect, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

fn exprs(s: &mut TcpStream, table: &str) -> String {
    one(
        s,
        &format!(
            "SELECT string_agg(pg_get_expr(adbin, adrelid), ' ; ' ORDER BY adnum) \
             FROM pg_catalog.pg_attrdef WHERE adrelid = '{table}'::regclass"
        ),
    )
}

fn checks(s: &mut TcpStream, table: &str) -> String {
    one(
        s,
        &format!(
            "SELECT string_agg(pg_get_constraintdef(oid), ' ; ' ORDER BY conname) \
             FROM pg_catalog.pg_constraint WHERE conrelid = '{table}'::regclass"
        ),
    )
}

fn indexes(s: &mut TcpStream, table: &str) -> String {
    one(
        s,
        &format!(
            "SELECT string_agg(pg_get_indexdef(indexrelid), ' ; ' ORDER BY indexrelid::regclass::text) \
             FROM pg_catalog.pg_index WHERE indrelid = '{table}'::regclass"
        ),
    )
}

#[test]
fn stored_expressions_follow_a_renamed_function_and_type() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s2",
        "CREATE TYPE mood AS ENUM ('a', 'b')",
        "CREATE DOMAIN dm AS int",
        "CREATE FUNCTION f(int) RETURNS int LANGUAGE sql IMMUTABLE AS 'SELECT $1 + 1'",
        "CREATE FUNCTION g(int) RETURNS int LANGUAGE sql IMMUTABLE AS 'SELECT $1 * 2'",
        "CREATE TABLE t (i int, m mood DEFAULT 'a', ms mood[] DEFAULT '{a}'::mood[], \
         d int DEFAULT f(1), n int DEFAULT 1::dm, gen int GENERATED ALWAYS AS (g(i)) STORED, \
         CHECK (f(i) > 0), CHECK (m <> 'b'::mood))",
        "CREATE INDEX t_fi ON t (f(i))",
        "CREATE INDEX t_gi ON t (g(i)) WHERE g(i) > 0",
        "ALTER TABLE t ENABLE ROW LEVEL SECURITY",
        "CREATE POLICY p ON t USING (g(i) > 0)",
        "CREATE DOMAIN dpos AS int DEFAULT g(3) CHECK (VALUE > 0)",
        "CREATE TABLE u (x dpos)",
        "ALTER FUNCTION f(int) RENAME TO f2",
        "ALTER FUNCTION g(int) SET SCHEMA s2",
        "ALTER TYPE mood RENAME TO mood2",
        "ALTER DOMAIN dm RENAME TO dm2",
    ] {
        ok(&mut s, sql);
    }
    let child = across_restarts(&dir, child, |s| {
        ok(s, "INSERT INTO t (i) VALUES (1)");
        ok(s, "INSERT INTO u DEFAULT VALUES");
        assert_eq!(
            one(
                s,
                "SELECT m || ',' || ms::text || ',' || d || ',' || n || ',' || gen FROM t LIMIT 1"
            ),
            "a,{a},2,1,2"
        );
        assert_eq!(one(s, "SELECT x FROM u LIMIT 1"), "6");
        assert_eq!(
            exprs(s, "t"),
            "'a'::mood2 ; '{a}'::mood2[] ; f2(1) ; (1)::dm2 ; s2.g(i)"
        );
        assert_eq!(
            checks(s, "t"),
            "CHECK ((f2(i) > 0)) ; CHECK ((m <> 'b'::mood2))"
        );
        assert_eq!(
            indexes(s, "t"),
            "CREATE INDEX t_fi ON public.t USING btree (f2(i)) ; \
             CREATE INDEX t_gi ON public.t USING btree (s2.g(i)) WHERE (s2.g(i) > 0)"
        );
        assert_eq!(
            one(
                s,
                "SELECT pg_get_expr(polqual, polrelid) FROM pg_policy WHERE polname = 'p'"
            ),
            "(s2.g(i) > 0)"
        );
        assert_eq!(
            one(
                s,
                "SELECT pg_get_expr(typdefaultbin, 0) FROM pg_type WHERE typname = 'dpos'"
            ),
            "s2.g(3)"
        );
        // as pg_dump reads them
        ok(s, "SET search_path = ''");
        assert_eq!(
            exprs(s, "public.t"),
            "'a'::public.mood2 ; '{a}'::public.mood2[] ; public.f2(1) ; (1)::public.dm2 ; s2.g(i)"
        );
        assert_eq!(
            checks(s, "public.t"),
            "CHECK ((public.f2(i) > 0)) ; CHECK ((m <> 'b'::public.mood2))"
        );
        assert_eq!(
            indexes(s, "public.t"),
            "CREATE INDEX t_fi ON public.t USING btree (public.f2(i)) ; \
             CREATE INDEX t_gi ON public.t USING btree (s2.g(i)) WHERE (s2.g(i) > 0)"
        );
        ok(s, "INSERT INTO public.t (i) VALUES (2)");
        ok(s, "RESET search_path");
    });
    let mut s = reconnect(&dir);
    let (e, detail) = err_detail(&mut s, "DROP FUNCTION f2(int)");
    assert_eq!(
        e,
        "2BP01 cannot drop function f2(integer) because other objects depend on it"
    );
    assert_eq!(
        detail,
        "default value for column d of table t depends on function f2(integer)\n\
         constraint t_i_check on table t depends on function f2(integer)\n\
         index t_fi depends on function f2(integer)"
    );
    ok(&mut s, "ALTER TYPE mood2 SET SCHEMA s2");
    let child = across_restarts(&dir, child, |s| {
        ok(s, "INSERT INTO t (i, m) VALUES (3, 'a')");
        assert_eq!(
            exprs(s, "t"),
            "'a'::s2.mood2 ; '{a}'::s2.mood2[] ; f2(1) ; (1)::dm2 ; s2.g(i)"
        );
        assert_eq!(
            checks(s, "t"),
            "CHECK ((f2(i) > 0)) ; CHECK ((m <> 'b'::s2.mood2))"
        );
        assert_eq!(one(s, "SELECT count(*) FROM t WHERE m = 'b'"), "0");
    });
    let mut child = child;
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A rename in one database leaves another database's namesake, and the
/// tables calling it, alone; `DROP FUNCTION` names only its own database's
/// dependents.
#[test]
fn a_rename_stays_in_its_database() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let setup = [
        "CREATE FUNCTION f(int) RETURNS int LANGUAGE sql IMMUTABLE AS 'SELECT $1 + 1'",
        "CREATE TABLE a (i int, d int DEFAULT f(1), CHECK (f(i) > 0))",
    ];
    for sql in setup {
        ok(&mut s, sql);
    }
    ok(&mut s, "CREATE DATABASE d2");
    let addr = std::fs::read_to_string(dir.join("addr")).unwrap();
    let mut s2 = open(&addr, "d2");
    for sql in setup {
        ok(&mut s2, sql);
    }
    ok(&mut s2, "ALTER FUNCTION f(int) RENAME TO f2");
    ok(&mut s2, "INSERT INTO a (i) VALUES (1)");
    let (e, detail) = err_detail(&mut s2, "DROP FUNCTION f2(int)");
    assert_eq!(
        e,
        "2BP01 cannot drop function f2(integer) because other objects depend on it"
    );
    assert_eq!(
        detail,
        "default value for column d of table a depends on function f2(integer)\n\
         constraint a_i_check on table a depends on function f2(integer)"
    );
    ok(&mut s, "INSERT INTO a (i) VALUES (1)");
    assert_eq!(exprs(&mut s, "a"), "f(1)");
    assert_eq!(checks(&mut s, "a"), "CHECK ((f(i) > 0))");
    let (_, detail) = err_detail(&mut s, "DROP FUNCTION f(int)");
    assert_eq!(
        detail,
        "default value for column d of table a depends on function f(integer)\n\
         constraint a_i_check on table a depends on function f(integer)"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
