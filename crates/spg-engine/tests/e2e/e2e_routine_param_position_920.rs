//! 9.2.0 — a SQL routine's parameter written with the routine's name,
//! `f.v`, is read by its position in every body shape: a `RETURN`
//! expression, a string body of several statements, a body that writes, a
//! default argument, an OUT parameter, a procedure's IN and INOUT ones, an
//! unnamed parameter before it; an alias named like the routine still
//! wins. A `schema.table` item of a FROM list is read by its name in a
//! `RETURN` subquery and a procedure too. Expected values are PostgreSQL
//! 18.6's.

use crate::harness_920::check;

#[test]
fn a_parameter_named_by_the_routine_is_read_by_position_in_every_body() {
    check(&[
        ("CREATE TABLE t(v int, w text)", "CREATE TABLE"),
        ("INSERT INTO t VALUES (1,'a'),(2,'b')", "INSERT 0 2"),
        ("CREATE TABLE log1(x int)", "CREATE TABLE"),
        (
            "CREATE FUNCTION q1(v int) RETURNS int LANGUAGE sql RETURN q1.v + 1",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION ff(ff int) RETURNS bigint LANGUAGE sql \
             BEGIN ATOMIC SELECT count(*) FROM t WHERE t.v = ff.ff; END",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION dd(a int, v int DEFAULT 2) RETURNS bigint LANGUAGE sql \
             BEGIN ATOMIC SELECT count(*) FROM t WHERE t.v = dd.v AND dd.a = 0; END",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION oo(v int, OUT n bigint) LANGUAGE sql \
             BEGIN ATOMIC SELECT count(*) FROM t WHERE t.v = oo.v; END",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION ms(v int) RETURNS bigint LANGUAGE sql \
             AS 'SELECT 1; SELECT count(*) FROM t WHERE t.v = ms.v'",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION w9(v int) RETURNS int LANGUAGE sql BEGIN ATOMIC \
             INSERT INTO log1 SELECT t.v FROM t WHERE t.v = w9.v RETURNING x; END",
            "CREATE FUNCTION",
        ),
        (
            "CREATE PROCEDURE pio(INOUT v int) LANGUAGE sql \
             BEGIN ATOMIC SELECT pio.v * 10; END",
            "CREATE PROCEDURE",
        ),
        (
            "CREATE PROCEDURE ps(v int) LANGUAGE sql \
             AS 'INSERT INTO log1 SELECT t.v FROM t WHERE t.v = ps.v'",
            "CREATE PROCEDURE",
        ),
        (
            "CREATE FUNCTION pl(v int) RETURNS bigint LANGUAGE plpgsql AS \
             $$ BEGIN RETURN (SELECT count(*) FROM t WHERE t.v = pl.v); END $$",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION tw(double precision, v int) RETURNS bigint LANGUAGE sql \
             BEGIN ATOMIC SELECT count(*) FROM t WHERE t.v = tw.v AND $1 > 0; END",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION xt(text, v int) RETURNS bigint LANGUAGE sql \
             BEGIN ATOMIC SELECT count(*) FROM t WHERE t.v = xt.v AND t.w = $1; END",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION ss(v int) RETURNS SETOF text LANGUAGE sql \
             AS 'SELECT t.w FROM t WHERE t.v = ss.v'",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION al(v int) RETURNS bigint LANGUAGE sql \
             BEGIN ATOMIC SELECT count(*) FROM t AS al WHERE al.v = 1; END",
            "CREATE FUNCTION",
        ),
        ("SELECT q1(4)", "5"),
        ("SELECT ff(1), ff(9)", "1|0"),
        ("SELECT dd(0), dd(0, 1), dd(0, 9), dd(1)", "1|1|0|0"),
        ("SELECT oo(1), oo(9)", "1|0"),
        ("SELECT ms(1), ms(9)", "1|0"),
        ("SELECT w9(2)", "2"),
        ("SELECT count(*) FROM log1", "1"),
        ("DELETE FROM log1", "DELETE 1"),
        ("CALL pio(3)", "30"),
        ("CALL ps(1)", "CALL"),
        ("SELECT x FROM log1", "1"),
        ("SELECT pl(1), pl(9)", "1|0"),
        ("SELECT tw(1.0, 1), tw(1.0, 9)", "1|0"),
        ("SELECT xt('a', 1), xt('b', 1)", "1|0"),
        ("SELECT * FROM ss(2)", "b"),
        ("SELECT al(2)", "1"),
    ]);
}

#[test]
fn a_schema_qualified_list_item_is_read_by_its_name_in_every_body() {
    check(&[
        ("CREATE SCHEMA s2", "CREATE SCHEMA"),
        ("CREATE TABLE t(v int, w text)", "CREATE TABLE"),
        ("CREATE TABLE s2.u(v int)", "CREATE TABLE"),
        ("CREATE TABLE log1(x int)", "CREATE TABLE"),
        ("INSERT INTO t VALUES (1,'a'),(2,'b')", "INSERT 0 2"),
        ("INSERT INTO s2.u VALUES (20),(2)", "INSERT 0 2"),
        (
            "CREATE FUNCTION r3() RETURNS bigint LANGUAGE sql \
             RETURN (SELECT count(*) FROM s2.u, t WHERE u.v = t.v)",
            "CREATE FUNCTION",
        ),
        (
            "CREATE PROCEDURE pl3() LANGUAGE sql BEGIN ATOMIC \
             INSERT INTO log1 SELECT u.v FROM s2.u, t WHERE u.v = t.v; END",
            "CREATE PROCEDURE",
        ),
        (
            "CREATE FUNCTION fq() RETURNS SETOF int LANGUAGE sql \
             AS 'SELECT s2.u.v FROM s2.u, t WHERE s2.u.v = t.v'",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION jn() RETURNS bigint LANGUAGE sql BEGIN ATOMIC SELECT count(*) \
             FROM t, s2.u JOIN t AS t2 ON u.v = t2.v WHERE u.v = t.v; END",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION pa(k int) RETURNS bigint LANGUAGE sql BEGIN ATOMIC \
             SELECT count(*) FROM s2.u, t WHERE u.v = t.v AND t.v = pa.k; END",
            "CREATE FUNCTION",
        ),
        (
            "CREATE FUNCTION sq() RETURNS bigint LANGUAGE sql BEGIN ATOMIC \
             SELECT (SELECT count(*) FROM s2.u, t WHERE u.v = t.v); END",
            "CREATE FUNCTION",
        ),
        ("SELECT r3()", "1"),
        ("CALL pl3()", "CALL"),
        ("SELECT x FROM log1", "2"),
        ("SELECT * FROM fq()", "2"),
        ("SELECT jn()", "1"),
        ("SELECT pa(2), pa(1)", "1|0"),
        ("SELECT sq()", "1"),
    ]);
}
