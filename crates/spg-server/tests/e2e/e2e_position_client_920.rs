//! `position(a, b)` as a client sends it: a syntax error at the comma, as in
//! PostgreSQL 18.6 and MySQL 9.7.2, in quotes or behind `pg_catalog.` the
//! function, whose string comes first; and what a routine an older release
//! stored reads once a client creates it again.

use crate::common::{ChildGuard, ServerBuilder};
use crate::e2e_drop_column_920::one;
use crate::e2e_mysqlwire_query::{auth_open_mode, err_of, query_scalar};
use crate::e2e_position_upgrade_920::{copied, start};
use crate::e2e_table_locks_920::{connect, q};

const AT_THE_COMMA: &str = "42601 syntax error at or near \",\"";

#[test]
fn a_comma_in_a_bare_position_is_a_syntax_error() {
    let (child, addrs) = ServerBuilder::new().with_pgwire().spawn();
    let _child = ChildGuard(child);
    let mut s = connect(addrs.pgwire.as_ref().unwrap());
    q(&mut s, "CREATE TABLE t (a text)").unwrap();
    q(&mut s, "CREATE TABLE m (p int)").unwrap();
    for sql in [
        "SELECT position('ll', 'hello')",
        "SELECT Position ('ll', 'hello', 3)",
        "SELECT count(position('l', a)) FROM t",
        "SELECT * FROM position('ll', 'hello')",
        "SELECT 1 FROM t JOIN position('ll', 'hello') p ON true",
        "SELECT 1 FROM t, LATERAL position('ll', t.a) p",
        "SELECT * FROM ROWS FROM (position('ll', 'hello'))",
        "MERGE INTO m USING position('ll', 'hello') p ON true WHEN MATCHED THEN DO NOTHING",
        "INSERT INTO m VALUES (position('ll', 'hello'))",
        "CREATE VIEW v AS SELECT position('l', a) AS p FROM t",
        "CREATE FUNCTION f(s text) RETURNS int LANGUAGE sql AS 'SELECT position(''l'', s)'",
        "ALTER TABLE t ADD CHECK (position('l', a) = 3)",
        "PREPARE p AS SELECT position('ll', $1)",
    ] {
        assert_eq!(q(&mut s, sql).unwrap_err(), AT_THE_COMMA, "{sql}");
    }
    for (sql, want) in [
        ("SELECT position('ll' IN 'hello')", "3"),
        (
            "SELECT pg_catalog.position('hello', 'll'), \"position\"('ll', 'hello')",
            "3|0",
        ),
        ("SELECT * FROM pg_catalog.position('hello', 'll')", "3"),
        ("SELECT * FROM PG_CATALOG.Position('hello', 'll')", "3"),
        ("SELECT * FROM \"position\"('hello', 'll')", "3"),
        ("SELECT * FROM ROWS FROM (\"position\"('hello', 'll'))", "3"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    // a prepared statement and a cursor may still have the name
    for sql in [
        "PREPARE position(int, int) AS SELECT $1 + $2",
        "EXECUTE position(1, 2)",
    ] {
        q(&mut s, sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
}

#[test]
fn a_mysql_session_refuses_the_comma_too() {
    let (child, addrs) = ServerBuilder::new().with_mysqlwire().spawn();
    let _child = ChildGuard(child);
    let mut s = auth_open_mode(addrs.mysqlwire.as_ref().unwrap());
    let refused = err_of(&mut s, "SELECT position('ll', 'hello')");
    assert_eq!((refused.0, refused.1.as_str()), (1064, "42000"));
    assert!(refused.2.contains("near ', 'hello')'"), "{refused:?}");
    for sql in [
        "SELECT * FROM position('ll', 'hello')",
        "SELECT 1 FROM (SELECT 1 a) t JOIN position('ll', 'hello') p",
        "SELECT 1 FROM (SELECT 1 a) t, LATERAL position('ll', 'hello') p",
    ] {
        let refused = err_of(&mut s, sql);
        assert_eq!((refused.0, refused.1.as_str()), (1064, "42000"), "{sql}");
    }
    for sql in [
        "SELECT position('ll' IN 'hello')",
        "SELECT `position`('hello', 'll')",
    ] {
        assert_eq!(query_scalar(&mut s, sql), "3", "{sql}");
    }
}

#[test]
fn a_routine_created_again_from_its_definition() {
    let (child, mut s) = start(&copied("pg-ckpt"));
    let _child = ChildGuard(child);
    let again = |s: &mut std::net::TcpStream, name: &str| {
        let def = format!("SELECT pg_get_functiondef(oid) FROM pg_proc WHERE proname = '{name}'");
        let def = one(s, &def);
        q(s, &def).unwrap_or_else(|e| panic!("{name}: {e}: {def}"));
    };
    // its own calls were respelled, so they are what they were
    for name in [
        "sq_b", "sq_q", "sq_c", "pd_b", "pd_q", "pd_c", "g_db", "g_dq", "g_dc", "g_sb", "g_sq",
        "g_do", "g_u", "g_e", "g_two", "g_c", "hs", "he", "br_q", "br_b",
    ] {
        again(&mut s, name);
        assert_eq!(
            one(&mut s, &format!("SELECT {name}('hello')")),
            "3",
            "{name}"
        );
    }
    for name in ["pq_b", "pq_q", "pq_c"] {
        again(&mut s, name);
        assert_eq!(
            one(&mut s, &format!("SELECT {name}('hello')")),
            "33",
            "{name}"
        );
    }
    // a string it executes, held or received, is a client's from here on
    for name in ["g", "gx", "h", "ext", "exq", "ecfg", "exq2", "exb"] {
        again(&mut s, name);
    }
    let given = |call: &str| format!("'select {call}(''l'', ''hello'') as p'");
    for call in ["\"position\"", "pg_catalog.position"] {
        let text = given(call);
        for (sql, want) in [
            (format!("SELECT exq({text})"), "0"),
            (format!("SELECT exq2({text}, 'hello')"), "3"),
            (format!("SELECT exb({text})"), "0"),
        ] {
            assert_eq!(one(&mut s, &sql), want, "{sql}");
        }
    }
    for sql in ["g()", "gx()", "h()", "callq()", "ecfg(1)", "ecfg(2)"] {
        assert_eq!(one(&mut s, &format!("SELECT {sql}")), "0", "{sql}");
    }
    let rows = one(&mut s, "SELECT count(*) FROM src");
    let bare = given("position");
    for sql in [
        format!("SELECT exq({bare})"),
        format!("SELECT exq2({bare}, 'hello')"),
        format!("SELECT exb({bare})"),
        "SELECT ecfg(3)".into(),
        "INSERT INTO src VALUES ('insert into log values (''late_b'', position(''l'', ''hello''))')"
            .into(),
        "INSERT INTO src VALUES ('create function late_b(s text) returns int language sql as \
         ''select position(''''l'''', s)''')"
            .into(),
    ] {
        assert_eq!(q(&mut s, &sql).unwrap_err(), AT_THE_COMMA, "{sql}");
    }
    assert_eq!(one(&mut s, "SELECT count(*) FROM src"), rows);
    let quoted = "INSERT INTO src VALUES \
                  ('insert into log values (''late_q'', \"position\"(''l'', ''hello''))')";
    q(&mut s, quoted).unwrap();
    assert_eq!(one(&mut s, "SELECT n FROM log WHERE tag = 'late_q'"), "0");
    // what the changelog has the operator run before a dump
    let listed = q(
        &mut s,
        "select oid::regprocedure from pg_proc where prosrc ~* 'execute|prepare' \
         and pronamespace not in (select oid from pg_namespace \
         where nspname in ('pg_catalog', 'information_schema'))",
    )
    .unwrap();
    for name in [
        "g()",
        "gx()",
        "h()",
        "htop()",
        "mk()",
        "mkx()",
        "mkd()",
        "mks()",
        "mke()",
        "mkc()",
        "ext()",
        "exq(text)",
        "ecfg(integer)",
        "ext2()",
        "exq2(text,text)",
        "exb(text)",
    ] {
        assert!(listed.iter().any(|l| l == name), "{name}: {listed:?}");
    }
    for name in ["callq()", "hs(text)", "he(text)", "sq_b(text)"] {
        assert!(!listed.iter().any(|l| l == name), "{name}: {listed:?}");
    }
}
