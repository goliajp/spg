//! 9.2.0 — a range over an enum keeps ordering its bounds as the enum
//! declares its labels after the server restarts, from the log and from a
//! checkpoint's image. The answers are PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_table_locks_920::unique_dir;

const RUN: &[(&str, &str)] = &[
    ("CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy')", ""),
    ("CREATE TYPE mr AS RANGE (subtype = mood)", ""),
    ("CREATE TABLE te (r mr)", ""),
    (
        "INSERT INTO te VALUES ('[ok,happy)'), ('[sad,happy)'), ('[sad,ok)'), ('empty')",
        "",
    ),
];

const KEPT: &[(&str, &str)] = &[
    (
        "SELECT string_agg(r::text, ' ' ORDER BY r) FROM te",
        "empty [sad,ok) [sad,happy) [ok,happy)",
    ),
    ("SELECT count(*) FROM te WHERE r @> 'sad'::mood", "2"),
    (
        "SELECT mr('happy', 'sad')",
        "ERROR:  22000: range lower bound must be less than or equal to range upper bound",
    ),
];

#[test]
fn a_range_over_an_enum_keeps_its_order_across_restarts() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    check(&mut s, RUN);
    let mut child = across_restarts(&dir, child, |s| check(s, KEPT));
    child.kill().unwrap();
    child.wait().unwrap();
}
