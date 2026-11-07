//! 9.2.0 — an embedded database logs a table's changes by row, and a value
//! with no tag of its own outside a column (`inet`, `bool[]`, `xml`, a
//! multirange, a point, …) panicked there: the INSERT stopped the process.
//! The rows now come back from the log after a crash. Expected text is
//! PostgreSQL 18.6's.

#[path = "common/mod.rs"]
mod common;

use spg_embedded::Database;
use spg_storage::Value;

const CASES: [(&str, &str, &str); 15] = [
    ("inet", "'1.2.3.4'", "1.2.3.4/32"),
    ("bool[]", "'{t,f}'", "{t,f}"),
    ("int4multirange", "'{[2,3)}'", "{[2,3)}"),
    ("xml", "'<a/>'", "<a/>"),
    ("point", "'(1,2)'", "(1,2)"),
    ("macaddr", "'08:00:2b:01:02:03'", "08:00:2b:01:02:03"),
    ("bit(3)", "B'101'", "101"),
    ("float8[]", "'{1.5,NULL}'", "{1.5,NULL}"),
    ("cidr", "'2001:db8::/32'", "2001:db8::/32"),
    ("tid", "'(3,4)'", "(3,4)"),
    ("cid", "'7'", "7"),
    ("oidvector", "'23 25'", "23 25"),
    ("int2vector", "'1 2'", "1 2"),
    ("jsonpath", "'$.a'", "$.\"a\""),
    ("pg_snapshot", "'010:20:12,12,'", "10:20:12"),
];

fn text(db: &mut Database, sql: &str) -> String {
    match db.query(sql).unwrap()[0][0].clone() {
        Value::Text(s) => s.to_string(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_value_with_no_tag_of_its_own_comes_back_from_the_log() {
    for (ty, literal, shown) in CASES {
        let dir = std::env::temp_dir()
            .join("spg-tests")
            .join(format!("spg-redo-typed-{}", common::unique_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("d.spgdb");
        let read = "SELECT string_agg(v::text, ' ' ORDER BY k) FROM p";
        {
            let mut db = Database::open_path(&path).unwrap();
            for sql in [
                format!("CREATE TABLE p (k int, v {ty})"),
                format!("INSERT INTO p VALUES (1, {literal}), (2, NULL)"),
                format!("UPDATE p SET v = {literal} WHERE k = 2"),
            ] {
                db.execute(&sql).unwrap();
            }
            assert_eq!(text(&mut db, read), format!("{shown} {shown}"), "{ty}");
            // a crash: no snapshot on the way out
            std::mem::forget(db);
        }
        Database::force_unlock(&path).unwrap();
        let mut db = Database::open_path(&path).unwrap();
        assert_eq!(text(&mut db, read), format!("{shown} {shown}"), "{ty}");
    }
}
