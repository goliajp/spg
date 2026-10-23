//! 9.2.0 — a PL/pgSQL function that changes a large object runs as one
//! that writes, as PostgreSQL 18.6 runs it: `PERFORM lo_create(x)`,
//! `r := lo_from_bytea(x, 'a')` and `RETURN lo_from_bytea(x, 'hello')`
//! answered `function lo_create(integer) does not exist` when a query
//! called the function, constant arguments too, on 9.1.0 as well.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_plpgsql_function_changes_large_objects() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "create table t (n int, o oid)",
        "insert into t values (1, null), (2, null)",
        "create function b(x int) returns int language plpgsql as \
         $$ begin perform lo_create(7000); return 1; end $$",
        "create function c(x int) returns int language plpgsql as \
         $$ begin perform lo_create(x); return 1; end $$",
        "create function w2(x oid) returns int language plpgsql as \
         $$ begin perform lo_create(x); return 1; end $$",
        "create function w3(x int) returns oid language plpgsql as \
         $$ declare r oid; begin r := lo_from_bytea(x, 'a'); return r; end $$",
        "create function mk(x int) returns oid language plpgsql as \
         $$ begin return lo_from_bytea(x, 'hello'); end $$",
        "create function e(x int) returns bytea language plpgsql as \
         $$ begin return lo_get(x); end $$",
        "create function rd(x oid) returns bytea language plpgsql as \
         $$ declare fd int; begin fd := lo_open(x, 262144); return loread(fd, 3); end $$",
    ] {
        ok(&mut s, sql);
    }
    let rows: [(&str, &[&str]); 12] = [
        ("select b(1)", &["1"]),
        ("select c(7001)", &["1"]),
        ("select e(7000)", &["\\x"]),
        ("select w2(6501)", &["1"]),
        ("select w3(6502)", &["6502"]),
        ("update t set o = mk(8000 + n)", &[]),
        ("select n, o from t order by n", &["1|8001", "2|8002"]),
        (
            "select n from t where mk(8100 + n) > 0 order by n",
            &["1", "2"],
        ),
        ("select rd(8001)", &["\\x68656c"]),
        ("begin read only", &[]),
        ("select rd(8002)", &["\\x68656c"]),
        ("rollback", &[]),
    ];
    for (sql, want) in rows {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    assert_eq!(
        ok(&mut s, "select oid from pg_largeobject_metadata order by 1"),
        [
            "6501", "6502", "7000", "7001", "8001", "8002", "8101", "8102"
        ]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
