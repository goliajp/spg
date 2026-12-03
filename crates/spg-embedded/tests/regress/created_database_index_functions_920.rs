//! 9.2.0 — an index over a user function is built and kept in a database
//! made by CREATE DATABASE as in the datadir's own. The functions an index
//! expression calls were gathered into a scratch catalog that named no
//! database, so there `CREATE INDEX … (fv(n))` over rows, and an INSERT
//! into a table with such an index, failed with `function fv(integer)
//! does not exist`. Each database is tried in an engine of its own, so a
//! function of the same name in the other one cannot answer for it.
//! Answers are PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

fn rows(db: &mut Database, sql: &str) -> Vec<String> {
    db.query(sql)
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
        .into_iter()
        .map(|r| match &r[0] {
            Value::Text(s) => s.to_string(),
            other => spg_engine::eval::value_to_text(other),
        })
        .collect()
}

#[test]
fn an_index_over_a_user_function_is_built_in_either_database() {
    for database in ["postgres", "x1"] {
        let mut db = Database::open_in_memory();
        db.execute("CREATE DATABASE x1").unwrap();
        db.execute(&format!("SET spg.database = '{database}'"))
            .unwrap();
        for sql in [
            "CREATE FUNCTION fv(x int) RETURNS int LANGUAGE sql AS 'SELECT x + 1'",
            "CREATE FUNCTION fp(x int) RETURNS int LANGUAGE plpgsql IMMUTABLE AS 'BEGIN RETURN x * 10; END'",
            "CREATE TABLE j (n int)",
            "INSERT INTO j VALUES (1), (2)",
            "CREATE INDEX jv ON j (fv(n))",
            "CREATE INDEX jp ON j (fp(n))",
            "CREATE INDEX jw ON j (n) WHERE fv(n) > 2",
            "INSERT INTO j VALUES (3)",
            "CREATE SCHEMA sf",
            "CREATE FUNCTION sf.g(x int) RETURNS int LANGUAGE sql AS 'SELECT x * 2'",
            "SET search_path = sf, public",
            "CREATE INDEX jg ON j (g(n))",
            "INSERT INTO j VALUES (4)",
            "RESET search_path",
        ] {
            db.execute(sql)
                .unwrap_or_else(|e| panic!("{database}: {sql}: {e}"));
        }
        assert_eq!(
            rows(&mut db, "SELECT n FROM j WHERE fv(n) = 3"),
            ["2"],
            "{database}"
        );
        assert_eq!(
            rows(&mut db, "SELECT n FROM j WHERE fp(n) = 30"),
            ["3"],
            "{database}"
        );
        assert_eq!(
            rows(
                &mut db,
                "SELECT indexname FROM pg_indexes WHERE tablename = 'j' ORDER BY 1"
            ),
            ["jg", "jp", "jv", "jw"],
            "{database}"
        );
    }
}
