//! 9.2.0 — a view in a database made by CREATE DATABASE is written through
//! as in the datadir's own. The view was looked up by the key the statement
//! named, which in a created database is not the key it is stored under:
//! an INSERT into `public.w` was refused as not auto-updatable (or the view
//! was not found at all when the search path was empty), and an INSTEAD
//! OF trigger's view was not found; a check option's refusal named the
//! view by its key. Each database is tried in an engine of its own.
//! Answers are PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

fn one(db: &mut Database, sql: &str) -> String {
    let rows = db.query(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    match &rows[0][0] {
        Value::Text(s) => s.to_string(),
        other => spg_engine::eval::value_to_text(other),
    }
}

fn in_database(database: &str) -> Database {
    let mut db = Database::open_in_memory();
    db.execute("CREATE DATABASE x1").unwrap();
    db.execute(&format!("SET spg.database = '{database}'"))
        .unwrap();
    db
}

fn ok(db: &mut Database, database: &str, sql: &str) {
    db.execute(sql)
        .unwrap_or_else(|e| panic!("{database}: {sql}: {e}"));
}

#[test]
fn a_view_keeps_its_own_columns_in_either_database() {
    for database in ["postgres", "x1"] {
        let mut db = in_database(database);
        for sql in [
            "CREATE TABLE b (id int, c int, hid int)",
            "CREATE VIEW v AS SELECT c, id FROM b",
            "CREATE VIEW v2 AS SELECT id, c FROM v",
            "CREATE TABLE s (k int, n int)",
            "INSERT INTO s VALUES (1, 70)",
            "INSERT INTO v VALUES (10, 1)",
            "INSERT INTO v2 VALUES (2, 20)",
            "UPDATE v2 SET c = c + n FROM s WHERE id = k",
        ] {
            ok(&mut db, database, sql);
        }
        let all = "SELECT string_agg(id || ':' || c, ',' ORDER BY id) FROM b";
        assert_eq!(one(&mut db, all), "1:80,2:20", "{database}");
        let hidden = db.query("SELECT 1 FROM v WHERE hid IS NULL");
        assert!(hidden.is_err(), "{database}");
        assert!(db.execute("UPDATE v SET id = 3 WHERE hid IS NULL").is_err());
        assert!(db.execute("INSERT INTO v VALUES (1, 2, 3)").is_err());
    }
}

#[test]
fn a_view_is_written_through_in_either_database() {
    for database in ["postgres", "x1"] {
        let mut db = in_database(database);
        for sql in [
            "CREATE SCHEMA sa",
            "CREATE TABLE b (id serial, c int)",
            "CREATE VIEW public.w AS SELECT id, c FROM b",
            "CREATE VIEW sa.w AS SELECT 1 AS other",
            "ALTER VIEW public.w ALTER COLUMN c SET DEFAULT 5",
            "SET search_path = sa, public",
            "INSERT INTO public.w (id) VALUES (10)",
            "RESET search_path",
            "CREATE TABLE sa.b2 (id int, c int DEFAULT 1)",
            "CREATE VIEW public.w2 AS SELECT id, c FROM sa.b2",
            "SET search_path = ''",
            "INSERT INTO public.w2 (id) VALUES (1)",
            "UPDATE public.w2 SET c = 3",
            "RESET search_path",
        ] {
            ok(&mut db, database, sql);
        }
        assert_eq!(
            one(&mut db, "SELECT id || '|' || c FROM b"),
            "10|5",
            "{database}"
        );
        assert_eq!(
            one(&mut db, "SELECT id || '|' || c FROM sa.b2"),
            "1|3",
            "{database}"
        );
    }
}

#[test]
fn a_check_option_and_an_instead_of_trigger_hold_in_either_database() {
    for database in ["postgres", "x1"] {
        let mut db = in_database(database);
        for sql in [
            "CREATE TABLE t (a int)",
            "CREATE VIEW cv AS SELECT a FROM t WHERE a > 0 WITH CHECK OPTION",
            "INSERT INTO cv VALUES (1)",
        ] {
            ok(&mut db, database, sql);
        }
        for sql in [
            "INSERT INTO cv VALUES (-1)",
            "UPDATE cv SET a = -5",
            "MERGE INTO cv USING (SELECT 1) s ON false WHEN NOT MATCHED THEN INSERT VALUES (-2)",
        ] {
            let err = db
                .execute(sql)
                .err()
                .unwrap_or_else(|| panic!("{database}: {sql}: accepted"))
                .to_string();
            assert!(
                err.contains("new row violates check option for view \"cv\""),
                "{database}: {sql}: {err}"
            );
        }
        // a cascaded option checks a lower view that has none of its own
        for sql in [
            "CREATE SCHEMA sa",
            "CREATE TABLE t2 (a int)",
            "CREATE VIEW v1 AS SELECT a FROM t2 WHERE a < 100",
            "CREATE VIEW sa.v2 AS SELECT a FROM v1 WHERE a > 0 WITH CASCADED CHECK OPTION",
            "INSERT INTO sa.v2 VALUES (5)",
        ] {
            ok(&mut db, database, sql);
        }
        for (sql, view) in [
            ("INSERT INTO sa.v2 VALUES (200)", "v1"),
            ("UPDATE sa.v2 SET a = 300", "v1"),
            (
                "MERGE INTO sa.v2 USING (SELECT 1) s ON false WHEN NOT MATCHED THEN INSERT VALUES (400)",
                "v1",
            ),
            ("INSERT INTO sa.v2 VALUES (-1)", "v2"),
        ] {
            let err = db
                .execute(sql)
                .err()
                .unwrap_or_else(|| panic!("{database}: {sql}: accepted"))
                .to_string();
            let want = format!("new row violates check option for view \"{view}\"");
            assert!(err.contains(&want), "{database}: {sql}: {err}");
        }
        assert_eq!(
            one(&mut db, "SELECT string_agg(a::text, ',') FROM t2"),
            "5",
            "{database}"
        );
        for sql in [
            "CREATE TABLE log (a int)",
            "CREATE VIEW iv AS SELECT a FROM t",
            "CREATE FUNCTION ivf() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN INSERT INTO log VALUES (NEW.a); RETURN NEW; END'",
            "CREATE TRIGGER ivt INSTEAD OF INSERT ON iv FOR EACH ROW EXECUTE FUNCTION ivf()",
            "INSERT INTO iv VALUES (7)",
        ] {
            ok(&mut db, database, sql);
        }
        assert_eq!(
            one(&mut db, "SELECT string_agg(a::text, ',' ORDER BY a) FROM t"),
            "1",
            "{database}"
        );
        assert_eq!(
            one(
                &mut db,
                "SELECT string_agg(a::text, ',' ORDER BY a) FROM log"
            ),
            "7",
            "{database}"
        );
    }
}
