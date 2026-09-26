//! v7.37.18 (18.4 / 18.5 / 18.6 / 18.16) — accept-and-no-op for
//! ALTER COLUMN sub-subjects pg_dump emits but SPG treats as
//! N/A:
//!   - SET STATISTICS <n>     (18.4 — planner stats budget)
//!   - SET COMPRESSION <m>    (18.5 — pglz/lz4/zstd; SPG storage
//!                                    is engine-managed)
//!   - SET STORAGE <m>        (18.6 — plain/external/extended/main;
//!                                    SPG uses one in-line tier)
//!   - ALTER CONSTRAINT … {DEFERRABLE | INITIALLY DEFERRED}
//!                            (18.16 — SPG enforces immediately)

use spg_engine::Engine;

fn fresh() -> Engine {
    let mut e = Engine::new();
    e.execute("CREATE TABLE t (id INT NOT NULL, name TEXT)")
        .unwrap();
    e
}

#[test]
fn alter_column_set_statistics_accepted() {
    let mut e = fresh();
    e.execute("ALTER TABLE t ALTER COLUMN name SET STATISTICS 1000")
        .unwrap();
    e.execute("ALTER TABLE t ALTER COLUMN name SET STATISTICS -1")
        .unwrap();
}

#[test]
fn alter_column_set_compression_accepted() {
    let mut e = fresh();
    for codec in ["pglz", "lz4", "zstd", "default"] {
        let sql = format!("ALTER TABLE t ALTER COLUMN name SET COMPRESSION {codec}");
        e.execute(&sql).unwrap();
    }
}

#[test]
fn alter_column_set_storage_accepted() {
    let mut e = fresh();
    for mode in ["plain", "external", "extended", "main"] {
        let sql = format!("ALTER TABLE t ALTER COLUMN name SET STORAGE {mode}");
        e.execute(&sql).unwrap();
    }
}

#[test]
fn alter_constraint_deferrable_accepted() {
    let mut e = fresh();
    e.execute("CREATE TABLE p (id INT NOT NULL PRIMARY KEY)")
        .unwrap();
    e.execute(
        "CREATE TABLE c (id INT NOT NULL, pid INT NOT NULL, \
         CONSTRAINT c_pid_fk FOREIGN KEY (pid) REFERENCES p(id))",
    )
    .unwrap();
    // PG dumps may emit ALTER CONSTRAINT to toggle deferral.
    // SPG enforces immediately; accept-and-no-op.
    e.execute("ALTER TABLE c ALTER CONSTRAINT c_pid_fk DEFERRABLE INITIALLY DEFERRED")
        .unwrap();
    e.execute("ALTER TABLE c ALTER CONSTRAINT c_pid_fk NOT DEFERRABLE")
        .unwrap();
}

/// 9.2.0 — a subaction accepted without effect ends at the comma that
/// starts the next one. It consumed to the statement's end, so every
/// subaction after it was dropped while the statement reported success
/// (measured on the published 9.1.0 image). PostgreSQL 18 runs them all.
#[test]
fn a_subaction_without_effect_does_not_swallow_the_next() {
    let columns = |e: &mut Engine| -> Vec<String> {
        match e
            .execute(
                "SELECT column_name FROM information_schema.columns \
                 WHERE table_name = 't' ORDER BY ordinal_position",
            )
            .unwrap()
        {
            spg_engine::QueryResult::Rows { rows, .. } => {
                rows.iter().map(|r| format!("{:?}", r.values[0])).collect()
            }
            other => panic!("{other:?}"),
        }
    };
    for noop in [
        "ALTER COLUMN name SET STATISTICS 100",
        "ALTER COLUMN name SET STORAGE PLAIN",
        "SET (fillfactor = 70, autovacuum_enabled = false)",
        "RESET (fillfactor)",
        "SET WITHOUT CLUSTER",
        "SET LOGGED",
        "SET TABLESPACE pg_default",
        "REPLICA IDENTITY FULL",
    ] {
        let mut e = fresh();
        e.execute(&format!(
            "ALTER TABLE t ADD COLUMN x INT, {noop}, ADD COLUMN y INT"
        ))
        .unwrap();
        assert_eq!(columns(&mut e).len(), 4, "{noop}: {:?}", columns(&mut e));
    }
}
