//! 9.2.0 — the vacuum a statement asked for runs when the statement has
//! ended, and what the log says of the statement does not depend on it: a
//! crash with no checkpoint leaves every row as it was.

use spg_embedded::{Database, QueryResult};

fn answer(db: &mut Database, sql: &str) -> String {
    let rows = db.query(sql).unwrap();
    let row = |r: &Vec<spg_embedded::Value>| {
        let cells = r.iter().map(spg_engine::eval::value_to_text);
        cells.collect::<Vec<_>>().join(":")
    };
    rows.iter().map(row).collect::<Vec<_>>().join(",")
}

fn vacuums(db: &mut Database, table: &str) -> u64 {
    let of = format!("SELECT autovacuum_count FROM pg_stat_user_tables WHERE relname = '{table}'");
    answer(db, &of).parse().unwrap()
}

fn holds(db: &mut Database, when: &str) {
    let rows: Vec<String> = (1..=100).map(|i| format!("{i}:n{i}")).collect();
    let s = "SELECT id, name FROM s ORDER BY id";
    assert_eq!(answer(db, s), rows.join(","), "{when}");
    for (sql, want) in [
        ("SELECT name FROM s WHERE id = 75", "n75"),
        ("SELECT count(*), count(DISTINCT i) FROM log", "100:100"),
        (
            "SELECT count(*), count(*) FILTER (WHERE name = 'new') FROM t",
            "1500:1500",
        ),
        ("SELECT name FROM t WHERE id = 750", "new"),
        ("SELECT count(*), sum(i) FROM other", "1:1"),
        // logged as its rows, not as its text
        (
            "SELECT count(*), count(*) FILTER (WHERE name = 'seen') FROM u",
            "1500:1500",
        ),
        ("SELECT name FROM u WHERE id = 750", "seen"),
    ] {
        assert_eq!(answer(db, sql), want, "{when}: {sql}");
    }
    let count = "DO $$ BEGIN INSERT INTO counted SELECT count(*) FROM t; END $$";
    db.execute("DELETE FROM counted").unwrap();
    db.execute(count).unwrap();
    assert_eq!(answer(db, "SELECT n FROM counted"), "1500", "{when}");
}

#[test]
fn a_vacuum_at_a_statements_end_survives_a_crash() {
    let nanos = crate::common::unique_nanos();
    let dir = std::env::temp_dir()
        .join("spg-tests")
        .join(format!("spg-statement-frame-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("spg.db");
    {
        let mut db = Database::open_path(&db_path).unwrap();
        for sql in [
            "CREATE TABLE t (id int PRIMARY KEY, name text)",
            "CREATE TABLE s (id int PRIMARY KEY, name text)",
            "CREATE TABLE u (id int PRIMARY KEY, name text)",
            "CREATE TABLE other (i int)",
            "CREATE TABLE log (i int)",
            "CREATE TABLE counted (n int)",
            "INSERT INTO t SELECT g, 'old' FROM generate_series(1, 1500) g",
            "INSERT INTO s SELECT g, 'old' FROM generate_series(1, 100) g",
            "INSERT INTO u SELECT g, 'old' FROM generate_series(1, 1500) g",
            "CREATE FUNCTION wr() RETURNS trigger LANGUAGE plpgsql AS $$ \
             BEGIN UPDATE t SET name = 'new'; RETURN NULL; END $$",
            "CREATE TRIGGER w AFTER INSERT ON other FOR EACH ROW EXECUTE FUNCTION wr()",
            "CREATE FUNCTION f(i int) RETURNS text LANGUAGE plpgsql VOLATILE AS $$ \
             BEGIN INSERT INTO log VALUES (i); RETURN 'n' || i; END $$",
        ] {
            db.execute(sql).unwrap();
        }
        let with = "WITH x AS (INSERT INTO other VALUES (1) RETURNING i) \
                    SELECT count(*), count(*) FILTER (WHERE name = 'old') FROM t";
        // `query` logs nothing
        let QueryResult::Rows { rows, .. } = db.execute(with).unwrap() else {
            panic!("no rows");
        };
        let counts: Vec<String> = rows[0]
            .values
            .iter()
            .map(spg_engine::eval::value_to_text)
            .collect();
        assert_eq!(counts, ["1500", "1500"]);
        assert_eq!(vacuums(&mut db, "t"), 1);
        // one dead row short of a vacuum, which the first call's row asks for
        for _ in 0..9 {
            db.execute("UPDATE s SET name = 'mid'").unwrap();
        }
        db.execute("UPDATE s SET name = 'mid' WHERE id < 100")
            .unwrap();
        assert_eq!(vacuums(&mut db, "s"), 0);
        db.execute("UPDATE s SET name = f(id)").unwrap();
        assert_eq!(vacuums(&mut db, "s"), 1);
        db.execute("UPDATE u SET name = 'seen'").unwrap();
        assert_eq!(vacuums(&mut db, "u"), 1);
        holds(&mut db, "before the crash");
        db.simulate_crash();
    }
    Database::force_unlock(&db_path).unwrap();
    let mut db = Database::open_path(&db_path).unwrap();
    holds(&mut db, "after the crash");
    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}
