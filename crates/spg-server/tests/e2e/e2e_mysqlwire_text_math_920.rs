//! 9.2.0 — MySQL's math functions read a string argument as a double, its
//! leading number or 0, with a truncation warning for what they dropped, as
//! MySQL 9.7 does: `abs('-2.5x')` is 2.5, `abs('a')` 0, `round('2.5')` 2 (a
//! double rounds to even) and every result a DOUBLE. ROUND and TRUNCATE read
//! a string count of digits as an integer. SPG refused a string column
//! ("FUNCTION abs does not exist") and a string that was no number, read one
//! that was as a DECIMAL (`round('2.5')` 3), and refused `truncate(x, '1')`.

use crate::e2e_mysqlwire_column_meta_920::defs;
use crate::e2e_mysqlwire_int_lengths_920::shown_in;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, query_rows, spawn};

const TABLE: &str = "create table s (v varchar(9) not null, c char(4))";
const ROW: &str = "insert into s values ('-2.5x', '7')";

fn row(s: &mut std::net::TcpStream, sql: &str) -> String {
    let cells: Vec<String> = query_rows(s, sql)[0]
        .iter()
        .map(|v| v.clone().unwrap_or_else(|| "NULL".into()))
        .collect();
    cells.join(" ")
}

#[test]
fn a_string_argument_is_read_as_a_double() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "tm");
    exec_ok(&mut s, TABLE);
    exec_ok(&mut s, ROW);
    for (sql, want) in [
        (
            "select abs('a'), abs('-3.5'), sign('-2x'), round('3.55', 1), floor('3.5'), \
             ceil('3.2'), round('2.5'), abs(' 7'), truncate('3.99', 1), mod('7', 2), sqrt('4')",
            "0 3.5 -1 3.6 3 4 2 7 3.9 1 2",
        ),
        (
            "select sin('0x'), exp('0'), ln('1'), log(2, '8'), log2('8'), log10('100'), \
             degrees('0'), radians('0'), atan2('0', 1), mod(7, '2'), round(2.567, '1'), \
             truncate(2.567, '1')",
            "0 1 0 3 3 2 0 0 0 1 2.6 2.5",
        ),
        (
            "select ceiling('3.2'), power('2', 3), cos('0'), tan('0'), asin('0'), acos('1'), \
             atan('0'), cot('1')",
            "4 8 1 0 0 0 0 0.6420926159343306",
        ),
        (
            "select ceil('3.2x'), ceiling('3.2x'), sqrt('4x'), log10('100x'), power('2x', '3'), \
             cos('0x'), tan('0x'), asin('0x'), acos('1x'), atan('0x'), atan2('0x', '1'), \
             cot('1x'), degrees('0x'), radians('0x')",
            "4 4 2 2 8 1 0 0 0 0 0 0.6420926159343306 0 0",
        ),
        (
            "select abs(v), floor(v), round(v), sign(v), pow(v, 2), abs(c), mod(c, 4) from s",
            "2.5 -3 -2 -1 6.25 7 3",
        ),
    ] {
        assert_eq!(row(&mut s, sql), want, "{sql}");
    }
    let warned: Vec<String> = query_rows(&mut s, "show warnings")
        .into_iter()
        .map(|r| {
            format!(
                "{} {}",
                r[1].clone().unwrap_or_default(),
                r[2].clone().unwrap_or_default()
            )
        })
        .collect();
    assert_eq!(
        warned,
        ["1292 Truncated incorrect DOUBLE value: '-2.5x'"; 5]
    );
}

#[test]
fn a_string_argument_makes_a_double() {
    let shown = shown_in(
        &[TABLE, ROW],
        "select abs(v), abs('1'), floor('3.5'), round('2.5'), mod(c, 4), sign(v), \
         round(2.567, '1'), truncate(2.567, '1') from s",
    );
    assert_eq!(
        shown,
        [
            "5:23.31", "5:23.31", "5:23.31", "5:23.31", "5:23.31", "8:21", "246:5.1", "246:4.1"
        ]
    );
}

/// A DOUBLE MySQL computes is 23 long, one more than a DOUBLE column; MAX,
/// MIN and a subquery pass the column's 22 on. SPG sent every one as 22.
#[test]
fn a_computed_double_is_one_longer_than_a_column() {
    let setup = [
        "create table f (x double, y double)",
        "insert into f values (3.99, 2.5)",
    ];
    let lengths = |sql: &str| -> Vec<String> {
        let shown = shown_in(&setup, sql);
        (shown.iter())
            .map(|s| s.split(['.', ':']).nth(1).unwrap().to_string())
            .collect()
    };
    assert_eq!(
        lengths(
            "select x, x + 0, floor(y), (select x from f) sq, coalesce(x, y), \
             cast(1 as double), if(x > 1, x, y), -x, pow(x, 2) from f"
        ),
        ["22", "23", "23", "22", "23", "23", "23", "23", "23"]
    );
    assert_eq!(
        lengths("select sum(x), avg(x), max(x), min(x), max(x) + 1 from f"),
        ["23", "23", "22", "22", "23"]
    );
}

/// DEGREES and RADIANS of what cannot be NULL cannot be NULL, as with ABS;
/// SIN, the logarithms and the rest may be.
#[test]
fn degrees_and_radians_are_not_null() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "tn");
    let flags: Vec<bool> = defs(
        &mut s,
        "select degrees('0'), radians(1), abs('1'), sin('0'), ln(1)",
    )
    .into_iter()
    .map(|(_, _, _, _, flags, _)| flags & 0x01 != 0)
    .collect();
    assert_eq!(flags, [true, true, true, false, false]);
}
