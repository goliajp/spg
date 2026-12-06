//! 9.2.0 — a column a subquery reads that neither it nor any statement
//! around it has is refused before any row is read. Over an empty outer
//! table `… WHERE EXISTS (SELECT 1 FROM lk WHERE nosuch = 1)` answered no
//! rows, and the same in a DELETE or UPDATE answered `DELETE 0` /
//! `UPDATE 0`. A correlated name still resolves outward, and a qualifier
//! answers from the nearest item of its name. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_scalar_subquery_with_the_wrong_number_of_columns_is_a_syntax_error() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE e1 (a int)");
    ok(&mut s, "INSERT INTO e1 VALUES (1)");
    for sql in [
        "SELECT * FROM e1 WHERE (SELECT 1, 2) = 1",
        "UPDATE e1 SET a = 2 WHERE (SELECT 1, 2) = 1",
        "SELECT (SELECT a, a + 1 FROM e1)",
        "SELECT (SELECT FROM e1)",
    ] {
        assert_eq!(
            err(&mut s, sql),
            "42601 subquery must return only one column",
            "{sql}"
        );
    }
}

#[test]
fn a_subquery_reads_only_columns_in_scope() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE lj (id int, val int, name text)");
    ok(&mut s, "CREATE TABLE lk (id int, vals int)");
    let nosuch = "42703 column \"nosuch\" does not exist";
    let refused = [
        (
            "SELECT (SELECT max(vals) FROM lk WHERE lk.id = nosuch) FROM lj",
            nosuch,
        ),
        (
            "SELECT (SELECT max(vals) FROM lk WHERE lk.id = lj.nosuch) FROM lj",
            "42703 column lj.nosuch does not exist",
        ),
        (
            "SELECT (SELECT max(vals) FROM lk WHERE lk.nosuch = lj.id) FROM lj",
            "42703 column lk.nosuch does not exist",
        ),
        (
            "SELECT 1 FROM lj WHERE EXISTS (SELECT 1 FROM lk WHERE nosuch = 1)",
            nosuch,
        ),
        (
            "SELECT 1 FROM lj WHERE EXISTS (SELECT 1 FROM lk WHERE EXISTS \
             (SELECT 1 FROM lk k2 WHERE k2.id = nosuch))",
            nosuch,
        ),
        (
            "DELETE FROM lj WHERE val IN (SELECT vals FROM lk WHERE nosuch = 1)",
            nosuch,
        ),
        (
            "UPDATE lj SET val = 1 WHERE val IN (SELECT vals FROM lk WHERE nosuch = 1)",
            nosuch,
        ),
        (
            "UPDATE lj SET val = (SELECT vals FROM lk WHERE lk.id = nosuch)",
            nosuch,
        ),
        (
            "UPDATE lj SET val = lk.vls FROM lk WHERE lk.id = lj.id",
            "42703 column lk.vls does not exist",
        ),
        (
            "SELECT 1 FROM lj JOIN lk ON lk.id = (SELECT max(id) FROM lk k3 WHERE k3.vals = lj.vl)",
            "42703 column lj.vl does not exist",
        ),
        (
            "SELECT x FROM (SELECT 1 x) s WHERE EXISTS (SELECT 1 FROM lk WHERE lk.id = s.y)",
            "42703 column s.y does not exist",
        ),
        (
            "SELECT 1 FROM lj WHERE EXISTS (SELECT 1 FROM lk lj WHERE lj.name = 'a')",
            "42703 column lj.name does not exist",
        ),
    ];
    let accepted = [
        "SELECT (SELECT max(vals) FROM lk WHERE lk.id = lj.id) FROM lj",
        "SELECT (SELECT max(vals) FROM lk WHERE lk.id = val) FROM lj",
        "SELECT (SELECT name) FROM lj",
        "SELECT 1 FROM lj a WHERE EXISTS (SELECT 1 FROM lk WHERE EXISTS \
         (SELECT 1 FROM lk k2 WHERE k2.id = a.id AND k2.vals = lk.vals))",
        "SELECT 1 FROM lj WHERE val IN (SELECT lj.val FROM lk)",
        "SELECT 1 FROM lj WHERE EXISTS (SELECT 1 FROM lk lj WHERE lj.vals = 1)",
        "SELECT 1 FROM lj WHERE EXISTS (SELECT 1 FROM generate_series(1, 2) g WHERE g = lj.id)",
        "UPDATE lj SET val = vals FROM lk WHERE lk.id = lj.id",
        "UPDATE lj x SET val = k.vals FROM lk k WHERE k.id = x.id",
        "DELETE FROM lj USING lk WHERE lk.id = lj.id AND lk.vals > 100",
    ];
    for round in ["empty", "with rows"] {
        if round != "empty" {
            ok(&mut s, "INSERT INTO lj VALUES (1, 2, 'a'), (2, 3, 'b')");
            ok(&mut s, "INSERT INTO lk VALUES (1, 10), (2, 20)");
        }
        for (sql, want) in refused {
            assert_eq!(err(&mut s, sql), want, "{sql} {round}");
        }
        for sql in accepted {
            ok(&mut s, sql);
        }
        // these pass the check; reading the outer row through the subquery
        // once there are rows is a gap of its own
        if round == "empty" {
            ok(&mut s, "SELECT (SELECT lj.ctid FROM lk LIMIT 1) FROM lj");
            ok(
                &mut s,
                "SELECT val, count(*) FROM lj GROUP BY val \
                 HAVING count(*) > (SELECT count(*) FROM lk WHERE lk.vals = lj.val)",
            );
        }
    }
    for (sql, code, text) in [
        (
            "SELECT 1 FROM lj WHERE val IN (SELECT vals FROM lk WHERE vls = 1)",
            b'H',
            "Perhaps you meant to reference the column \"lk.vals\".",
        ),
        (
            "SELECT 1 FROM lj WHERE EXISTS (SELECT 1 FROM lk lj WHERE lj.name = 'a')",
            b'D',
            "There is a column named \"name\" in table \"lj\", but it cannot be referenced \
             from this part of the query.",
        ),
        (
            "UPDATE lj SET val = lk.vls FROM lk WHERE lk.id = lj.id",
            b'H',
            "Perhaps you meant to reference the column \"lk.vals\".",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, code).as_deref(), Some(text), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
