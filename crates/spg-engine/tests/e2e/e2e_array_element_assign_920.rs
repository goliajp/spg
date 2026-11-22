//! 9.2.0 — `UPDATE … SET arr[i] = v` on a one-dimensional array of any
//! element type, as PostgreSQL 18.6 assigns it. SPG took only text, integer
//! and bigint arrays and refused every other (`numeric[]`, `boolean[]`,
//! `date[]`, …, 9.1.0 too), refused an array whose lower bound is not 1,
//! refused a subscript below 1, and made a NULL array `{NULL,NULL,5}` where
//! PostgreSQL makes it `[3:3]={5}`. Expected values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn an_element_of_any_array_is_assigned() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE aa (n numeric[], b bool[], d date[], f float8[], s smallint[], v varchar(5)[], u uuid[], j jsonb[])",
        "INSERT INTO aa VALUES ('{1.5,2}', '{t,f}', '{2020-01-01}', '{1.5}', '{1}', '{a}', \
         '{a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11}', '{\"{}\"}')",
        "UPDATE aa SET n[2] = 3.5",
        "UPDATE aa SET b[3] = true",
        "UPDATE aa SET d[2] = '2021-02-02'",
        "UPDATE aa SET f[1] = 2.5",
        "UPDATE aa SET s[2] = 7",
        "UPDATE aa SET v[2] = 'b'",
        "UPDATE aa SET u[1] = 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a12'",
        "UPDATE aa SET j[2] = '{\"a\":1}'",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    assert_eq!(
        run(&mut e, "SELECT * FROM aa"),
        "{1.5,3.5}|{t,f,t}|{2020-01-01,2021-02-02}|{2.5}|{1,7}|{a,b}|\
         {a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a12}|{\"{}\",\"{\\\"a\\\": 1}\"}"
    );
}

#[test]
fn an_assignment_moves_the_bounds_it_passes() {
    let mut e = Engine::new();
    for (sql, want) in [
        ("CREATE TABLE ar (id int, d int[])", ""),
        ("INSERT INTO ar VALUES (1, '[3:4]={5,6}')", ""),
        (
            "SELECT d, array_lower(d, 1), d[3] FROM ar",
            "[3:4]={5,6}|3|5",
        ),
        ("UPDATE ar SET d[1] = 9", ""),
        ("SELECT d FROM ar", "{9,NULL,5,6}"),
        ("UPDATE ar SET d[0] = 7", ""),
        ("SELECT d FROM ar", "[0:4]={7,9,NULL,5,6}"),
        ("CREATE TABLE ar2 (d int[])", ""),
        ("INSERT INTO ar2 VALUES (NULL)", ""),
        ("UPDATE ar2 SET d[-1] = 4", ""),
        ("SELECT d FROM ar2", "[-1:-1]={4}"),
        ("CREATE TABLE ar3 (d int[])", ""),
        ("INSERT INTO ar3 VALUES (NULL), ('{}')", ""),
        ("UPDATE ar3 SET d[3] = 5", ""),
        (
            "SELECT d, array_lower(d, 1) FROM ar3",
            "[3:3]={5}|3\n[3:3]={5}|3",
        ),
        ("CREATE TABLE q (d int[])", ""),
        ("INSERT INTO q VALUES (NULL)", ""),
        ("UPDATE q SET d[2:3] = ARRAY[7, 8]", ""),
        ("SELECT d, array_lower(d, 1) FROM q", "[2:3]={7,8}|2"),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
