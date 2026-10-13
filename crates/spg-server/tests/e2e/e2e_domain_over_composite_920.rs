//! 9.2.0 — a domain over a composite type. `CREATE DOMAIN d AS comp` was
//! refused as naming no type; PostgreSQL 18.6 makes it, and a column, a
//! cast or a function argument of the domain holds the row type's values
//! under the domain's NOT NULL, DEFAULT and CHECKs, `(VALUE).a` reading a
//! field. The type depends on the domain and the domain's columns on the
//! domain. Expected values are PostgreSQL 18.6's.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::{err, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_domain_holds_its_row_types_values() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE comp AS (a int, b text)",
        "CREATE DOMAIN dc AS comp NOT NULL",
        "CREATE DOMAIN dc2 AS comp CHECK ((VALUE).a > 0)",
        "CREATE DOMAIN dc3 AS comp DEFAULT ROW(7, 'd')",
        "CREATE DOMAIN dcc AS dc CHECK ((VALUE).b <> 'bad')",
        "CREATE TABLE t (x dc, y dc2, z dc3, w dcc)",
        "INSERT INTO t (x, y, w) VALUES (ROW(1, 'x'), ROW(2, 'y'), ROW(3, 'ok'))",
        "CREATE FUNCTION f(p dc3) RETURNS int LANGUAGE sql AS 'SELECT (p).a'",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "INSERT INTO t (x, y, w) VALUES (ROW(1, 'x'), ROW(-1, 'z'), ROW(3, 'ok'))",
            "value for domain dc2 violates check constraint \"dc2_check\"",
        ),
        (
            "INSERT INTO t (x, w) VALUES (NULL, ROW(2, 'ok'))",
            "domain dc does not allow null values",
        ),
        (
            "INSERT INTO t (x, w) VALUES (ROW(1, 'x'), ROW(2, 'bad'))",
            "value for domain dcc violates check constraint \"dcc_check\"",
        ),
        (
            "SELECT ROW(-1, 'x')::dc2",
            "value for domain dc2 violates check constraint \"dc2_check\"",
        ),
        (
            "DROP TYPE comp",
            "cannot drop type comp because other objects depend on it",
        ),
    ] {
        let e = err(&mut s, sql);
        assert!(e.contains(want), "{sql}: {e}");
    }
    // the columns depend on their domains, not on the row type under them
    let msgs = query(&mut s, "DROP TYPE comp");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("DROP TYPE comp");
    let detail = "type dc depends on type comp\ntype dcc depends on type dc\n\
                  column w of table t depends on type dcc\ncolumn x of table t depends on type dc\n\
                  type dc2 depends on type comp\ncolumn y of table t depends on type dc2\n\
                  type dc3 depends on type comp\ncolumn z of table t depends on type dc3\n\
                  function f(dc3) depends on type dc3";
    assert_eq!(field(&e.body, b'D').as_deref(), Some(detail));
    for (sql, want) in [
        (
            "SELECT x, y, z, w, (y).a, (z).b, (w).b FROM t",
            "(1,x)|(2,y)|(7,d)|(3,ok)|2|d|ok\n",
        ),
        (
            "SELECT pg_typeof(x), pg_typeof(y), pg_typeof((z).a) FROM t",
            "dc|dc2|integer\n",
        ),
        (
            "SELECT (ROW(1, 'x')::dc).b, pg_typeof(ROW(1, 'x')::dc), f(ROW(4, 'f')::dc3)",
            "x|dc|4\n",
        ),
        (
            "SELECT string_agg(typname || ':' || typtype::text || ':' || typbasetype::regtype, ',' \
             ORDER BY typname) FROM pg_type WHERE typname IN ('dc', 'dc2')",
            "dc:d:comp,dc2:d:comp\n",
        ),
        (
            "SELECT string_agg(format_type(atttypid, atttypmod), ',' ORDER BY attnum) \
             FROM pg_attribute WHERE attrelid = 't'::regclass AND attnum > 0",
            "dc,dc2,dc3,dcc\n",
        ),
        ("SELECT x = ROW(1, 'x')::comp FROM t", "t\n"),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "UPDATE t SET x = ROW(5, 'q')");
    assert_eq!(rows(&mut s, "SELECT x FROM t"), "(5,q)\n");
    child.kill().unwrap();
    child.wait().unwrap();
}
