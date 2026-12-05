//! 9.2.0 — a DECIMAL a MySQL expression computes is of the precision and
//! scale MySQL 9.7 derives from its operands, which give its length and
//! decimals: `a + 1` of a DECIMAL(5,2) is a DECIMAL(6,2) of length 8, `a / 2`
//! has four more decimals, COALESCE and CASE fit every value, SUM adds 22
//! digits and AVG four decimals, and FLOOR of a DECIMAL that fits a BIGINT is
//! one. A DECIMAL column is as long as its digits, a point and a sign. SPG sent
//! every computed DECIMAL with length 2 and a scale of 0 where it did not know
//! it (`coalesce(a, b)`, `1.5`), and a DECIMAL(10,0) column as 12 long.
//!
//! COALESCE, IFNULL, GREATEST and LEAST give every value the scale of their
//! type, as MySQL prints it: `coalesce(i, a)` is 3.00. IF and CASE do not.

use crate::e2e_mysqlwire_binary_int_920::raw_row;
use crate::e2e_mysqlwire_int_lengths_920::shown_in;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, query_rows, spawn};

const TABLE: &str = "create table t (a decimal(5,2) not null, b decimal(10,0) not null, \
     c decimal(30,4) not null, du decimal(5,2) unsigned not null, i int not null, \
     bi bigint not null)";
const ROW: &str = "insert into t values (1.5, 7, 2.25, 1.5, 3, 9)";

fn shown(sql: &str) -> Vec<String> {
    shown_in(&[TABLE, ROW], sql)
}

#[test]
fn arithmetic_takes_its_operands_precision_and_scale() {
    assert_eq!(
        shown(
            "select a, b, du, 1.5, 0.001, a + 1, a + b, a * i, a / 2, i / 2, -a, abs(du), \
             a % 2, mod(a, b), a div 1, cast(i as decimal), a / a from t"
        ),
        [
            "246:7.2", "246:11", "246:6U.2", "246:4.1", "246:6.3", "246:8.2", "246:15.2",
            "246:17.2", "246:11.6", "246:16.4", "246:7.2", "246:6U.2", "246:7.2", "246:12.2",
            "8:4", "246:11", "246:13.6"
        ]
    );
}

#[test]
fn coalesce_case_and_rounding_fit_their_values() {
    assert_eq!(
        shown(
            "select coalesce(a, b), coalesce(i, a), ifnull(a, 1.25), if(i > 0, a, b), \
             greatest(a, b), case when i > 0 then a else c end, floor(a), floor(c), \
             floor(1.5), round(a), round(a, 1), round(a, 3), round(c, 2), truncate(a, 1), \
             truncate(c, -1), round(a, -1), coalesce(null, a), coalesce(null, null) from t"
        ),
        [
            "246:14.2", "246:14.2", "246:7.2", "246:14.2", "246:14.2", "246:32.4", "8:21",
            "246:28", "8:21", "246:5", "246:7.1", "246:7.2", "246:31.2", "246:6.1", "246:27",
            "246:5", "246:7.2", "6:0"
        ]
    );
}

#[test]
fn sum_and_avg_widen_as_mysql_does() {
    assert_eq!(
        shown(
            "select sum(a), sum(i), sum(bi), avg(a), avg(i), avg(c), sum(a + 1), avg(a * 2) \
             from t"
        ),
        [
            "246:29.2", "246:33", "246:42", "246:11.6", "246:16.4", "246:36.8", "246:30.2",
            "246:12.6"
        ]
    );
}

/// Through a view, and at MySQL's widest: 65 digits, 30 of them decimals.
#[test]
fn a_view_and_the_widest_decimals() {
    let view = [TABLE, ROW, "create view v as select a from t"];
    assert_eq!(shown_in(&view, "select a + 1 from v"), ["246:8.2"]);
    let wide = [
        "create table w (e decimal(38,0) not null, f decimal(35,30) not null)",
        "insert into w values (1, 1.5)",
    ];
    assert_eq!(
        shown_in(&wide, "select sum(e), avg(f) from w"),
        ["246:61", "246:41.30"]
    );
    assert_eq!(
        shown_in(&wide, "select e * e, f * f from w"),
        ["246:66", "246:67.30"]
    );
}

#[test]
fn coalesce_pads_its_values_to_its_scale() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "il");
    exec_ok(&mut s, TABLE);
    exec_ok(&mut s, ROW);
    let rows = query_rows(
        &mut s,
        "select coalesce(i, a), ifnull(i, a), greatest(i, a), least(c, a), if(1, i, a), \
         case when 1 then i else a end from t",
    );
    let got: Vec<String> = rows[0].iter().map(|v| v.clone().unwrap()).collect();
    assert_eq!(got, ["3.00", "3.00", "3.00", "1.5000", "3", "3"]);
    // and a prepared statement's row
    assert_eq!(
        raw_row(&[TABLE, ROW], "select coalesce(i, a) from t"),
        [(0xf6, b"\x043.00".to_vec())]
    );
}

#[test]
fn e2e_mysql_avg_keeps_unrounded_value_920() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "il");
    const AVERAGES: &str = "create table averages (x int, d decimal(5,2))";
    const DATA: &str = "insert into averages values (2,1.10),(2,2.20),(3,3.35)";
    exec_ok(&mut s, AVERAGES);
    exec_ok(&mut s, DATA);
    let rows = query_rows(
        &mut s,
        "select avg(x), avg(x)/3, avg(x)*3, avg(x)+0, avg(d), avg(d)/3, \
         round(avg(x),2)/3, (select avg(x) from averages)/3 from averages",
    );
    let got: Vec<&str> = rows[0].iter().map(|v| v.as_deref().unwrap()).collect();
    assert_eq!(
        got,
        [
            "2.3333",
            "0.77777778",
            "7.0000",
            "2.3333",
            "2.216667",
            "0.7388888887",
            "0.776667",
            "0.77777778",
        ]
    );
    for source in [
        "select q, q*3 from (select avg(x) q from averages) t",
        "with t as (select avg(x) q from averages) select q, q*3 from t",
        "select distinct avg(x) over (), avg(x) over ()*3 from averages",
    ] {
        assert_eq!(
            query_rows(&mut s, source),
            [[Some("2.3333".into()), Some("6.9999".into())]],
            "{source}"
        );
    }
    assert_eq!(
        raw_row(&[AVERAGES, DATA], "select avg(x)/3 from averages"),
        [(0xf6, b"\x0a0.77777778".to_vec())],
    );
}

#[test]
fn mysql_stores_and_casts_an_average_at_full_precision() {
    let (_guard, address) = spawn();
    let mut s = auth_open_mode_with_db(&address, "il");
    exec_ok(&mut s, "create table t (x int)");
    exec_ok(&mut s, "insert into t values (2),(2),(4)");
    exec_ok(
        &mut s,
        "create table d (i int, n decimal(15,9), c varchar(30))",
    );
    exec_ok(&mut s, "insert into d select avg(x), avg(x), avg(x) from t");
    assert_eq!(
        query_rows(&mut s, "select * from d"),
        [[
            Some("3".into()),
            Some("2.666666666".into()),
            Some("2.666666666".into())
        ]]
    );
    assert_eq!(
        query_rows(
            &mut s,
            "select cast(avg(x) as signed), cast(avg(x) as decimal(15,9)) from t"
        ),
        [[Some("3".into()), Some("2.666666666".into())]]
    );
}
