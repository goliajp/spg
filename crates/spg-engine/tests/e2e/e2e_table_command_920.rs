//! 9.2.0 — the TABLE command of a catalog, with ONLY or `*`, after a WITH
//! and as an INSERT's source. Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_table_is_named_as_from_names_it() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE tb (a int)",
        "CREATE TABLE tbc () INHERITS (tb)",
        "INSERT INTO tb VALUES (1)",
        "INSERT INTO tbc VALUES (2)",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, want) in [
        ("TABLE tb", "1\n2"),
        ("TABLE ONLY tb", "1"),
        ("TABLE tb *", "1\n2"),
        ("TABLE public.tb ORDER BY a DESC", "2\n1"),
        ("WITH q AS (SELECT 5) TABLE q", "5"),
        ("SELECT amname FROM (TABLE pg_am) s LIMIT 1", "heap"),
        (
            "TABLE pg_catalog.pg_am LIMIT 1",
            "2|heap|heap_tableam_handler|t",
        ),
        ("TABLE pg_am LIMIT 1", "2|heap|heap_tableam_handler|t"),
        (
            "TABLE pg_am ORDER BY pg_am.oid LIMIT 1",
            "2|heap|heap_tableam_handler|t",
        ),
        ("TABLE tb EXCEPT TABLE ONLY tb", "2"),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
    e.execute("INSERT INTO tb TABLE ONLY tb").unwrap();
    assert_eq!(run(&mut e, "TABLE ONLY tb"), "1\n1");
    e.execute("TABLE tb x").unwrap_err();
}
