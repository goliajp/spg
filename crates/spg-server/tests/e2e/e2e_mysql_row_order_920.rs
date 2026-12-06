use crate::e2e_mysqlwire_query::{auth_open_mode, exec_ok, query_rows, spawn};

#[test]
fn year_row_ordering_uses_the_stored_year() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "CREATE TABLE t (id INT PRIMARY KEY, y YEAR, b INT)");
    exec_ok(
        &mut s,
        "INSERT INTO t VALUES (1,2026,1),(2,1999,1),(3,NULL,1),(4,2026,NULL)",
    );
    let rows = query_rows(
        &mut s,
        "SELECT (y,b)>=(26,1), (y,b)<('26',1), (y,b)=(26,1), y>=26, \
                (y,b)>=(26,(SELECT 1)), (26,b)<(y,1) FROM t ORDER BY id",
    );
    assert_eq!(
        cells(&rows),
        [
            [
                Some("1"),
                Some("0"),
                Some("1"),
                Some("1"),
                Some("1"),
                Some("1")
            ],
            [
                Some("1"),
                Some("0"),
                Some("0"),
                Some("0"),
                Some("1"),
                Some("1")
            ],
            [None; 6],
            [Some("1"), Some("0"), None, Some("1"), Some("1"), Some("1")],
        ],
    );
}

#[test]
fn dates_in_row_comparisons_take_numeric_operands() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "CREATE TABLE t (id INT PRIMARY KEY, d DATE, b INT)");
    exec_ok(
        &mut s,
        "INSERT INTO t VALUES (1,'2026-01-02',1),(2,'2026-01-01',1),\
         (3,NULL,1),(4,'2026-01-01',NULL)",
    );
    let rows = query_rows(
        &mut s,
        "SELECT (d,b)>(20260101,(SELECT 0)), (d,b)<(20260102,1), \
                (d,b)>=(20260101.0,1), (d,b)>=(20260101.5,1), \
                (d,b)=(20260102,1), (d,b)=((SELECT 20260102),1) FROM t ORDER BY id",
    );
    assert_eq!(
        cells(&rows),
        [
            [
                Some("1"),
                Some("0"),
                Some("1"),
                Some("1"),
                Some("1"),
                Some("1")
            ],
            [
                Some("1"),
                Some("1"),
                Some("1"),
                Some("0"),
                Some("0"),
                Some("0")
            ],
            [None; 6],
            [None, Some("1"), None, Some("0"), Some("0"), Some("0")],
        ],
    );
}

fn cells(rows: &[Vec<Option<String>>]) -> Vec<Vec<Option<&str>>> {
    rows.iter()
        .map(|row| row.iter().map(Option::as_deref).collect())
        .collect()
}
