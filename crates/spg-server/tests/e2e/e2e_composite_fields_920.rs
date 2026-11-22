//! 9.2.0 — the fields of a composite column: `UPDATE … SET c.f = v`
//! assigns one field (SPG read `c` as a table name and answered `column
//! "f" of relation "w" does not exist`), and `(arr[i]).f` reads a field of
//! an element of a composite array column (SPG answered that the element
//! was not a record). Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_composite_columns_fields_are_assigned_and_read() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE ty AS (a int, b text)",
        "CREATE TABLE w (id int, c ty, d ty[])",
        "INSERT INTO w VALUES (1, ROW(1, 'x'), ARRAY[ROW(2, 'y')::ty, ROW(3, 'z')::ty])",
        "INSERT INTO w VALUES (2, NULL, NULL)",
        "UPDATE w SET c.b = 'v' WHERE id = 1",
        "UPDATE w SET c.a = (c).a + 10 WHERE id = 1",
        "UPDATE w SET c.a = 4 WHERE id = 2",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT c, (d[1]).b, (d[2]).a + 1, (w.d[1]).a, (d[5]).b FROM w ORDER BY id"
        ),
        "(11,v)|y|4|2|NULL,(4,)|NULL|NULL|NULL|NULL"
    );
    ok(&mut s, "UPDATE w SET c.b = 'q', c.a = 5 WHERE id = 1");
    assert_eq!(one(&mut s, "SELECT c FROM w WHERE id = 1"), "(5,q)");
    for (sql, message) in [
        (
            "UPDATE w SET c.nosuch = 1",
            "cannot assign to field \"nosuch\" of column \"c\" because there is no such column in data type ty",
        ),
        (
            "UPDATE w SET id.x = 1",
            "cannot assign to field \"x\" of column \"id\" because its type integer is not a composite type",
        ),
        (
            "UPDATE w SET c.a = 'n'",
            "invalid input syntax for type integer: \"n\"",
        ),
        (
            "SELECT (d[2]).nosuch FROM w",
            "column \"nosuch\" not found in data type ty",
        ),
    ] {
        let (_, got, _) = refused(&mut s, sql);
        assert_eq!(got, message, "{sql}");
    }
    // a field of an element in an INSERT's column list is pointed at where it is named
    let sql = "INSERT INTO w (id, d[1].nosuch) VALUES (5, 1)";
    let (_, got, position) = refused(&mut s, sql);
    assert_eq!(
        got,
        "cannot assign to field \"nosuch\" of column \"d\" because there is no such column in data type ty"
    );
    assert_eq!(
        position,
        Some(crate::e2e_error_position_900::at(sql, "d[1]"))
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
