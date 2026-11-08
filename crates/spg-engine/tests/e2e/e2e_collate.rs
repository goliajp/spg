//! v7.17.0 Phase 2.5 — `COLLATE "case_insensitive"` (and MySQL
//! `_ci` collations) on TEXT columns. Pre-2.5 SPG parsed the
//! clause and dropped the name, so `WHERE name = 'foo'` never
//! matched stored `'Foo'` — a Tier-S silent failure. This pins
//! the new case-aware equality + the catalog round-trip.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn rows(r: QueryResult) -> Vec<Vec<Value<'static>>> {
    match r {
        QueryResult::Rows { rows, .. } => rows.into_iter().map(|r| r.values).collect(),
        _ => panic!("expected rows"),
    }
}

#[test]
fn case_insensitive_equality_matches_mixed_case() {
    let mut e = Engine::new();
    e.execute(r#"CREATE TABLE t (id INT NOT NULL, name TEXT COLLATE "case_insensitive" NOT NULL)"#)
        .unwrap();
    e.execute("INSERT INTO t (id, name) VALUES (1, 'Alice'), (2, 'bob'), (3, 'CAROL')")
        .unwrap();
    let r = rows(e.execute("SELECT id FROM t WHERE name = 'alice'").unwrap());
    assert_eq!(r.len(), 1, "case_insensitive eq should match 'Alice'");
    assert_eq!(r[0][0], Value::Int(1));

    // Reverse: literal in mixed case, stored lowercase.
    let r = rows(e.execute("SELECT id FROM t WHERE name = 'BOB'").unwrap());
    assert_eq!(r.len(), 1);
    assert_eq!(r[0][0], Value::Int(2));

    // != is also collation-aware: 'alice' should NOT exclude the
    // 'Alice' row (it does collate-equal to 'alice').
    let r = rows(e.execute("SELECT id FROM t WHERE name != 'alice'").unwrap());
    let ids: Vec<i32> = r
        .iter()
        .map(|row| match row[0] {
            Value::Int(n) => n,
            _ => unreachable!(),
        })
        .collect();
    assert!(
        !ids.contains(&1),
        "row 1 (Alice) should be excluded by != 'alice'"
    );
    assert!(ids.contains(&2) && ids.contains(&3));
}

#[test]
fn binary_collation_still_byte_strict_by_default() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE t (id INT NOT NULL, name TEXT NOT NULL)")
        .unwrap();
    e.execute("INSERT INTO t (id, name) VALUES (1, 'Alice'), (2, 'alice')")
        .unwrap();
    let r = rows(e.execute("SELECT id FROM t WHERE name = 'alice'").unwrap());
    assert_eq!(
        r.len(),
        1,
        "default binary collation only matches exact case"
    );
    assert_eq!(r[0][0], Value::Int(2));
}

#[test]
fn mysql_ci_collation_classification() {
    // mysqldump emits `COLLATE utf8mb4_unicode_ci` (and friends).
    // The parser normalises to CaseInsensitive on the `_ci`
    // suffix.
    let mut e = Engine::new();
    e.execute("CREATE TABLE t (id INT NOT NULL, name TEXT COLLATE utf8mb4_unicode_ci NOT NULL)")
        .unwrap();
    e.execute("INSERT INTO t (id, name) VALUES (1, 'Foo')")
        .unwrap();
    let r = rows(e.execute("SELECT id FROM t WHERE name = 'foo'").unwrap());
    assert_eq!(r.len(), 1, "MySQL `_ci` should fold case");
}

#[test]
fn unknown_collation_falls_back_to_binary() {
    // `pg_catalog.default` and `C` are the standard PG byte-wise
    // collations. mysqldump may also emit `*_bin` or `*_cs`. All
    // resolve to Binary, preserving the pre-2.5 byte compare.
    let mut e = Engine::new();
    e.execute(r#"CREATE TABLE t (id INT NOT NULL, name TEXT COLLATE "C" NOT NULL)"#)
        .unwrap();
    e.execute("INSERT INTO t (id, name) VALUES (1, 'Alice')")
        .unwrap();
    let r = rows(e.execute("SELECT id FROM t WHERE name = 'alice'").unwrap());
    assert!(
        r.is_empty(),
        "COLLATE 'C' is binary; mixed case shouldn't match"
    );
}

#[test]
fn case_insensitive_persists_through_catalog_roundtrip() {
    // Verify the catalog appendix carries the collation across a
    // serialize → deserialize cycle.
    let mut e = Engine::new();
    e.execute(r#"CREATE TABLE t (id INT NOT NULL, name TEXT COLLATE "case_insensitive" NOT NULL)"#)
        .unwrap();
    e.execute("INSERT INTO t (id, name) VALUES (1, 'Bar')")
        .unwrap();
    let snapshot = e.catalog().serialize();
    let reloaded = spg_storage::Catalog::deserialize(&snapshot).expect("roundtrip");
    let mut e2 = Engine::restore(reloaded);
    let r = rows(e2.execute("SELECT id FROM t WHERE name = 'BAR'").unwrap());
    assert_eq!(r.len(), 1, "collation should survive snapshot");
}

#[test]
fn collation_field_on_column_schema() {
    let mut e = Engine::new();
    e.execute(r#"CREATE TABLE t (id INT NOT NULL, name TEXT COLLATE "case_insensitive" NOT NULL)"#)
        .unwrap();
    let table = e.catalog().get("t").expect("table");
    let col = table
        .schema()
        .columns
        .iter()
        .find(|c| c.name == "name")
        .expect("column");
    assert_eq!(col.collation, spg_storage::Collation::CaseInsensitive);
}

/// glibc's `en_US.utf8` ignores symbols (`+ < = > ^ | ~`) at the first
/// three levels as it does punctuation, and orders both at a fourth by
/// position and code point; SPG gave `+` a primary weight, so 'a+10'
/// sorted before 'a-1' and the Etc/GMT zones out of PostgreSQL's order.
/// Currency signs keep a primary weight. Expected values are PostgreSQL
/// 18.6's.
#[test]
fn a_symbol_collates_the_way_glibc_does() {
    let mut e = Engine::new();
    e.set_database_collation("en_US.UTF-8").unwrap();
    let text = |e: &mut Engine, sql: &str| -> String {
        rows(e.execute(sql).unwrap())
            .iter()
            .map(|r| spg_engine::eval::value_to_text(&r[0]))
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert_eq!(text(&mut e, "SELECT ('a+10' < 'a-1')::text"), "false");
    e.execute("CREATE TABLE z (n text)").unwrap();
    e.execute(
        "INSERT INTO z VALUES ('Etc/GMT'), ('Etc/GMT+1'), ('Etc/GMT+10'), ('Etc/GMT+2'), \
         ('Etc/GMT-1'), ('Etc/GMT-10'), ('Etc/GMT-14'), ('Etc/GMT0'), ('Etc/Greenwich'), \
         ('Etc/GMT+12'), ('a+b'), ('ab'), ('a$b'), ('$5'), ('5'), ('+ab'), ('a b'), ('a-b')",
    )
    .unwrap();
    assert_eq!(
        text(&mut e, "SELECT n FROM z ORDER BY n"),
        "$5 5 a$b +ab a b a+b a-b ab Etc/GMT Etc/GMT0 Etc/GMT+1 Etc/GMT-1 Etc/GMT+10 \
         Etc/GMT-10 Etc/GMT+12 Etc/GMT-14 Etc/GMT+2 Etc/Greenwich"
    );
}

/// A position left standing under `*` sorts by the output column there, so
/// a `name` column keeps its `C` order: `SELECT * … ORDER BY 1` sorted by
/// the database's locale and put pgcrypto before pg_trgm. Expected values
/// are PostgreSQL 18.6's.
#[test]
fn a_position_under_a_wildcard_sorts_a_name_column_as_c() {
    let mut e = Engine::new();
    e.set_database_collation("en_US.UTF-8").unwrap();
    for t in ["\"pg_b\"", "\"pgc\"", "\"Pgd\"", "\"pg_a\""] {
        e.execute(&format!("CREATE TABLE {t} (a int)")).unwrap();
    }
    let first = |e: &mut Engine, sql: &str| -> String {
        rows(e.execute(sql).unwrap())
            .iter()
            .map(|r| spg_engine::eval::value_to_text(&r[0]))
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert_eq!(
        first(
            &mut e,
            "SELECT * FROM pg_available_extensions() WHERE name IN ('pg_trgm', 'pgcrypto') \
             ORDER BY 1"
        ),
        "pg_trgm pgcrypto"
    );
    assert_eq!(
        first(
            &mut e,
            "SELECT * FROM (SELECT relname FROM pg_class \
             WHERE relname IN ('pg_b', 'pgc', 'Pgd', 'pg_a')) s ORDER BY 1"
        ),
        "Pgd pg_a pg_b pgc"
    );
}
