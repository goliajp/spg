//! 9.2.0 — `ALTER TABLE … ADD COLUMN` gives each existing row the new
//! column's own value.
//!
//! The default was computed once and copied into every row: five rows got
//! one `gen_random_uuid()`, and `nextval` and `serial` columns were left
//! NULL. PostgreSQL 18.6 writes the table out again and computes the
//! default per row; the expected values below are its answers to the same
//! statements.

use crate::e2e_table_locks_920::{connect, ok, q, spawn, unique_dir};
use std::net::TcpStream;

fn one(s: &mut TcpStream, sql: &str) -> String {
    ok(s, sql).join(",")
}

fn server() -> (std::process::Child, TcpStream, std::path::PathBuf) {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    (child, connect(&addr), dir)
}

fn five_rows(s: &mut TcpStream) {
    ok(s, "CREATE TABLE v (a int)");
    ok(s, "INSERT INTO v SELECT generate_series(1, 5)");
}

#[test]
fn a_computed_default_is_computed_for_each_row() {
    let (mut child, mut s, _dir) = server();
    five_rows(&mut s);
    ok(
        &mut s,
        "ALTER TABLE v ADD COLUMN u uuid DEFAULT gen_random_uuid()",
    );
    ok(&mut s, "ALTER TABLE v ADD COLUMN r float8 DEFAULT random()");
    ok(
        &mut s,
        "ALTER TABLE v ADD COLUMN n timestamptz DEFAULT now()",
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT count(DISTINCT u), count(DISTINCT r), count(DISTINCT n) FROM v"
        ),
        "5|5|1"
    );
    // the constraint on the column holds for the values it was given
    ok(
        &mut s,
        "ALTER TABLE v ADD COLUMN g uuid DEFAULT gen_random_uuid() NOT NULL CHECK (g IS NOT NULL)",
    );
    assert_eq!(one(&mut s, "SELECT count(DISTINCT g) FROM v"), "5");
    child.kill().unwrap();
}

#[test]
fn a_counter_numbers_the_rows_and_goes_on_from_there() {
    let (mut child, mut s, _dir) = server();
    five_rows(&mut s);
    ok(&mut s, "CREATE SEQUENCE sq");
    ok(
        &mut s,
        "ALTER TABLE v ADD COLUMN n bigint DEFAULT nextval('sq')",
    );
    assert_eq!(
        one(&mut s, "SELECT string_agg(n::text, ',' ORDER BY a) FROM v"),
        "1,2,3,4,5"
    );
    ok(&mut s, "ALTER TABLE v ADD COLUMN sr serial");
    assert_eq!(
        one(&mut s, "SELECT string_agg(sr::text, ',' ORDER BY a) FROM v"),
        "1,2,3,4,5"
    );
    ok(&mut s, "INSERT INTO v (a) VALUES (6)");
    assert_eq!(one(&mut s, "SELECT n, sr FROM v WHERE a = 6"), "6|6");
    assert_eq!(one(&mut s, "SELECT nextval('sq')"), "7");
    // a deleted row takes no number
    ok(&mut s, "DELETE FROM v WHERE a = 2");
    ok(&mut s, "ALTER TABLE v ADD COLUMN s2 serial");
    assert_eq!(
        one(&mut s, "SELECT string_agg(s2::text, ',' ORDER BY a) FROM v"),
        "1,2,3,4,5"
    );
    child.kill().unwrap();
}

#[test]
fn a_key_declared_with_the_column_is_a_key() {
    let (mut child, mut s, _dir) = server();
    ok(&mut s, "CREATE TABLE w (a int)");
    ok(&mut s, "INSERT INTO w SELECT generate_series(1, 4)");
    ok(&mut s, "ALTER TABLE w ADD COLUMN id bigserial PRIMARY KEY");
    ok(&mut s, "ALTER TABLE w ADD COLUMN k int UNIQUE");
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(c.relname, ',' ORDER BY c.relname) FROM pg_index i \
             JOIN pg_class c ON c.oid = i.indexrelid WHERE i.indrelid = 'w'::regclass"
        ),
        "w_k_key,w_pkey"
    );
    ok(&mut s, "UPDATE w SET k = a");
    assert!(
        q(&mut s, "INSERT INTO w (a, k) VALUES (9, 1)")
            .unwrap_err()
            .starts_with("23505")
    );
    assert!(
        q(&mut s, "INSERT INTO w (id, a) VALUES (1, 9)")
            .unwrap_err()
            .starts_with("23505")
    );
    child.kill().unwrap();
}

#[test]
fn a_default_may_read_the_clock_inside_an_expression() {
    let (mut child, mut s, _dir) = server();
    ok(
        &mut s,
        "CREATE TABLE z (a int, t timestamptz DEFAULT now() + interval '1 day')",
    );
    ok(
        &mut s,
        "ALTER TABLE z ADD COLUMN d date DEFAULT current_date + 1",
    );
    ok(
        &mut s,
        "ALTER TABLE z ADD COLUMN c timestamptz DEFAULT clock_timestamp()",
    );
    ok(
        &mut s,
        "ALTER TABLE z ADD COLUMN st timestamptz DEFAULT statement_timestamp()",
    );
    ok(
        &mut s,
        "ALTER TABLE z ADD COLUMN y text DEFAULT to_char(now(), 'YYYY')",
    );
    ok(&mut s, "INSERT INTO z (a) VALUES (1)");
    assert_eq!(
        one(
            &mut s,
            "SELECT t > now(), d = current_date + 1, c IS NOT NULL, st IS NOT NULL, \
             y = to_char(now(), 'YYYY') FROM z"
        ),
        "t|t|t|t|t"
    );
    // the local clock reads the session's zone: one whose date is not
    // UTC's at this hour
    let utc_hour: u32 = one(
        &mut s,
        "SELECT extract(hour FROM now() AT TIME ZONE 'UTC')::int",
    )
    .parse()
    .unwrap();
    let zone = if utc_hour >= 12 {
        "Pacific/Kiritimati"
    } else {
        "Etc/GMT+12"
    };
    ok(&mut s, &format!("SET TimeZone = '{zone}'"));
    ok(
        &mut s,
        "CREATE TABLE k (a int, d date DEFAULT current_date)",
    );
    ok(&mut s, "INSERT INTO k (a) VALUES (1)");
    assert_eq!(one(&mut s, "SELECT d = current_date FROM k"), "t");
    child.kill().unwrap();
}

#[test]
fn the_values_come_back_the_same_after_a_crash() {
    let (mut child, mut s, dir) = server();
    five_rows(&mut s);
    ok(
        &mut s,
        "ALTER TABLE v ADD COLUMN u uuid DEFAULT gen_random_uuid()",
    );
    ok(&mut s, "ALTER TABLE v ADD COLUMN r float8 DEFAULT random()");
    ok(&mut s, "ALTER TABLE v ADD COLUMN sr serial");
    let before = one(
        &mut s,
        "SELECT string_agg(u || ' ' || r || ' ' || sr, ';' ORDER BY a) FROM v",
    );
    child.kill().unwrap();
    child.wait().unwrap();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    let after = one(
        &mut s,
        "SELECT string_agg(u || ' ' || r || ' ' || sr, ';' ORDER BY a) FROM v",
    );
    assert_eq!(before, after);
    ok(&mut s, "INSERT INTO v (a) VALUES (6)");
    assert_eq!(one(&mut s, "SELECT sr FROM v WHERE a = 6"), "6");
    child.kill().unwrap();
}
