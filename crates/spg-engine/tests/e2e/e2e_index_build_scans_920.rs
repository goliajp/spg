//! 9.2.0 — building an index reads the table once, and PostgreSQL 18.6
//! counts that read in `pg_stat_user_tables`: one `seq_scan` and the live
//! rows in `seq_tup_read` per index, from CREATE INDEX, a key ALTER TABLE
//! adds or CREATE TABLE declares, and one more for the NOT NULL check of a
//! primary key over nullable columns. SPG counted none of them. Expected
//! values are PostgreSQL 18.6's, read after `pg_stat_force_next_flush()`.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn an_index_build_counts_a_scan_of_the_table() {
    let mut e = Engine::new();
    let stats = |e: &mut Engine, t: &str| {
        run(
            e,
            &format!(
                "SELECT seq_scan, seq_tup_read FROM pg_stat_user_tables WHERE relname = '{t}'"
            ),
        )
    };
    for sql in [
        "CREATE TABLE p (a int, b int NOT NULL, c int)",
        "INSERT INTO p SELECT g, g, g FROM generate_series(1, 5) g",
    ] {
        run(&mut e, sql);
    }
    for (sql, table, want) in [
        ("ALTER TABLE p ALTER c SET NOT NULL", "p", "1|5"),
        ("ALTER TABLE p ADD PRIMARY KEY (b)", "p", "2|10"),
        ("ALTER TABLE p ADD UNIQUE (a), ADD UNIQUE (c)", "p", "4|20"),
        ("CREATE INDEX ON p (c) WHERE c > 2", "p", "5|25"),
        (
            "CREATE TABLE q (a int PRIMARY KEY, b int UNIQUE)",
            "q",
            "2|0",
        ),
        // a statement that fails builds nothing
        ("ALTER TABLE p ADD PRIMARY KEY (a)", "p", "5|25"),
        ("CREATE TABLE r (a int, b int)", "r", "0|0"),
        ("INSERT INTO r VALUES (1, 1), (2, 2)", "r", "0|0"),
        ("ALTER TABLE r ADD PRIMARY KEY (a)", "r", "2|4"),
    ] {
        run(&mut e, sql);
        assert_eq!(stats(&mut e, table), want, "{sql}");
    }
}
