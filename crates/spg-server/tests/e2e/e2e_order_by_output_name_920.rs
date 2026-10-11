//! 9.2.0 — `ORDER BY <name>` names an output column before an input one.
//! `SELECT lj.id FROM lj JOIN lk ON lk.id = lj.id ORDER BY id` said
//! `column reference "id" is ambiguous`: the output named `id` is `lj.id`,
//! but a qualified column item was never bound by its name. `count(*)` is
//! the output `count`, and two different outputs of one name are refused
//! as PostgreSQL 18.6 refuses them. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_order_by_name_is_the_output_column() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE lj (id int, val int)",
        "CREATE TABLE lk (id int, vals int)",
        "INSERT INTO lj VALUES (1, 2), (2, 3)",
        "INSERT INTO lk VALUES (1, 10), (2, 20)",
    ] {
        ok(&mut s, sql);
    }
    let on = "FROM lj JOIN lk ON lk.id = lj.id";
    for (sql, want) in [
        (format!("SELECT lj.id {on} ORDER BY id DESC"), "2,1"),
        (format!("SELECT lk.vals {on} ORDER BY vals DESC"), "20,10"),
        (format!("SELECT lj.id::text {on} ORDER BY id DESC"), "2,1"),
        ("SELECT lj.val FROM lj ORDER BY val DESC".into(), "3,2"),
        ("SELECT x.id FROM lj x ORDER BY id DESC".into(), "2,1"),
    ] {
        assert_eq!(one(&mut s, &sql), want, "{sql}");
    }
    for (sql, want) in [
        (
            "SELECT count(*), max(id) FROM lj GROUP BY val ORDER BY count, max",
            "1|1,1|2",
        ),
        ("SELECT id, lj.id FROM lj ORDER BY id DESC", "2|2,1|1"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    for (sql, name) in [
        (format!("SELECT lj.id, lk.id {on} ORDER BY id"), "id"),
        (
            "SELECT count(*), count(val) FROM lj ORDER BY count".into(),
            "count",
        ),
    ] {
        let want = format!("42702 ORDER BY \"{name}\" is ambiguous");
        assert_eq!(err(&mut s, &sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
