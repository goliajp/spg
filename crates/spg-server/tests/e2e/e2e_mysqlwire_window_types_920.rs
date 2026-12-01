//! 9.2.0 — the MySQL type of a window function's column, as MySQL 9.7 sends
//! it. A value a window passes on (`lag`, `first_value`, `max ... over`) is
//! held one integer width up and as long as its column: a SMALLINT's is an
//! INT of 6, an INT's a BIGINT of 11. `sum` and `avg` over a window are
//! DECIMALs as over a group, and `avg` prints at four decimals more than its
//! argument; `count` is a NOT NULL BIGINT of 21, the ranks NOT NULL
//! UNSIGNED BIGINTs, `percent_rank` and `cume_dist` NOT NULL DOUBLEs. SPG
//! sent each at its storage type (a SMALLINT of 6, an INT of 11), `count`
//! nullable at 20, `ntile` an INT, and `avg(i) over ()` at sixteen decimals.
//!
//! And a COLLATE on a number reads it as a string first, as MySQL does,
//! where SPG refused the collation on the type.

use crate::e2e_mysqlwire_column_meta_920::defs;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, query_rows, spawn};

fn rows(s: &mut std::net::TcpStream, sql: &str) -> Vec<String> {
    (query_rows(s, sql).into_iter())
        .map(|r| {
            let r: Vec<String> = r
                .into_iter()
                .map(|c| c.unwrap_or_else(|| "NULL".into()))
                .collect();
            r.join(" ")
        })
        .collect()
}

#[test]
fn a_window_function_takes_mysqls_type() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "wt");
    exec_ok(
        &mut s,
        "create table t (si smallint not null, i int not null, ti tinyint, b bigint, \
         u int unsigned, d decimal(5,2), mi mediumint)",
    );
    exec_ok(
        &mut s,
        "insert into t values (1, 2, 3, 4, 5, 1.5, 6), (3, 5, 1, 2, 9, 2.25, 7)",
    );
    // type, length, decimals, NOT NULL and UNSIGNED
    let shown = |s: &mut std::net::TcpStream, sql: &str| -> Vec<(u8, u32, u8, u16)> {
        (defs(s, sql).into_iter())
            .map(|(_, _, len, ty, flags, dec)| (ty, len, dec, flags & 0x21))
            .collect()
    };
    assert_eq!(
        shown(
            &mut s,
            "select lag(si) over (), first_value(si) over (), max(si) over (), lead(i) over (), \
             last_value(ti) over (), nth_value(b, 1) over (), min(u) over (), lag(d) over (), \
             lag(mi) over (), nth_value(si, 1) over () from t"
        ),
        [
            (3, 6, 0, 0),
            (3, 6, 0, 0),
            (3, 6, 0, 0),
            (8, 11, 0, 0),
            (3, 4, 0, 0),
            (8, 20, 0, 0),
            (8, 10, 0, 0x20),
            (246, 7, 2, 0),
            (3, 9, 0, 0),
            (3, 6, 0, 0),
        ]
    );
    assert_eq!(
        shown(
            &mut s,
            "select sum(si) over (), avg(i) over (), count(*) over (), count(ti) over (), \
             row_number() over (), rank() over (), dense_rank() over (), ntile(2) over (), \
             percent_rank() over (), cume_dist() over () from t"
        ),
        [
            (246, 28, 0, 0),
            (246, 16, 4, 0),
            (8, 21, 0, 1),
            (8, 21, 0, 1),
            (8, 21, 0, 0x21),
            (8, 21, 0, 0x21),
            (8, 21, 0, 0x21),
            (8, 21, 0, 0x21),
            (5, 23, 31, 1),
            (5, 23, 31, 1),
        ]
    );
    assert_eq!(
        rows(
            &mut s,
            "select avg(i) over (), avg(d) over () from t order by si"
        ),
        ["3.5000 1.875000", "3.5000 1.875000"]
    );
}

#[test]
fn a_collation_on_a_number_reads_it_as_a_string() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "wc");
    exec_ok(
        &mut s,
        "create table t (si smallint not null, d decimal(5,2))",
    );
    exec_ok(
        &mut s,
        "insert into t values (1, 1.5), (10, 2.25), (9, 0.5)",
    );
    assert_eq!(
        rows(
            &mut s,
            "select si collate utf8mb4_bin, d collate utf8mb4_bin from t order by si"
        ),
        ["1 1.50", "9 0.50", "10 2.25"]
    );
    assert_eq!(
        rows(
            &mut s,
            "select count(*) from t where si collate utf8mb4_bin = '10'"
        ),
        ["1"]
    );
    // as strings, `10` sorts before `9`
    assert_eq!(
        rows(
            &mut s,
            "select si from t order by si collate utf8mb4_bin desc"
        ),
        ["9", "10", "1"]
    );
}
