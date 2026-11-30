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

/// A batch reports the first row that breaks a key, and of that row's keys
/// the one PostgreSQL checks first, by index OID: a CREATE TABLE's primary
/// key comes before its UNIQUEs, one added by ALTER after them. SPG reported
/// its constraints before its unique indexes, whichever row broke them.
#[test]
fn a_batch_reports_its_first_broken_row_and_key() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE pr (a int PRIMARY KEY, b int UNIQUE, c int)",
        "CREATE UNIQUE INDEX pr_c ON pr (c)",
        "INSERT INTO pr VALUES (1, 1, 1), (2, 2, 2)",
        "CREATE TABLE q1 (b int UNIQUE, a int PRIMARY KEY)",
        "INSERT INTO q1 VALUES (1, 1)",
        "CREATE TABLE q2 (a int, b int UNIQUE)",
        "ALTER TABLE q2 ADD PRIMARY KEY (a)",
        "INSERT INTO q2 VALUES (1, 1)",
        "CREATE TABLE pd (a int PRIMARY KEY DEFERRABLE INITIALLY DEFERRED, b int UNIQUE)",
        "INSERT INTO pd VALUES (1, 1)",
        "CREATE TABLE po (a int, b int, c int)",
        "CREATE UNIQUE INDEX po_c ON po (c)",
        "ALTER TABLE po ADD UNIQUE (b)",
        "INSERT INTO po VALUES (1, 1, 1)",
        "CREATE TABLE pq (a int, b int, c int)",
        "CREATE UNIQUE INDEX pq_a ON pq (a)",
        "ALTER TABLE pq ADD UNIQUE (b)",
        "CREATE UNIQUE INDEX pq_c ON pq (c)",
        "INSERT INTO pq VALUES (1, 1, 1)",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, key) in [
        ("INSERT INTO pr VALUES (5, 1, 5), (1, 9, 9)", "pr_b_key"),
        ("INSERT INTO pr VALUES (6, 6, 1), (7, 1, 7)", "pr_c"),
        ("INSERT INTO pr VALUES (1, 1, 1)", "pr_pkey"),
        (
            "INSERT INTO pr VALUES (8, 8, 2), (9, 9, 9), (9, 9, 9)",
            "pr_c",
        ),
        ("INSERT INTO pr VALUES (3, 3, 3), (3, 4, 4)", "pr_pkey"),
        ("INSERT INTO q1 VALUES (1, 1)", "q1_pkey"),
        ("INSERT INTO q2 VALUES (1, 1)", "q2_b_key"),
        // a deferred key is checked at COMMIT, not here
        ("INSERT INTO pd VALUES (1, 1)", "pd_b_key"),
        ("INSERT INTO pd VALUES (1, 2)", "pd_pkey"),
        // a unique index made before a constraint is checked before it
        ("INSERT INTO po VALUES (2, 1, 1)", "po_c"),
        ("INSERT INTO pq VALUES (2, 1, 1)", "pq_b_key"),
    ] {
        let err = e.execute(sql).unwrap_err().to_string();
        assert!(err.contains(&format!("\"{key}\"")), "{sql}: {err}");
    }
}

/// An UPDATE reports the first new row that breaks a key and that row's key
/// PostgreSQL checks first, as an INSERT does; a DEFERRABLE key after the
/// others. SPG checked its constraints before its unique indexes.
#[test]
fn an_update_reports_its_first_broken_row_and_key() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE pu (a int PRIMARY KEY, b int UNIQUE, c int)",
        "CREATE UNIQUE INDEX pu_c ON pu (c)",
        "INSERT INTO pu VALUES (1, 1, 1), (2, 2, 2), (3, 3, 3), (4, 4, 4)",
        "CREATE TABLE pw (a int PRIMARY KEY DEFERRABLE, b int UNIQUE)",
        "INSERT INTO pw VALUES (1, 1), (2, 2)",
        "CREATE TABLE pq2 (a int, b int, c int)",
        "CREATE UNIQUE INDEX pq2_a ON pq2 (a)",
        "ALTER TABLE pq2 ADD UNIQUE (b)",
        "CREATE UNIQUE INDEX pq2_c ON pq2 (c)",
        "INSERT INTO pq2 VALUES (1, 1, 1), (2, 2, 2)",
        "CREATE TABLE px (k int PRIMARY KEY, b int UNIQUE, c int)",
        "CREATE UNIQUE INDEX px_c ON px (c)",
        "INSERT INTO px VALUES (1, 1, 1), (2, 2, 2)",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, key) in [
        ("UPDATE pu SET a = 1, b = 1, c = 1 WHERE a = 2", "pu_pkey"),
        ("UPDATE pu SET c = 1 WHERE a IN (3, 4)", "pu_c"),
        ("UPDATE pu SET b = 1 WHERE a = 4", "pu_b_key"),
        ("UPDATE pw SET a = 1, b = 1 WHERE a = 2", "pw_b_key"),
        ("UPDATE pw SET a = 1 WHERE a = 2", "pw_pkey"),
        // the row written first breaks pu_c, the second pu_b_key
        (
            "UPDATE pu SET c = CASE a WHEN 3 THEN 1 ELSE c END, \
             b = CASE a WHEN 4 THEN 1 ELSE b END WHERE a IN (3, 4)",
            "pu_c",
        ),
        ("UPDATE pq2 SET b = 1, c = 1 WHERE a = 2", "pq2_b_key"),
        ("UPDATE px SET b = 1, c = 1 WHERE k = 2", "px_b_key"),
    ] {
        let err = e.execute(sql).unwrap_err().to_string();
        assert!(err.contains(&format!("\"{key}\"")), "{sql}: {err}");
    }
}

/// `ALTER COLUMN … TYPE` rebuilds what depends on the column, and PostgreSQL
/// gives each a new OID: the indexes (an expression's too), the constraints,
/// a constraint's index, a foreign key; the rest keep theirs, and comments
/// stay. A duplicate then names the key PostgreSQL checks first by the new
/// numbers. SPG kept every OID. The answers are PostgreSQL 18's.
#[test]
fn a_column_type_change_renumbers_what_it_rebuilds() {
    use spg_engine::QueryResult;
    let mut e = Engine::new();
    let rows = |e: &mut Engine, sql: &str| -> Vec<String> {
        match e.execute(sql).unwrap() {
            QueryResult::Rows { rows, .. } => rows
                .iter()
                .map(|r| {
                    (r.values.iter())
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
        "CREATE TABLE pt (a int PRIMARY KEY, b int UNIQUE, c int, d int, CHECK (b > 0))",
        "CREATE UNIQUE INDEX pt_c ON pt (c)",
        "CREATE INDEX pt_bd ON pt (b, d)",
        "CREATE INDEX pt_expr ON pt ((b + 1))",
        "COMMENT ON INDEX pt_bd IS 'bd'",
        "COMMENT ON CONSTRAINT pt_b_key ON pt IS 'key b'",
        "CREATE TABLE before_i AS SELECT relname, oid::int AS o FROM pg_class WHERE relname LIKE 'pt%'",
        "CREATE TABLE before_c AS SELECT conname, oid::int AS o FROM pg_constraint \
         WHERE conrelid = 'pt'::regclass",
        "CREATE TABLE pr (x int REFERENCES pt (b))",
        "CREATE TABLE before_t AS SELECT tgname FROM pg_trigger WHERE tgconstraint IN \
         (SELECT oid FROM pg_constraint WHERE conname = 'pr_x_fkey')",
        "ALTER TABLE pt ALTER COLUMN b TYPE bigint",
    ] {
        e.execute(sql).unwrap();
    }
    assert_eq!(
        rows(
            &mut e,
            "SELECT c.relname, c.oid::int = b.o FROM pg_class c JOIN before_i b USING (relname) \
             ORDER BY c.relname"
        ),
        [
            "pt t",
            "pt_b_key f",
            "pt_bd f",
            "pt_c t",
            "pt_expr f",
            "pt_pkey t"
        ]
    );
    assert_eq!(
        rows(
            &mut e,
            "SELECT c.conname, c.oid::int = b.o FROM pg_constraint c JOIN before_c b USING (conname) \
             ORDER BY c.conname"
        ),
        ["pt_a_not_null t", "pt_b_check f", "pt_b_key f", "pt_pkey t"]
    );
    assert_eq!(
        rows(
            &mut e,
            "SELECT obj_description('pt_bd'::regclass, 'pg_class'), \
             (SELECT obj_description(oid, 'pg_constraint') FROM pg_constraint WHERE conname = 'pt_b_key')"
        ),
        ["bd key b"]
    );
    // in the order they were made; a foreign key's triggers too, named for their numbers
    assert_eq!(
        rows(
            &mut e,
            "SELECT relname FROM pg_class WHERE relname IN ('pt_b_key', 'pt_bd', 'pt_expr') ORDER BY oid"
        ),
        ["pt_b_key", "pt_bd", "pt_expr"]
    );
    assert_eq!(
        rows(
            &mut e,
            "SELECT count(*) FROM pg_trigger JOIN before_t USING (tgname)"
        ),
        ["0"]
    );
    e.execute("INSERT INTO pt VALUES (1, 1, 1, 1)").unwrap();
    let err = e
        .execute("INSERT INTO pt VALUES (2, 1, 1, 2)")
        .unwrap_err()
        .to_string();
    assert!(err.contains("\"pt_c\""), "{err}");
}
