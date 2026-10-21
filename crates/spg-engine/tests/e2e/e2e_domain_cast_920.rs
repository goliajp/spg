//! 9.2.0 — a value cast to a domain is read as the domain's base type, as
//! on PostgreSQL 18.6: `'15'::pos < '9'::pos` compares integers, a numeric
//! cast to an integer domain rounds, and a malformed literal is refused by
//! the base type's input. SPG kept the literal as text, so it compared as
//! text and a domain check reading `value > 0` failed with a text-integer
//! operator error.

use crate::e2e_before_row_triggers_920::check;

#[test]
fn a_value_cast_to_a_domain_is_its_base_type() {
    check(CASES);
}

const CASES: &[(&str, &str)] = &[
    (
        "create domain pos as int check (value > 0)",
        "CREATE DOMAIN",
    ),
    ("create domain v3 as varchar(3)", "CREATE DOMAIN"),
    ("create domain n52 as numeric(5,2)", "CREATE DOMAIN"),
    ("create domain dd as date", "CREATE DOMAIN"),
    ("create type col as enum ('red', 'green')", "CREATE TYPE"),
    ("create domain dcol as col", "CREATE DOMAIN"),
    ("create type pt as (x int, y int)", "CREATE TYPE"),
    ("create domain dpt as pt", "CREATE DOMAIN"),
    (
        "create domain pos2 as pos check (value < 100)",
        "CREATE DOMAIN",
    ),
    ("select '15'::pos < '9'::pos, '15'::pos2 < '9'::pos2", "f|f"),
    (
        "select '2024-10-02'::dd < '2024-9-30'::dd, '1.005'::n52, 'abcd'::v3",
        "f|1.01|abc",
    ),
    (
        "select '1.50'::n52 = '1.5'::n52, '10.5'::n52 > '9.75'::n52",
        "t|t",
    ),
    ("select null::pos is null", "t"),
    ("select 1.5::pos", "2"),
    (
        "select 'abc'::pos",
        "ERROR:  invalid input syntax for type integer: \"abc\"",
    ),
    (
        "select '-1'::pos",
        "ERROR:  value for domain pos violates check constraint \"pos_check\"",
    ),
    (
        "select '150'::pos2",
        "ERROR:  value for domain pos2 violates check constraint \"pos2_check\"",
    ),
    ("select ' 15 '::pos + 1", "16"),
    (
        "select 'abc'::int",
        "ERROR:  invalid input syntax for type integer: \"abc\"",
    ),
];
