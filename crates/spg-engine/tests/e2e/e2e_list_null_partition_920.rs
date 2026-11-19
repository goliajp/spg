//! 9.2.0 — a LIST partition takes `FOR VALUES IN (NULL)`, the rows whose
//! key is NULL, as on PostgreSQL 18.6 (SPG refused the bound, and routed
//! a NULL key nowhere); RETURNING names `tableoid::regclass` as
//! `tableoid`; and a hash partition's modulus written twice is 42710.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::{Engine, QueryResult};

#[test]
fn a_list_partition_takes_the_null_key() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE l (a int, b text) PARTITION BY LIST (a)",
        "CREATE TABLE l1 PARTITION OF l FOR VALUES IN (1, 2)",
        "CREATE TABLE ln PARTITION OF l FOR VALUES IN (NULL)",
        "INSERT INTO l VALUES (1, 'x'), (NULL, 'n')",
        "CREATE TABLE ld PARTITION OF l DEFAULT",
        "INSERT INTO l VALUES (5, 'd')",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    for (sql, want) in [
        (
            "SELECT tableoid::regclass, a, b FROM l ORDER BY b",
            "ld|5|d\nln||n\nl1|1|x",
        ),
        (
            "SELECT pg_get_expr(relpartbound, oid) FROM pg_class WHERE relname = 'ln'",
            "FOR VALUES IN (NULL)",
        ),
        ("SELECT b FROM l WHERE a IS NULL", "n"),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
    // the bound survives a snapshot
    let restored = spg_storage::Catalog::deserialize(&e.snapshot()).unwrap();
    let mut e2 = Engine::restore(restored);
    assert_eq!(run(&mut e2, "INSERT INTO l VALUES (NULL, 'm')"), "");
    assert_eq!(run(&mut e2, "SELECT b FROM ln ORDER BY b"), "m\nn");
    let names = match e
        .execute("UPDATE l SET b = 'y' WHERE a = 1 RETURNING tableoid::regclass, (b)::text")
    {
        Ok(QueryResult::Rows { columns, .. }) => {
            columns.into_iter().map(|c| c.name).collect::<Vec<_>>()
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(names, ["tableoid", "b"]);
    run(&mut e, "CREATE TABLE h (a int) PARTITION BY HASH (a)");
    assert!(
        run(
            &mut e,
            "CREATE TABLE h0 PARTITION OF h FOR VALUES WITH (MODULUS 2, REMAINDER 0, MODULUS 2)"
        )
        .starts_with("ERROR:  42710: modulus for hash partition provided more than once"),
    );
}
