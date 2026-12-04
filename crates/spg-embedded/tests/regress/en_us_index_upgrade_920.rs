//! 9.2.0 — text indexes spg-embedded 9.1.0 built under `COLLATE "en_US"`
//! answer in this release's order.
//!
//! 9.2.0 changed the en_US sort key for strings where symbols run into a
//! letter (`'!$c' < '$!C'` is now false, as in PostgreSQL 18.6), and a
//! locale-collated B-tree stores those sort keys, also in a checkpoint
//! image. The fixtures (`xtests/upgrade-fixtures/en-us-symbols/embedded-910-*`)
//! were written by spg-embedded 9.1.0, which then exited without its Drop:
//!
//! ```text
//!   CREATE TABLE coll (id int, v text COLLATE "en_US");  CREATE INDEX coll_v ON coll (v)
//!   CREATE TABLE u (v text COLLATE "en_US");             CREATE UNIQUE INDEX u_v ON u (v)
//! ```
//!
//! `checkpoint` checkpointed after every row, `wal` never did, `mixed`
//! did before the last four `coll` rows and two `u` rows. Expected values
//! are PostgreSQL 18.6's for the same statements.

use spg_embedded::Database;
use spg_storage::Value;
use std::path::{Path, PathBuf};

const RANGE: &str = "SELECT v FROM coll WHERE v > '!$<C{' ORDER BY v";
const U_RANGE: &str = "SELECT v FROM u WHERE v > '!$<C{' ORDER BY v";
const EQ: &str = "SELECT v FROM coll WHERE v = '$!c'";

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// A copy of what 9.1.0 left, as the database file to open.
fn db_910_left(case: &str) -> PathBuf {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/en-us-symbols")
        .join(format!("embedded-910-{case}"));
    let dir = std::env::temp_dir().join("spg-tests").join(format!(
        "spg-en-us-upgrade-{case}-{}",
        crate::common::unique_nanos()
    ));
    copy_dir(&fixture, &dir);
    dir.join("d.spgdb")
}

fn rows(db: &mut Database, sql: &str) -> String {
    db.query(sql)
        .unwrap()
        .iter()
        .map(|r| match &r[0] {
            Value::Text(s) => s.to_string(),
            other => panic!("{sql}: {other:?}"),
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// `planned`: the index is what answers, not a sort over a scan. After
/// replaying a 9.1.0 WAL the collated indexes are not keyed until the
/// next checkpoint is opened, and the planner scans instead.
fn check_order(db: &mut Database, case: &str, u_want: &str, planned: bool) {
    if planned {
        for (sql, index) in [(EQ, "coll_v"), (RANGE, "coll_v"), (U_RANGE, "u_v")] {
            let plan = db.explain(sql).unwrap().join(",");
            assert!(
                plan.contains(&format!(" using {index} on ")),
                "{case}: {plan}"
            );
        }
    }
    assert_eq!(rows(db, EQ), "$!c", "{case}");
    assert_eq!(
        rows(db, RANGE),
        "$!C,!$c,$c,!$C,-$C,$C,€!c,!€C,12A,1!2a,1É,1!é",
        "{case}"
    );
    assert_eq!(
        rows(
            db,
            "SELECT v FROM coll WHERE v BETWEEN '$!c' AND '$C' ORDER BY v"
        ),
        "$!c,$!c©],$-c,!$<C{,$!C,!$c,$c,!$C,-$C,$C",
        "{case}"
    );
    assert_eq!(rows(db, U_RANGE), u_want, "{case}");
}

#[test]
fn en_us_indexes_embedded_910_built_answer_in_the_new_order() {
    let after = "$!C,!$c,$c,!$C,-$C,$C,12A,1!2a";
    for case in ["checkpoint", "wal", "mixed"] {
        let path = db_910_left(case);
        {
            let mut db = Database::open_path(&path).unwrap();
            check_order(
                &mut db,
                case,
                "$c,!$C,-$C,$C,12A,1!2a",
                case == "checkpoint",
            );
            // the unique index still knows every stored value, and only those
            for dup in ["!$C", "$!c", "$!c©]"] {
                let e = db
                    .execute(&format!("INSERT INTO u VALUES ('{dup}')"))
                    .unwrap_err();
                assert!(
                    format!("{e:?}").contains("duplicate key value violates unique constraint"),
                    "{case}: {dup}: {e:?}"
                );
            }
            db.execute("INSERT INTO u VALUES ('!$c'), ('$!C')").unwrap();
            check_order(&mut db, case, after, case == "checkpoint");
            db.checkpoint().unwrap();
        }
        // and the image this release writes reads back the same
        let mut db = Database::open_path(&path).unwrap();
        check_order(&mut db, case, after, true);
    }
}
