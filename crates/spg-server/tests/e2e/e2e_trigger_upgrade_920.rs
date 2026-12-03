//! 9.2.0 — a trigger 9.1.0 made names its table without its database; it
//! still fires after the upgrade, for the writes in the log on top of the
//! image too. 9.1.0 fired it for the table of that name in every database,
//! and so it goes on, as a trigger of each table, which can be dropped.
//! The fixture is 9.1.0's own directory: tables `t` and `log` in `postgres`
//! and in `other`, a trigger made in `other` on its `t` that writes to
//! `log`, a row in each `t`, a checkpoint, and one more row in the `t` of
//! `postgres` in the log.

use crate::e2e_comments_920::copy_dir;
use crate::e2e_database_names_920::login;
use crate::e2e_drop_column_920::one;
use crate::e2e_table_locks_920::{ok, spawn, unique_dir};
use std::path::Path;

#[test]
fn a_trigger_an_older_release_made_still_fires() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/triggers/910-mixed");
    let dir = unique_dir();
    copy_dir(&fixture, &dir);
    let (mut child, addr) = spawn(&dir);
    let mut home = login(&addr, Some("postgres")).unwrap();
    // 9.1.0's image has the tables of a database but not its name
    ok(&mut home, "CREATE DATABASE other");
    let mut other = login(&addr, Some("other")).unwrap();
    let log = "SELECT string_agg(a::text, ',' ORDER BY a) FROM log";
    assert_eq!(one(&mut other, log), "1");
    assert_eq!(one(&mut home, log), "9,10");
    ok(&mut other, "INSERT INTO t VALUES (2)");
    ok(&mut home, "INSERT INTO t VALUES (11)");
    ok(&mut home, "DROP TRIGGER x ON t");
    ok(&mut home, "INSERT INTO t VALUES (12)");
    ok(&mut other, "INSERT INTO t VALUES (3)");
    assert_eq!(one(&mut home, log), "9,10,11");
    assert_eq!(one(&mut other, log), "1,2,3");
    child.kill().unwrap();
    child.wait().unwrap();
}
