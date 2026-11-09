//! 9.2.0 — names in a database made by CREATE DATABASE resolve as in the
//! datadir's own: `'public.p_pkey'::regclass` and `'di'::regclass` find
//! the index, `ALTER INDEX ti RENAME TO ti2` renames this database's index
//! even when another database has one of either name, and a sequence a
//! default names is written with its schema when the path does not reach
//! it. An index's key had dropped its table's database, the rename looked
//! for the name in every database's tables, and an exactly named sequence
//! was not found. Answers are PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

fn rows(db: &mut Database, sql: &str) -> Vec<String> {
    db.query(sql)
        .unwrap()
        .into_iter()
        .map(|r| {
            r.iter()
                .map(|v| match v {
                    Value::Text(s) => s.to_string(),
                    other => spg_engine::eval::value_to_text(other),
                })
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect()
}

#[test]
fn names_in_a_created_database_resolve_there() {
    let mut db = Database::open_in_memory();
    // the datadir's own database holds indexes of the same names
    for sql in [
        "CREATE TABLE p (k int PRIMARY KEY, t text)",
        "CREATE INDEX ti ON p (t)",
        "CREATE INDEX ti2 ON p (k)",
    ] {
        db.execute(sql).unwrap();
    }
    db.execute("CREATE DATABASE x1").unwrap();
    db.execute("SET spg.database = 'x1'").unwrap();
    for sql in [
        "CREATE TABLE p (k int PRIMARY KEY, t text)",
        "CREATE INDEX di ON p (t)",
        "CREATE INDEX ti ON p (t)",
    ] {
        db.execute(sql).unwrap();
    }
    assert_eq!(
        rows(
            &mut db,
            "SELECT 'p_pkey'::regclass::text, 'public.p_pkey'::regclass::text"
        ),
        ["p_pkey|p_pkey"]
    );
    assert_eq!(
        rows(&mut db, "SELECT pg_get_indexdef('di'::regclass)"),
        ["CREATE INDEX di ON public.p USING btree (t)"]
    );
    db.execute("ALTER INDEX ti RENAME TO ti2").unwrap();
    assert_eq!(
        rows(
            &mut db,
            "SELECT relname FROM pg_class WHERE relname IN ('ti', 'ti2') ORDER BY 1"
        ),
        ["ti2"]
    );
    db.execute("DROP INDEX public.di").unwrap();
    assert_eq!(
        rows(
            &mut db,
            "SELECT count(*) FROM pg_class WHERE relname = 'di'"
        ),
        ["0"]
    );
    db.execute("CREATE SEQUENCE s").unwrap();
    db.execute("CREATE TABLE e (k int DEFAULT nextval('s'))")
        .unwrap();
    db.execute("CREATE SCHEMA a").unwrap();
    db.execute("SET search_path = a").unwrap();
    assert_eq!(
        rows(
            &mut db,
            "SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef WHERE adrelid = 'public.e'::regclass"
        ),
        ["nextval('public.s'::regclass)"]
    );
    // the other database's indexes are as they were
    db.execute("SET spg.database = 'postgres'").unwrap();
    db.execute("SET search_path = public").unwrap();
    assert_eq!(
        rows(
            &mut db,
            "SELECT relname FROM pg_class WHERE relname IN ('ti', 'ti2') ORDER BY 1"
        ),
        ["ti", "ti2"]
    );
}
