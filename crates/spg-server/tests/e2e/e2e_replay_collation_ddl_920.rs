//! A log 9.1.0 wrote replays to what 9.1.0 kept: it answered `ALTER
//! SCHEMA … RENAME` and `CREATE COLLATION` and changed nothing, so the
//! schema keeps its name, no collation is made and what was written after
//! them names the schema as it was. The fixture is the log the published
//! 9.1.0 server left when killed after these statements, before any
//! checkpoint:
//!
//! ```text
//!   CREATE SCHEMA "en_US"
//!   CREATE TABLE "en_US".t (x int)
//!   CREATE TABLE ck2 (x text CHECK (x COLLATE "en_US.utf8" > 'B'))
//!   CREATE VIEW v2 AS SELECT 'a' COLLATE "en_US.utf8" AS a
//!   CREATE SCHEMA s
//!   CREATE COLLATION s.c (provider = icu, locale = 'und')
//!   SET search_path = s, public
//!   CREATE TABLE public.ck3 (x text CHECK (x COLLATE c > 'B'))
//!   SET search_path = public
//!   ALTER SCHEMA "en_US" RENAME TO x
//!   INSERT INTO "en_US".t VALUES (1)
//!   INSERT INTO ck2 VALUES ('C')
//!   INSERT INTO ck3 VALUES ('a')
//! ```
//!
//! 9.1.0 then answered: schemas `en_US` and `s`, `"en_US".t` holding 1,
//! `ck2` holding `C`, `ck3` holding `a`, and no collation named `c`.

use std::path::Path;

use crate::common::ChildGuard;
use crate::e2e_comments_920::copy_dir;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_9_1_0_schema_rename_and_collation_replay_as_it_kept_them() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/910-wal-schema-rename");
    let dir = unique_dir();
    copy_dir(&fixture, &dir);
    let (child, mut s) = start(&dir);
    let _child = ChildGuard(child);
    assert_eq!(
        ok(
            &mut s,
            "SELECT nspname FROM pg_namespace WHERE nspname IN ('s', 'en_US', 'x') ORDER BY 1"
        ),
        ["en_US", "s"]
    );
    assert_eq!(one(&mut s, "SELECT x FROM \"en_US\".t"), "1");
    assert_eq!(one(&mut s, "SELECT a FROM v2"), "a");
    assert_eq!(one(&mut s, "SELECT x FROM ck2"), "C");
    assert_eq!(one(&mut s, "SELECT x FROM ck3"), "a");
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FROM pg_collation WHERE collname = 'c'"
        ),
        "0"
    );
    ok(&mut s, "INSERT INTO ck2 VALUES ('C')");
    ok(&mut s, "INSERT INTO ck3 VALUES ('a')");
}
