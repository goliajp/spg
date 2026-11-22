//! 9.2.0 — a table whose row type a column uses and which a view reads
//! names every dependent in one refusal, and with CASCADE in one notice, as
//! PostgreSQL 18.6 does. SPG named the column alone, and with CASCADE sent
//! two notices. Expected values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn every_dependent_of_a_dropped_table_is_in_one_message() {
    let mut e = Engine::new();
    for (sql, want) in [
        ("CREATE TABLE t (a int, b text)", ""),
        ("CREATE TABLE u (id int, r t)", ""),
        ("CREATE VIEW tv AS SELECT a FROM t", ""),
        (
            "DROP TABLE t",
            "ERROR:  2BP01: cannot drop table t because other objects depend on it
DETAIL:  column r of table u depends on type t
view tv depends on table t
HINT:  Use DROP ... CASCADE to drop the dependent objects too.",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
    let _ = e.take_notices();
    assert_eq!(run(&mut e, "DROP TABLE t CASCADE"), "");
    let notices: Vec<String> = e.take_notices().into_iter().map(|n| n.message).collect();
    assert_eq!(
        notices,
        [
            "drop cascades to 2 other objects\nDETAIL:  drop cascades to column r of table u\ndrop cascades to view tv"
        ]
    );
    assert_eq!(
        run(
            &mut e,
            "SELECT count(*) FROM pg_attribute WHERE attrelid = 'u'::regclass AND attname = 'r'"
        ),
        "0"
    );
}
