//! v7.37.18 (18.17) — ALTER TABLE DROP CONSTRAINT widened from
//! FK-only to FK / PK / UNIQUE / CHECK. PG dumps emit
//! `DROP CONSTRAINT t_pkey` for table reshapes; SPG used to
//! reject those because the dispatcher only knew about FKs.
//!
//! A dropped PRIMARY KEY or UNIQUE takes its index with it, as on
//! PostgreSQL; SPG left `t_pkey` (and a composite key's probe index) in
//! pg_indexes.

use spg_engine::{Engine, EngineError};

#[test]
fn drop_constraint_primary_key() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE t (id INT NOT NULL, name TEXT, PRIMARY KEY (id))")
        .unwrap();
    e.execute("ALTER TABLE t DROP CONSTRAINT t_pkey").unwrap();
    // After PK drop, inserting two rows with the same id no
    // longer surfaces a uniqueness violation.
    e.execute("INSERT INTO t VALUES (1, 'a')").unwrap();
    e.execute("INSERT INTO t VALUES (1, 'b')").unwrap();
}

#[test]
fn drop_constraint_unique_via_synth_name() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE t (a INT NOT NULL, b INT NOT NULL, UNIQUE (a, b))")
        .unwrap();
    // v7.39 (read01 round 48) — DROP now resolves through the very
    // synthesiser pg_constraint reports from, so the name that works is the
    // name the catalog shows: PG's `<table>_<cols…>_key`. (The old
    // `<table>_uniq<idx>` this pinned was never printed by any view — DROP
    // and pg_constraint had simply disagreed; oracle-verified as t_a_b_key.)
    e.execute("ALTER TABLE t DROP CONSTRAINT t_a_b_key")
        .unwrap();
    e.execute("INSERT INTO t VALUES (1, 1)").unwrap();
    e.execute("INSERT INTO t VALUES (1, 1)").unwrap();
}

#[test]
fn drop_constraint_check_via_synth_name() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE t (id INT NOT NULL, status TEXT, CHECK (status IN ('a', 'b')))")
        .unwrap();
    // v7.39 (read01 round 48) — same fix: PG's `<table>_<col>_check` is what
    // pg_constraint prints and what DROP now accepts (oracle-verified).
    e.execute("ALTER TABLE t DROP CONSTRAINT t_status_check")
        .unwrap();
    // The CHECK is gone, so a previously-rejected value lands.
    e.execute("INSERT INTO t VALUES (1, 'z')").unwrap();
}

#[test]
fn drop_constraint_if_exists_silently_succeeds() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE t (id INT)").unwrap();
    e.execute("ALTER TABLE t DROP CONSTRAINT IF EXISTS nope")
        .unwrap();
}

#[test]
fn drop_constraint_unknown_without_if_exists_errors() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE t (id INT)").unwrap();
    let err = e.execute("ALTER TABLE t DROP CONSTRAINT nope").unwrap_err();
    // v7.39 (read01 round 47) — PG wording (42704 at the wire).
    assert!(matches!(
        err,
        EngineError::Unsupported(ref s)
            if s.contains("constraint \"nope\" of relation \"t\" does not exist")
    ));
}

#[test]
fn a_dropped_key_takes_its_index() {
    use spg_engine::QueryResult;
    let mut e = Engine::new();
    let indexes = |e: &mut Engine, t: &str| -> usize {
        let sql = format!("SELECT indexname FROM pg_indexes WHERE tablename = '{t}'");
        match e.execute(&sql).unwrap() {
            QueryResult::Rows { rows, .. } => rows.len(),
            other => panic!("{other:?}"),
        }
    };
    for (create, drop, table) in [
        (
            "CREATE TABLE a (id int PRIMARY KEY)",
            "ALTER TABLE a DROP CONSTRAINT a_pkey",
            "a",
        ),
        (
            "CREATE TABLE c (x int, y int, PRIMARY KEY (x, y))",
            "ALTER TABLE c DROP CONSTRAINT c_pkey",
            "c",
        ),
        (
            "CREATE TABLE u (x int UNIQUE)",
            "ALTER TABLE u DROP CONSTRAINT u_x_key",
            "u",
        ),
        (
            "CREATE TABLE n (x int, CONSTRAINT nx UNIQUE (x))",
            "ALTER TABLE n DROP CONSTRAINT nx",
            "n",
        ),
    ] {
        e.execute(create).unwrap();
        assert!(indexes(&mut e, table) > 0, "{create}");
        e.execute(drop).unwrap();
        assert_eq!(indexes(&mut e, table), 0, "{drop}");
    }
    // a second constraint over the same column keeps its own index and its rule
    for sql in [
        "CREATE TABLE d (x int)",
        "ALTER TABLE d ADD CONSTRAINT dx UNIQUE (x)",
        "ALTER TABLE d ADD CONSTRAINT dy UNIQUE (x)",
        "ALTER TABLE d DROP CONSTRAINT dx",
        "INSERT INTO d VALUES (1)",
    ] {
        e.execute(sql).unwrap();
    }
    assert_eq!(indexes(&mut e, "d"), 1);
    let err = e
        .execute("INSERT INTO d VALUES (1)")
        .unwrap_err()
        .to_string();
    assert!(err.contains("\"dy\""), "{err}");
}

/// A PRIMARY KEY added over a column a UNIQUE already keeps is a constraint of
/// its own (SPG took the UNIQUE for it and added nothing: the column stayed
/// nullable); and whichever of the two is dropped, the other keeps an index
/// pg_dump finds. The answers are PostgreSQL 18's.
#[test]
fn a_primary_key_over_a_unique_column_is_its_own() {
    use spg_engine::QueryResult;
    let mut e = Engine::new();
    let rows = |e: &mut Engine, sql: &str| -> Vec<String> {
        match e.execute(sql).unwrap() {
            QueryResult::Rows { rows, .. } => rows
                .iter()
                .map(|r| {
                    r.values
                        .iter()
                        .map(|v| match v {
                            spg_storage::Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
                            v => spg_engine::eval::value_to_text(v),
                        })
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect(),
            other => panic!("{other:?}"),
        }
    };
    for sql in [
        "CREATE TABLE zp (a int, b int UNIQUE)",
        "ALTER TABLE zp ADD PRIMARY KEY (b)",
        "CREATE TABLE zq (a int, b int UNIQUE)",
        "ALTER TABLE zq ADD PRIMARY KEY (b)",
        "ALTER TABLE zq DROP CONSTRAINT zq_pkey",
        "CREATE TABLE zs (a int, b int UNIQUE)",
        "ALTER TABLE zs ADD PRIMARY KEY (b)",
        "ALTER TABLE zs DROP CONSTRAINT zs_b_key",
        "CREATE TABLE zc (a int, b int, UNIQUE (a), UNIQUE (a, b))",
        "ALTER TABLE zc DROP CONSTRAINT zc_a_key",
        "CREATE TABLE r (x int)",
        "ALTER TABLE r ADD CONSTRAINT ry UNIQUE (x)",
        "ALTER TABLE r ADD CONSTRAINT rx UNIQUE (x)",
        "ALTER TABLE r DROP CONSTRAINT rx",
        "CREATE TABLE zr (a int, b int)",
        "ALTER TABLE zr ADD PRIMARY KEY (b)",
        "ALTER TABLE zr ADD UNIQUE (b)",
        "ALTER TABLE zr DROP CONSTRAINT zr_pkey",
    ] {
        e.execute(sql).unwrap();
    }
    assert_eq!(
        rows(
            &mut e,
            "SELECT conname, contype FROM pg_constraint WHERE conrelid = 'zp'::regclass ORDER BY 1"
        ),
        ["zp_b_key u", "zp_b_not_null n", "zp_pkey p"]
    );
    let err = e
        .execute("INSERT INTO zp VALUES (1, NULL)")
        .unwrap_err()
        .to_string();
    assert!(err.contains("not-null"), "{err}");
    assert_eq!(
        rows(
            &mut e,
            "SELECT tablename, indexname FROM pg_indexes \
                      WHERE tablename IN ('zp', 'zq', 'zr', 'zs', 'zc', 'r') ORDER BY 1, 2"
        ),
        [
            "r ry",
            "zc zc_a_b_key",
            "zp zp_b_key",
            "zp zp_pkey",
            "zq zq_b_key",
            "zr zr_b_key",
            "zs zs_pkey"
        ]
    );
    // pg_dump reads a table's indexes only when relhasindex says it has some
    assert_eq!(
        rows(
            &mut e,
            "SELECT relname, relhasindex FROM pg_class \
                      WHERE relname IN ('zq', 'zr', 'zs', 'zc') ORDER BY 1"
        ),
        ["zc t", "zq t", "zr t", "zs t"]
    );
    for (t, key) in [
        ("zq", "zq_b_key"),
        ("zr", "zr_b_key"),
        ("zs", "zs_pkey"),
        ("zc", "zc_a_b_key"),
    ] {
        e.execute(&format!("INSERT INTO {t} VALUES (1, 1)"))
            .unwrap();
        let err = e
            .execute(&format!("INSERT INTO {t} VALUES (1, 1)"))
            .unwrap_err()
            .to_string();
        assert!(err.contains(&format!("\"{key}\"")), "{t}: {err}");
    }
}
