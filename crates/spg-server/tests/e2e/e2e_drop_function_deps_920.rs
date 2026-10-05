//! 9.2.0 — `DROP FUNCTION` refuses while a view, a materialized view, a
//! column default, a CHECK constraint or an expression index calls the
//! function, and CASCADE takes them, as on PostgreSQL. SPG dropped the
//! function and left each of them calling a function that was gone. A
//! call is matched to the overload it resolves to, so dropping another
//! overload of the same name is not refused. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_collations_920::notices;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

fn refused(f: &str) -> String {
    format!("2BP01 cannot drop function {f} because other objects depend on it")
}

#[test]
fn what_calls_a_function_holds_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE FUNCTION f1(int) RETURNS int LANGUAGE sql AS 'SELECT $1 + 1'",
        "CREATE VIEW v1 AS SELECT f1(1) AS x",
        "CREATE MATERIALIZED VIEW m1 AS SELECT f1(2) AS y",
        "CREATE FUNCTION f2() RETURNS int LANGUAGE sql AS 'SELECT 2'",
        "CREATE TABLE t2 (a int DEFAULT f2(), b int CHECK (b < f2()), c int)",
        "ALTER TABLE t2 ADD CONSTRAINT named_ck CHECK (c > f2())",
        "CREATE FUNCTION f3() RETURNS int LANGUAGE sql AS 'SELECT 3'",
        "CREATE VIEW v3 AS SELECT f3() AS z",
        "CREATE VIEW v4 AS SELECT z FROM v3",
        "CREATE FUNCTION f4() RETURNS int LANGUAGE sql AS 'SELECT 4'",
        "CREATE INDEX ON t2 ((a + f4()))",
    ] {
        ok(&mut s, sql);
    }
    for (sql, f, detail) in [
        (
            "DROP FUNCTION f1(int)",
            "f1(integer)",
            "view v1 depends on function f1(integer)\n\
             materialized view m1 depends on function f1(integer)",
        ),
        (
            "DROP FUNCTION f1",
            "f1(integer)",
            "view v1 depends on function f1(integer)\n\
             materialized view m1 depends on function f1(integer)",
        ),
        (
            "DROP FUNCTION f2()",
            "f2()",
            "default value for column a of table t2 depends on function f2()\n\
             constraint t2_b_check on table t2 depends on function f2()\n\
             constraint named_ck on table t2 depends on function f2()",
        ),
        (
            "DROP FUNCTION f3()",
            "f3()",
            "view v3 depends on function f3()\nview v4 depends on view v3",
        ),
        (
            "DROP FUNCTION f4()",
            "f4()",
            "index t2_expr_idx depends on function f4()",
        ),
    ] {
        assert_eq!(
            err_detail(&mut s, sql),
            (refused(f), detail.into()),
            "{sql}"
        );
    }
    assert_eq!(
        notices(&mut s, "DROP FUNCTION f1(int) CASCADE"),
        [(
            "drop cascades to 2 other objects".into(),
            "drop cascades to view v1\ndrop cascades to materialized view m1".into()
        )]
    );
    assert_eq!(
        notices(&mut s, "DROP FUNCTION f2() CASCADE"),
        [(
            "drop cascades to 3 other objects".into(),
            "drop cascades to default value for column a of table t2\n\
             drop cascades to constraint t2_b_check on table t2\n\
             drop cascades to constraint named_ck on table t2"
                .into()
        )]
    );
    assert_eq!(
        notices(&mut s, "DROP FUNCTION f3() CASCADE"),
        [(
            "drop cascades to 2 other objects".into(),
            "drop cascades to view v3\ndrop cascades to view v4".into()
        )]
    );
    // what CASCADE took is gone, and the table works without it
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FROM pg_class WHERE relname IN ('v1', 'm1', 'v3', 'v4')"
        ),
        "0"
    );
    ok(&mut s, "DROP FUNCTION f4() CASCADE");
    ok(&mut s, "INSERT INTO t2 VALUES (DEFAULT, 9, 0)");
    assert_eq!(one(&mut s, "SELECT * FROM t2"), "NULL|9|0");
    let _ = child.kill();
}

#[test]
fn only_the_overload_a_call_resolves_to_is_held() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE FUNCTION f5(int) RETURNS int LANGUAGE sql AS 'SELECT $1'",
        "CREATE FUNCTION f5(text) RETURNS text LANGUAGE sql AS 'SELECT $1'",
        "CREATE VIEW v5 AS SELECT f5('a'::text) AS q",
        "DROP FUNCTION f5(int)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err_detail(&mut s, "DROP FUNCTION f5(text)"),
        (
            refused("f5(text)"),
            "view v5 depends on function f5(text)".into()
        )
    );
    let _ = child.kill();
}
