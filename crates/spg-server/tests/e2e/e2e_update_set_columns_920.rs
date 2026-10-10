//! 9.2.0 — a column an UPDATE's SET reads that the table does not have is
//! refused before any row is read. Over an empty table `UPDATE lj SET val
//! = nme` answered `UPDATE 0`; it is now 42703 with PostgreSQL 18.6's
//! hint, which names the target once, not again as RETURNING's `old` and
//! `new`.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_update_reads_only_columns_the_table_has() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE lj (id int, val int, name text)");
    let name = Some("Perhaps you meant to reference the column \"lj.name\".".to_string());
    let refused = [
        (
            "UPDATE lj SET val = nme",
            "column \"nme\" does not exist",
            name.clone(),
        ),
        (
            "UPDATE lj SET val = lj.nme",
            "column lj.nme does not exist",
            name.clone(),
        ),
        (
            "UPDATE lj x SET val = x.nme",
            "column x.nme does not exist",
            Some("Perhaps you meant to reference the column \"x.name\".".to_string()),
        ),
        (
            "UPDATE lj SET val = nosuch",
            "column \"nosuch\" does not exist",
            None,
        ),
        (
            "UPDATE lj SET val = val + 1, name = nam",
            "column \"nam\" does not exist",
            name.clone(),
        ),
        (
            "UPDATE lj SET (val, name) = (1, nme)",
            "column \"nme\" does not exist",
            name.clone(),
        ),
        (
            "UPDATE lj SET val = 1 RETURNING nme",
            "column \"nme\" does not exist",
            name.clone(),
        ),
        (
            "DELETE FROM lj RETURNING nme",
            "column \"nme\" does not exist",
            name,
        ),
    ];
    for round in ["empty", "with a row"] {
        if round != "empty" {
            ok(&mut s, "INSERT INTO lj VALUES (1, 2, 'a')");
        }
        for (sql, msg, hint) in &refused {
            let msgs = query(&mut s, sql);
            let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
            assert_eq!(
                field(&e.body, b'C').as_deref(),
                Some("42703"),
                "{sql} {round}"
            );
            assert_eq!(field(&e.body, b'M').as_deref(), Some(*msg), "{sql} {round}");
            assert_eq!(&field(&e.body, b'H'), hint, "{sql} {round}");
        }
    }
    ok(&mut s, "UPDATE lj SET val = DEFAULT");
    assert_eq!(
        one(
            &mut s,
            "UPDATE lj SET val = id + 1 RETURNING old.val, new.val"
        ),
        "NULL|2"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
