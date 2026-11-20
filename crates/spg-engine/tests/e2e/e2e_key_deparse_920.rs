//! 9.2.0 — a key's definition carries its NULLS treatment and timing, as
//! PostgreSQL 18.6 prints it: `pg_get_constraintdef` wrote `UNIQUE (a)` for
//! `UNIQUE NULLS NOT DISTINCT (a)` and dropped `DEFERRABLE [INITIALLY
//! DEFERRED]` from a key, and the constraint's index lost `NULLS NOT
//! DISTINCT` in `pg_indexes` and `pg_index`, so a dump restored a key
//! that took duplicate NULLs and checked at once. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_keys_definition_carries_its_nulls_and_timing() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE nd (a int, b int, c int, d int, e int, UNIQUE NULLS NOT DISTINCT (a), \
         UNIQUE NULLS DISTINCT (e))",
        "ALTER TABLE nd ADD CONSTRAINT nd_b UNIQUE NULLS NOT DISTINCT (b) DEFERRABLE INITIALLY DEFERRED",
        "CREATE UNIQUE INDEX nd_ix ON nd (d) NULLS NOT DISTINCT WHERE d > 0",
        "CREATE TABLE nk (id int PRIMARY KEY DEFERRABLE INITIALLY DEFERRED)",
        "CREATE TABLE nf (id int, CONSTRAINT nf_pk PRIMARY KEY (id) DEFERRABLE INITIALLY IMMEDIATE)",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    for (sql, want) in [
        (
            "SELECT conname, pg_get_constraintdef(oid) FROM pg_constraint \
             WHERE conrelid IN ('nd'::regclass, 'nk'::regclass, 'nf'::regclass) AND contype IN ('u', 'p') \
             ORDER BY 1",
            "nd_a_key|UNIQUE NULLS NOT DISTINCT (a)\n\
             nd_b|UNIQUE NULLS NOT DISTINCT (b) DEFERRABLE INITIALLY DEFERRED\n\
             nd_e_key|UNIQUE (e)\n\
             nf_pk|PRIMARY KEY (id) DEFERRABLE\n\
             nk_pkey|PRIMARY KEY (id) DEFERRABLE INITIALLY DEFERRED",
        ),
        (
            "SELECT indexdef FROM pg_indexes WHERE tablename = 'nd' ORDER BY indexname",
            "CREATE UNIQUE INDEX nd_a_key ON public.nd USING btree (a) NULLS NOT DISTINCT\n\
             CREATE UNIQUE INDEX nd_b ON public.nd USING btree (b) NULLS NOT DISTINCT\n\
             CREATE UNIQUE INDEX nd_e_key ON public.nd USING btree (e)\n\
             CREATE UNIQUE INDEX nd_ix ON public.nd USING btree (d) NULLS NOT DISTINCT WHERE (d > 0)",
        ),
        (
            "SELECT indexrelid::regclass, indnullsnotdistinct FROM pg_index \
             WHERE indrelid = 'nd'::regclass ORDER BY indexrelid::regclass::text",
            "nd_a_key|t\nnd_b|t\nnd_e_key|f\nnd_ix|t",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
    let dump = e.dump_sql().unwrap();
    assert!(
        dump.contains("  UNIQUE NULLS NOT DISTINCT (b) DEFERRABLE INITIALLY DEFERRED"),
        "{dump}"
    );
    assert!(dump.contains("  PRIMARY KEY (id) DEFERRABLE\n"), "{dump}");
}
