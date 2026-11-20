//! 9.2.0 — `PRIMARY KEY (…) INCLUDE (…)` and `UNIQUE (…) INCLUDE (…)`, which
//! SPG refused as a syntax error (so a dump with one did not restore): the
//! key is the listed columns alone, the index carries the others, and the
//! catalogs print it as PostgreSQL 18.6 does, the generated name taking the
//! INCLUDE columns too. Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_key_carries_its_include_columns() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE nd (a int, b int, c int, d int, e int)",
        "ALTER TABLE nd ADD CONSTRAINT nd_c UNIQUE (c) INCLUDE (d)",
        "ALTER TABLE nd ADD CONSTRAINT nd_cd UNIQUE NULLS NOT DISTINCT (c, d) INCLUDE (a) DEFERRABLE",
        "CREATE TABLE pk (id int, v text, w int, PRIMARY KEY (id) INCLUDE (v, w))",
        "CREATE TABLE uq (x int, y int, UNIQUE (x) INCLUDE (y))",
        "CREATE INDEX ix ON nd (e) INCLUDE (b)",
        "CREATE UNIQUE INDEX ux ON nd (b) INCLUDE (e) WHERE b > 0",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    let tables = "('nd'::regclass, 'pk'::regclass, 'uq'::regclass)";
    for (sql, want) in [
        (
            format!(
                "SELECT conname, pg_get_constraintdef(oid) FROM pg_constraint \
                 WHERE conrelid IN {tables} AND contype IN ('u', 'p') ORDER BY 1"
            ),
            "nd_c|UNIQUE (c) INCLUDE (d)\n\
             nd_cd|UNIQUE NULLS NOT DISTINCT (c, d) INCLUDE (a) DEFERRABLE\n\
             pk_pkey|PRIMARY KEY (id) INCLUDE (v, w)\n\
             uq_x_y_key|UNIQUE (x) INCLUDE (y)",
        ),
        (
            "SELECT indexname, indexdef FROM pg_indexes WHERE tablename IN ('nd', 'pk', 'uq') ORDER BY 1"
                .into(),
            "ix|CREATE INDEX ix ON public.nd USING btree (e) INCLUDE (b)\n\
             nd_c|CREATE UNIQUE INDEX nd_c ON public.nd USING btree (c) INCLUDE (d)\n\
             nd_cd|CREATE UNIQUE INDEX nd_cd ON public.nd USING btree (c, d) INCLUDE (a) NULLS NOT DISTINCT\n\
             pk_pkey|CREATE UNIQUE INDEX pk_pkey ON public.pk USING btree (id) INCLUDE (v, w)\n\
             uq_x_y_key|CREATE UNIQUE INDEX uq_x_y_key ON public.uq USING btree (x) INCLUDE (y)\n\
             ux|CREATE UNIQUE INDEX ux ON public.nd USING btree (b) INCLUDE (e) WHERE (b > 0)",
        ),
        (
            format!(
                "SELECT indexrelid::regclass::text, indnatts, indnkeyatts, indkey::text FROM pg_index \
                 WHERE indrelid IN {tables} ORDER BY 1"
            ),
            "ix|2|1|5 2\nnd_c|2|1|3 4\nnd_cd|3|2|3 4 1\npk_pkey|3|1|1 2 3\nuq_x_y_key|2|1|1 2\nux|2|1|2 5",
        ),
        // the key is x alone: a second row of x = 1 collides whatever y is
        (
            "INSERT INTO uq VALUES (1, 1), (1, 2)".into(),
            "ERROR:  23505: duplicate key value violates unique constraint \"uq_x_y_key\" on table \"uq\"\n\
             DETAIL:  Key (x)=(1) already exists.",
        ),
        (
            "ALTER TABLE nd ADD CONSTRAINT bad UNIQUE (a) INCLUDE (nosuch)".into(),
            "ERROR:  42703: column \"nosuch\" named in key does not exist",
        ),
    ] {
        assert_eq!(run(&mut e, &sql), want, "{sql}");
    }
    let dump = e.dump_sql().unwrap();
    assert!(dump.contains("  PRIMARY KEY (id) INCLUDE (v, w)"), "{dump}");
}
