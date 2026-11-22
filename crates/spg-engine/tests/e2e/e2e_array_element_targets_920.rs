//! 9.2.0 — an element of an array column, or a field of one, as an INSERT
//! column list entry (`d[3]`, `d[1].a`) and as an UPDATE target
//! (`SET d[1].b = v`), as PostgreSQL 18.6 takes them: from a NULL array the
//! elements start at their subscripts (`[2:2]={"(,x)"}`), and an element's
//! fields set one after another build one element. SPG answered a syntax
//! error for each. Expected values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn an_element_and_its_fields_are_targets() {
    let mut e = Engine::new();
    for (sql, want) in [
        ("CREATE TYPE p AS (a int, b text)", ""),
        ("CREATE TABLE w (id int, d p[])", ""),
        ("INSERT INTO w (id, d[1].a) VALUES (1, 5)", ""),
        ("INSERT INTO w (id, d[2].b) VALUES (2, 'x')", ""),
        ("INSERT INTO w (id, d[1].a, d[1].b) VALUES (3, 5, 'x')", ""),
        ("INSERT INTO w (id, d[1].a, d[3].b) VALUES (4, 6, 'y')", ""),
        ("INSERT INTO w (id, d[2]) VALUES (5, ROW(7, 'z'))", ""),
        (
            "SELECT id, d, array_lower(d, 1) FROM w ORDER BY id",
            "1|{\"(5,)\"}|1\n2|[2:2]={\"(,x)\"}|2\n3|{\"(5,x)\"}|1\n\
             4|{\"(6,)\",NULL,\"(,y)\"}|1\n5|[2:2]={\"(7,z)\"}|2",
        ),
        ("UPDATE w SET d[1].b = 'q' WHERE id = 1", ""),
        ("UPDATE w SET d[3].a = 9 WHERE id = 2", ""),
        ("UPDATE w SET d[1].a = 10, d[1].b = 'k' WHERE id = 3", ""),
        ("UPDATE w SET d[2].a = 11 WHERE id = 5", ""),
        (
            "SELECT id, d FROM w WHERE id IN (1, 2, 3, 5) ORDER BY id",
            "1|{\"(5,q)\"}\n2|[2:3]={\"(,x)\",\"(9,)\"}\n3|{\"(10,k)\"}\n5|[2:2]={\"(11,z)\"}",
        ),
        (
            "INSERT INTO w (id, d, d[1].a) VALUES (6, NULL, 1)",
            "ERROR:  42701: column \"d\" specified more than once",
        ),
        (
            "INSERT INTO w (id, d[1].nope) VALUES (6, 1)",
            "ERROR:  42703: cannot assign to field \"nope\" of column \"d\" because there is no such column in data type p",
        ),
        ("CREATE TABLE ar (id int, d int[])", ""),
        ("INSERT INTO ar (id, d[3]) VALUES (1, 5)", ""),
        ("INSERT INTO ar (id, d[2], d[4]) VALUES (2, 5, 6)", ""),
        (
            "SELECT d FROM ar ORDER BY id",
            "[3:3]={5}\n[2:4]={5,NULL,6}",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
