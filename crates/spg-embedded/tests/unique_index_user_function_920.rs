//! 9.2.0 — a unique index whose key or predicate calls a user function
//! checks its key. The uniqueness check evaluated the key with no catalog,
//! so once such an index existed every INSERT and UPDATE of the table
//! failed with `function fp(integer) does not exist`, and so did building
//! the index over rows already there. Answers are PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

fn one(db: &mut Database, sql: &str) -> String {
    let rows = db.query(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    match &rows[0][0] {
        Value::Text(s) => s.to_string(),
        other => spg_engine::eval::value_to_text(other),
    }
}

fn refused(db: &mut Database, sql: &str) -> String {
    db.execute(sql)
        .err()
        .unwrap_or_else(|| panic!("{sql}: accepted"))
        .to_string()
}

#[test]
fn a_unique_index_over_a_user_function_checks_its_key_in_both_databases() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE DATABASE x1").unwrap();
    for database in ["postgres", "x1"] {
        let ok = |db: &mut Database, sql: &str| {
            db.execute(sql)
                .unwrap_or_else(|e| panic!("{database}: {sql}: {e}"));
        };
        ok(&mut db, &format!("SET spg.database = '{database}'"));
        for sql in [
            "CREATE FUNCTION fp(x int) RETURNS int LANGUAGE plpgsql IMMUTABLE AS 'BEGIN RETURN x * 10; END'",
            "CREATE FUNCTION fs(x int) RETURNS int LANGUAGE sql IMMUTABLE AS 'SELECT x + 1'",
            "CREATE TABLE j (n int)",
            "INSERT INTO j VALUES (1), (2)",
            "CREATE UNIQUE INDEX jp ON j (fp(n))",
            "CREATE UNIQUE INDEX js ON j (fs(n), n)",
            "INSERT INTO j VALUES (3)",
        ] {
            ok(&mut db, sql);
        }
        let dup = "duplicate key value violates unique constraint \"jp\"";
        let err = refused(&mut db, "INSERT INTO j VALUES (3)");
        assert!(err.contains(dup), "{database}: {err}");
        let err = refused(&mut db, "UPDATE j SET n = 1 WHERE n = 2");
        assert!(err.contains(dup), "{database}: {err}");
        ok(
            &mut db,
            "INSERT INTO j VALUES (3) ON CONFLICT (fp(n)) DO NOTHING",
        );
        ok(
            &mut db,
            "INSERT INTO j VALUES (3) ON CONFLICT (fp(n)) DO UPDATE SET n = excluded.n + 10",
        );
        // inside a transaction the keys it writes are claimed first
        for sql in ["BEGIN", "INSERT INTO j VALUES (5)", "COMMIT"] {
            ok(&mut db, sql);
        }
        assert_eq!(
            one(&mut db, "SELECT string_agg(n::text, ',' ORDER BY n) FROM j"),
            "1,2,5,13",
            "{database}"
        );

        ok(&mut db, "CREATE TABLE k (n int)");
        ok(&mut db, "INSERT INTO k VALUES (1), (1)");
        let err = refused(&mut db, "CREATE UNIQUE INDEX kd ON k (fp(n))");
        assert!(
            err.contains("could not create unique index \"kd\""),
            "{database}: {err}"
        );
        let err = refused(&mut db, "CREATE UNIQUE INDEX kx ON k (n, fp(n))");
        assert!(
            err.contains("could not create unique index \"kx\""),
            "{database}: {err}"
        );
        ok(&mut db, "CREATE INDEX kn ON k (n, fs(n))");
        assert_eq!(
            one(&mut db, "SELECT count(*) FROM k WHERE n = 1 AND fs(n) = 2"),
            "2",
            "{database}"
        );
        ok(&mut db, "CREATE UNIQUE INDEX kq ON k (n) WHERE fs(n) > 5");
        ok(&mut db, "INSERT INTO k VALUES (7)");
        let err = refused(&mut db, "INSERT INTO k VALUES (7)");
        assert!(
            err.contains("duplicate key value violates unique constraint \"kq\""),
            "{database}: {err}"
        );
        ok(&mut db, "INSERT INTO k VALUES (2), (2)");
        assert_eq!(
            one(&mut db, "SELECT string_agg(n::text, ',' ORDER BY n) FROM k"),
            "1,1,2,2,7",
            "{database}"
        );
        assert_eq!(
            one(
                &mut db,
                "SELECT string_agg(indexname, ',' ORDER BY indexname) FROM pg_indexes \
                 WHERE tablename IN ('j', 'k')"
            ),
            "jp,js,kn,kq",
            "{database}"
        );
    }
}
