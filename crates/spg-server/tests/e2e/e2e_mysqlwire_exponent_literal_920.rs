//! 9.2.0 — a number written with an exponent is a DOUBLE in a MySQL
//! session, as MySQL 9.7 reads it: `round(2.5e0)` rounds a double to 2,
//! `truncate(3.99e0, 1)` is a DOUBLE, and the literal's column is as long
//! as it is written (`2.5e0` is 5, `1.50e+02` 8). SPG read it as
//! PostgreSQL does, a NUMERIC: `round(2.5e0)` was 3 and the column a
//! NEWDECIMAL.

use crate::e2e_mysqlwire_column_meta_920::defs;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, err_of, query_rows, spawn};

#[test]
fn an_exponent_literal_is_a_double() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "el");
    let row: Vec<String> = query_rows(
        &mut s,
        "select 2.5e0, 1e3, -1e3, round(2.5e0), truncate(3.99e0, 1), 1e-2 + 1, 1e3 = 1000",
    )[0]
    .iter()
    .map(|v| v.clone().unwrap_or_default())
    .collect();
    assert_eq!(row, ["2.5", "1000", "-1000", "2", "3.9", "1.01", "1"]);
    // type, length and decimals
    let shown: Vec<(u8, u32, u8)> = (defs(
        &mut s,
        "select 2.5e0, 1e3, -1e3, 1.50e+02, round(2.5e0), truncate(3.99e0, 1)",
    )
    .into_iter())
    .map(|(_, _, len, ty, _, dec)| (ty, len, dec))
    .collect();
    assert_eq!(
        shown,
        [
            (5, 5, 31),
            (5, 3, 31),
            (5, 23, 31),
            (5, 8, 31),
            (5, 23, 31),
            (5, 23, 31)
        ]
    );
    // what cannot be NULL is not NULL, uncomputed; computed, the product is past a DOUBLE
    let first = |s: &mut std::net::TcpStream, sql: &str| query_rows(s, sql)[0][0].clone();
    assert_eq!(
        first(&mut s, "select (-1e308 * 10) is null").as_deref(),
        Some("0")
    );
    assert_eq!(err_of(&mut s, "select (-1e308 * 10) is not null").0, 1690);
}
