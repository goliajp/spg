//! 9.2.0 — a table attached as a partition whose columns do not fit its
//! parent is refused as PostgreSQL 18.6 refuses it, whose words these are;
//! one of another collation was taken.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_partition_s_columns_are_its_parents() {
    let mut e = Engine::new();
    let cases = [
        (
            "create table p (k int, v text, w bigint) partition by list (k)",
            "",
        ),
        ("create table p3 (k int, v text, w bigint, extra int)", ""),
        (
            "alter table p attach partition p3 for values in (3)",
            "ERROR:  42804: table \"p3\" contains column \"extra\" not found in parent \"p\"\nDETAIL:  The new partition may contain only the columns present in parent.",
        ),
        ("create table p4 (k int, v text)", ""),
        (
            "alter table p attach partition p4 for values in (4)",
            "ERROR:  42804: child table is missing column \"w\"",
        ),
        ("create table p5 (k int, v varchar, w bigint)", ""),
        (
            "alter table p attach partition p5 for values in (5)",
            "ERROR:  42804: child table \"p5\" has different type for column \"v\"",
        ),
        ("create table p6 (k bigint, v text, w bigint)", ""),
        (
            "alter table p attach partition p6 for values in (6)",
            "ERROR:  42804: child table \"p6\" has different type for column \"k\"",
        ),
        ("create table p7 (k int, v text, w bigint, extra int)", ""),
        (
            "alter table p attach partition p7 for values in (7)",
            "ERROR:  42804: table \"p7\" contains column \"extra\" not found in parent \"p\"\nDETAIL:  The new partition may contain only the columns present in parent.",
        ),
        (
            "create table p8 (k int, v text collate \"C\", w bigint)",
            "",
        ),
        (
            "alter table p attach partition p8 for values in (8)",
            "ERROR:  42P21: child table \"p8\" has different collation for column \"v\"",
        ),
        ("create table p9 (k int, v text, w numeric)", ""),
        (
            "alter table p attach partition p9 for values in (9)",
            "ERROR:  42804: child table \"p9\" has different type for column \"w\"",
        ),
    ];
    for (sql, want) in cases {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
#[test]
fn enum_and_domain_columns_are_their_types() {
    let mut e = Engine::new();
    let cases = [
        ("create type mood as enum ('a','b')", ""),
        ("create type tone as enum ('a','b')", ""),
        ("create domain dpos as int check (value > 0)", ""),
        (
            "create table q (k int, m mood, d int) partition by list (k)",
            "",
        ),
        ("create table q1 (k int, m tone, d int)", ""),
        (
            "alter table q attach partition q1 for values in (1)",
            "ERROR:  42804: child table \"q1\" has different type for column \"m\"",
        ),
        ("create table q2 (k int, m mood, d dpos)", ""),
        (
            "alter table q attach partition q2 for values in (2)",
            "ERROR:  42804: child table \"q2\" has different type for column \"d\"",
        ),
        ("create table q4 (k int, m mood, d int)", ""),
        ("alter table q attach partition q4 for values in (4)", ""),
        (
            "create table r (k int, t text collate \"default\") partition by list (k)",
            "",
        ),
        ("create table r1 (k int, t text)", ""),
        ("alter table r attach partition r1 for values in (1)", ""),
    ];
    for (sql, want) in cases {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
