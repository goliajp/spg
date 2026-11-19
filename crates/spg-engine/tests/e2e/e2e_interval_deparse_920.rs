//! 9.2.0 — an `INTERVAL '…'` constant beside an arithmetic operator reads
//! back in PostgreSQL 18.6's form, `(t + '01:00:00'::interval)`, in a view
//! and a constraint; SPG printed it as written, `INTERVAL '1 hour'`.
//! Expected texts are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn an_interval_constant_reads_back_as_postgresql_prints_it() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE tk (t timestamp, i interval)",
        "CREATE VIEW vk1 AS SELECT t + interval '1 hour' AS a, t - '2 days'::interval AS b, \
         interval '1 day 2 hours' AS d FROM tk",
        "CREATE VIEW vk4 AS SELECT t FROM tk \
         WHERE t + interval '1 day' BETWEEN timestamp '2024-01-01' AND t + interval '2 days'",
        "ALTER TABLE tk ADD CONSTRAINT ck CHECK (t + interval '1 hour' > timestamp '2000-01-01')",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    for (sql, want) in [
        (
            "SELECT pg_get_viewdef('vk1')",
            " SELECT (t + '01:00:00'::interval) AS a,\n    (t - '2 days'::interval) AS b,\n    \
             '1 day 02:00:00'::interval AS d\n   FROM tk;",
        ),
        (
            "SELECT pg_get_viewdef('vk4')",
            " SELECT t\n   FROM tk\n  WHERE (((t + '1 day'::interval) >= '2024-01-01 00:00:00'::timestamp without time zone) \
             AND ((t + '1 day'::interval) <= (t + '2 days'::interval)));",
        ),
        (
            "SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conname = 'ck'",
            "CHECK (((t + '01:00:00'::interval) > '2000-01-01 00:00:00'::timestamp without time zone))",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
