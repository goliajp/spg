//! 9.2.0 — reading or assigning `rec.f` of a PL/pgSQL record that holds no
//! row yet fails with 55000 `record "r" is not assigned yet`, and with
//! 42703 `record "r" has no field "f"` when its row has no such column,
//! in an expression, a SQL statement and an assignment target, as
//! PostgreSQL 18.6 does. SPG answered 42P01 `missing FROM-clause entry`,
//! and the assignment made up a field.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_record_field_must_exist() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE t (a int, b text)");
    ok(&mut s, "INSERT INTO t VALUES (1, 'x')");
    let unassigned = "record \"r\" is not assigned yet";
    let no_q = "record \"r\" has no field \"q\"";
    for (body, code, msg) in [
        ("RAISE NOTICE '%', r.a;", "55000", unassigned),
        ("r.a := 1;", "55000", unassigned),
        (
            "SELECT 1 AS p INTO r; RAISE NOTICE '%', r.q;",
            "42703",
            no_q,
        ),
        ("SELECT 1 AS p INTO r; SELECT r.q INTO v;", "42703", no_q),
        (
            "SELECT 1 AS p INTO r; SELECT a INTO v FROM t WHERE a = r.q;",
            "42703",
            no_q,
        ),
        ("SELECT 1 AS p INTO r; r.q := 5;", "42703", no_q),
        (
            "SELECT 1 AS p, 2 AS q INTO r; SELECT 3 AS p INTO r; v := r.q;",
            "42703",
            no_q,
        ),
        (
            "FOR r IN SELECT a AS p FROM t LOOP v := r.q; END LOOP;",
            "42703",
            no_q,
        ),
        (
            "BEGIN DECLARE r int; BEGIN r := 1; END; END; v := r.a;",
            "55000",
            unassigned,
        ),
        ("DECLARE r int; BEGIN v := r.a; END;", "55000", unassigned),
        ("SELECT 1 AS p INTO r; UPDATE t SET a = r.q;", "42703", no_q),
        // an inner `r record` hides the outer row, and goes with its block
        (
            "SELECT 1 AS p INTO r; DECLARE r record; BEGIN v := r.p; END;",
            "55000",
            unassigned,
        ),
        (
            "SELECT 1 AS q INTO r; DECLARE r record; BEGIN SELECT 2 AS z INTO r; END; v := r.z;",
            "42703",
            "record \"r\" has no field \"z\"",
        ),
    ] {
        let sql = format!("DO $$ DECLARE r record; v int; BEGIN {body} END $$");
        let msgs = query(&mut s, &sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(&sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
    }
    let msgs = query(
        &mut s,
        "DO $$ DECLARE r record; BEGIN RAISE NOTICE '%', r.a; END $$",
    );
    let e = msgs.iter().find(|m| m.ty == b'E').unwrap();
    assert_eq!(
        field(&e.body, b'D').as_deref(),
        Some("The tuple structure of a not-yet-assigned record is indeterminate.")
    );
    // a field the row has reads and assigns as before
    let msgs = query(
        &mut s,
        "DO $$ DECLARE r record; BEGIN SELECT 1 AS p INTO r; r.p := r.p + 1; \
         DECLARE r record; BEGIN SELECT 5 AS z INTO r; END; RAISE NOTICE '%', r.p; END $$",
    );
    let notes: Vec<String> = msgs
        .iter()
        .filter(|m| m.ty == b'N')
        .filter_map(|m| field(&m.body, b'M'))
        .collect();
    assert_eq!(notes, ["2"]);
    child.kill().unwrap();
    child.wait().unwrap();
}
