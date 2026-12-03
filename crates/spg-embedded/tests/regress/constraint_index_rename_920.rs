//! 9.2.0 — renaming the index behind a primary key or a unique constraint
//! renames the constraint with it, and renaming the constraint renames its
//! index, as PostgreSQL 18.6 does: `ALTER INDEX pr_pkey RENAME TO pk2`
//! leaves `pk2` in pg_class and in pg_constraint. SPG accepted the rename
//! and changed nothing either showed (9.1.0 the same), and a constraint
//! known by its generated name (`pr_u_key`) could not be renamed at all.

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
fn a_key_and_its_index_are_renamed_together() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE DATABASE x1").unwrap();
    for database in ["postgres", "x1"] {
        db.execute(&format!("SET spg.database = '{database}'"))
            .unwrap();
        db.execute("CREATE TABLE pr (k int PRIMARY KEY, u int UNIQUE, t text)")
            .unwrap();
        db.execute("ALTER INDEX pr_pkey RENAME TO pk2").unwrap();
        db.execute("ALTER TABLE pr RENAME CONSTRAINT pr_u_key TO uq2")
            .unwrap();
        assert_eq!(
            rows(
                &mut db,
                "SELECT conname, conindid::regclass::text FROM pg_constraint \
                 WHERE conrelid = 'pr'::regclass AND contype IN ('p', 'u') ORDER BY 1"
            ),
            ["pk2|pk2", "uq2|uq2"],
            "{database}"
        );
        assert_eq!(
            rows(
                &mut db,
                "SELECT relname FROM pg_class WHERE relname IN ('pr_pkey', 'pk2', 'pr_u_key', 'uq2') ORDER BY 1"
            ),
            ["pk2", "uq2"],
            "{database}"
        );
        assert!(
            db.execute("ALTER INDEX pk2 RENAME TO uq2").is_err(),
            "{database}"
        );
    }
}
