//! 9.2.0 — `date - 'x'` reads the untyped literal as a date.
//!
//! A literal that was no date answered `operator does not exist: date -
//! text`, where PostgreSQL 18.6 picks `date - date` and reports the date
//! input error under the literal, even over an empty table; and a
//! comparison with an impossible date said "invalid input syntax" where PG
//! names the field out of range.

use crate::common;
use crate::e2e_error_position_900::{at, open, refused, run};
use crate::e2e_table_locks_920::ok;

#[test]
fn an_untyped_literal_beside_a_date_is_a_date() {
    let dir = common::tmp_base().join(format!("spg-e2e-date-minus-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(&mut s, "CREATE TABLE dz (d date)");
    for (sql, want) in [
        ("SELECT make_date(2024,1,2) - '2024-01-01'", "1"),
        ("SELECT '2024-01-05' - make_date(2024,1,2)", "3"),
        ("SELECT make_date(2024,1,2) - 3", "2023-12-30"),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    let field = "date/time field value out of range: \"2024-13-01\"";
    for (sql, code, msg, lit) in [
        (
            "SELECT make_date(2024,1,2) - '1 day'",
            "22007",
            "invalid input syntax for type date: \"1 day\"",
            "'1 day'",
        ),
        (
            "SELECT d - '1 day' FROM dz",
            "22007",
            "invalid input syntax for type date: \"1 day\"",
            "'1 day'",
        ),
        (
            "SELECT 'x' - make_date(2024,1,2)",
            "22007",
            "invalid input syntax for type date: \"x\"",
            "'x'",
        ),
        (
            "SELECT make_date(2024,1,2) - '2024-13-01'",
            "22008",
            field,
            "'2024-13-01'",
        ),
        (
            "SELECT d FROM (VALUES ('2024-01-01'::date)) v(d) WHERE d > '2024-13-01'",
            "22008",
            field,
            "'2024-13-01'",
        ),
    ] {
        let (got_code, got_msg, pos) = refused(&mut s, sql);
        assert_eq!((got_code.as_str(), got_msg.as_str()), (code, msg), "{sql}");
        assert_eq!(pos, Some(at(sql, lit)), "{sql}");
    }
}
