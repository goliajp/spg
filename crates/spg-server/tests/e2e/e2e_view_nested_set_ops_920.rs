//! 9.2.0 — a view whose set operation has an operand of its own operations
//! answers as the query does, as on PostgreSQL 18.6: `SELECT 1 UNION SELECT
//! 2 INTERSECT SELECT 3` is 1 alone, INTERSECT binding first. SPG stored
//! the view without the operand's operations and answered 1 and 2, and
//! dropped the parentheses of `(SELECT 1 UNION SELECT 2) INTERSECT …`.

use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_nested_operand_survives_in_the_view() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE VIEW v2 AS SELECT 1 AS a UNION SELECT 2 INTERSECT SELECT 3",
        "CREATE VIEW v5 AS SELECT 3 AS a EXCEPT (SELECT 2 UNION SELECT 3)",
        "CREATE VIEW v6 AS SELECT 1 AS a UNION (SELECT 2 EXCEPT SELECT 2)",
        "CREATE VIEW v7 AS (SELECT 1 AS a UNION SELECT 2) INTERSECT SELECT 2",
        "CREATE VIEW v8 AS (SELECT 1 AS a UNION SELECT 2) INTERSECT (SELECT 3 EXCEPT SELECT 4)",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(ok(s, "SELECT * FROM v2 ORDER BY 1"), ["1"]);
        assert_eq!(ok(s, "SELECT * FROM v5"), Vec::<String>::new());
        assert_eq!(ok(s, "SELECT * FROM v6 ORDER BY 1"), ["1"]);
        assert_eq!(ok(s, "SELECT * FROM v7"), ["2"]);
        assert_eq!(ok(s, "SELECT * FROM v8"), Vec::<String>::new());
    });
    child.kill().unwrap();
    child.wait().unwrap();
}
