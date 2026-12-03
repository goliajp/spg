//! 9.2.0 — an operator over geometric values has a type of its own: the
//! distance between two of them sorts and groups as a number, a test as a
//! boolean, and only an answer that is geometric itself has no order. The
//! answers are PostgreSQL 18.6's.

use crate::common::ChildGuard;
use crate::e2e_array_type_oids_v7400::row_description;
use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const FLOAT8: u32 = 701;
const BOOL: u32 = 16;
const POINT: u32 = 600;

#[test]
fn a_geometric_distance_is_a_sort_key() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = ChildGuard(child);
    ok(
        &mut s,
        "CREATE TABLE g (id int, p point, b box, c circle, l lseg, po polygon)",
    );
    ok(
        &mut s,
        "INSERT INTO g VALUES \
         (1, '(1,1)', '(1,1),(0,0)', '<(1,1),1>', '[(0,0),(1,1)]', '((0,0),(1,1),(1,0))'), \
         (2, '(5,5)', '(9,9),(8,8)', '<(9,9),1>', '[(5,5),(6,6)]', '((5,5),(6,6),(6,5))'), \
         (3, '(2,2)', '(4,4),(3,3)', '<(4,4),1>', '[(2,2),(3,3)]', '((2,2),(3,3),(3,2))')",
    );
    for (key, want) in [
        ("p <-> point '(0,0)'", "1,3,2"),
        ("p <-> '(0,0)'", "1,3,2"),
        ("'(0,0)' <-> p", "1,3,2"),
        ("(p <-> point '(0,0)') DESC", "2,3,1"),
        ("b <-> box '(0,0),(0,0)'", "1,3,2"),
        ("c <-> point '(0,0)'", "1,3,2"),
        ("point '(0,0)' <-> c DESC", "2,3,1"),
        ("c <-> circle '<(0,0),1>' DESC", "2,3,1"),
        ("l <-> lseg '[(0,0),(0,1)]' DESC", "2,3,1"),
        ("po <-> point '(0,0)' DESC", "2,3,1"),
        ("p <-> b DESC", "2,3,1"),
        ("b && box '(1,1),(0,0)'", "2,3,1"),
        ("p <@ b", "2,3,1"),
        ("l ?# l", "1,2,3"),
    ] {
        let sql = format!("SELECT id FROM g ORDER BY {key}, id");
        assert_eq!(one(&mut s, &sql), want, "{sql}");
    }
    for (sql, want) in [
        (
            "SELECT id, rank() OVER (ORDER BY p <-> point '(0,0)') FROM g ORDER BY 1",
            "1|1,2|3,3|2",
        ),
        (
            "SELECT array_agg(id ORDER BY p <-> point '(0,0)' DESC) FROM g",
            "{2,3,1}",
        ),
        ("SELECT DISTINCT p <@ b FROM g ORDER BY 1", "f,t"),
        (
            "SELECT b <-> box '(0,0),(0,0)' FROM g ORDER BY 1",
            "0.7071067811865476,4.949747468305833,12.020815280171309",
        ),
        (
            "SELECT p <-> point '(0,0)' FROM g WHERE id = 1 UNION SELECT 0 ORDER BY 1",
            "0,1.4142135623730951",
        ),
        ("SELECT point '(NaN,0)' <-> point '(0,0)'", "NaN"),
        (
            "SELECT point '(NaN,Infinity)' <-> point '(0,0)'",
            "Infinity",
        ),
        ("SELECT point '(0,0)' <-> point '(0,0)'", "0"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    for (key, ty) in [
        ("p", "point"),
        ("p + point '(1,1)'", "point"),
        ("c + point '(1,1)'", "circle"),
        ("b # b", "box"),
        ("l # l", "point"),
        ("p ## l", "point"),
    ] {
        assert_eq!(
            err(&mut s, &format!("SELECT id FROM g ORDER BY {key}")),
            format!("42883 could not identify an ordering operator for type {ty}")
        );
    }
    let cols = "SELECT p <-> point '(0,0)', b <-> b, p <@ b, b && b, l # l FROM g";
    let types: Vec<u32> = row_description(&mut s, cols)
        .into_iter()
        .map(|(_, oid)| oid)
        .collect();
    assert_eq!(types, [FLOAT8, FLOAT8, BOOL, BOOL, POINT]);
}
