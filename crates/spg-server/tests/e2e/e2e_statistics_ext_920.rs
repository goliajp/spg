//! 9.2.0 — an extended statistics object is a catalog object of its own:
//! it lives in a schema, has an oid and an owner, names its table and the
//! numbers of its columns, and `pg_get_statisticsobjdef` writes it, so
//! pg_dump keeps it.
//!
//! `pg_statistic_ext` had placeholder rows (oid, table and owner 0, no
//! column numbers) and `pg_get_statisticsobjdef` answered NULL, so a dump
//! left every object out. A name ignored its schema, a column that did not
//! exist was accepted, anyone could create one on any table, an object
//! outlived its table and its columns, and `ALTER STATISTICS` reported
//! success without doing anything. Expected values are PostgreSQL 18.6's
//! for the same statements.

use crate::e2e_collations_920::notices;
use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const LISTED: &str = "SELECT stxname, stxnamespace::regnamespace, stxrelid::regclass, stxkeys, \
     stxstattarget, stxkind, pg_get_statisticsobjdef(oid) FROM pg_statistic_ext ORDER BY 1";

#[test]
fn a_statistics_object_is_listed_and_written_as_postgresql_does() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE TABLE s.st (a int, b int, c int)",
        "CREATE STATISTICS s.sx (mcv, ndistinct) ON c, a FROM s.st",
        "CREATE STATISTICS s.sy (dependencies) ON a, b FROM s.st",
        "CREATE TABLE t (x int, y int, z int)",
        "CREATE STATISTICS ON y, x FROM t",
        "CREATE STATISTICS ON y, x FROM t",
        "ALTER STATISTICS s.sx SET STATISTICS 50",
    ] {
        ok(&mut s, sql);
    }
    let check = |s: &mut std::net::TcpStream| {
        assert_eq!(
            ok(s, LISTED),
            [
                "sx|s|s.st|1 3|50|{d,m}|CREATE STATISTICS s.sx (ndistinct, mcv) ON a, c FROM s.st",
                "sy|s|s.st|1 2|NULL|{f}|CREATE STATISTICS s.sy (dependencies) ON a, b FROM s.st",
                "t_y_x_stat|public|t|1 2|NULL|{d,f,m}|CREATE STATISTICS public.t_y_x_stat ON x, y FROM t",
                "t_y_x_stat1|public|t|1 2|NULL|{d,f,m}|CREATE STATISTICS public.t_y_x_stat1 ON x, y FROM t",
            ]
        );
        assert_eq!(
            one(
                s,
                "SELECT count(*) FROM pg_depend WHERE classid = 'pg_statistic_ext'::regclass"
            ),
            "12"
        );
    };
    let mut child = across_restarts(&dir, child, check);
    child.kill().unwrap();
    child.wait().unwrap();
}

/// An unnamed object goes in its table's schema; an owner and a target are
/// kept, a target above 10000 is lowered to it and -1 is the default.
#[test]
fn a_statistics_object_keeps_its_schema_owner_and_target() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE TABLE s.st (a int, b int, c int)",
        "CREATE STATISTICS ON a, b FROM s.st",
        "CREATE ROLE ru",
        "CREATE TABLE t (x int, y int, z int)",
        "CREATE STATISTICS so ON x, y FROM t",
        "ALTER STATISTICS so OWNER TO ru",
        "CREATE STATISTICS sm ON x, z FROM t",
        "ALTER STATISTICS sm SET STATISTICS 7",
        "ALTER STATISTICS sm SET STATISTICS -1",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        notices(&mut s, "ALTER STATISTICS so SET STATISTICS 20000"),
        [(
            "lowering statistics target to 10000".to_string(),
            String::new()
        )]
    );
    let check = |s: &mut std::net::TcpStream| {
        assert_eq!(
            ok(
                s,
                "SELECT stxname, stxnamespace::regnamespace, stxowner::regrole = 'ru'::regrole, \
                 stxstattarget FROM pg_statistic_ext ORDER BY 1"
            ),
            [
                "sm|public|f|NULL",
                "so|public|t|10000",
                "st_a_b_stat|s|f|NULL"
            ]
        );
    };
    let mut child = across_restarts(&dir, child, check);
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn statistics_objects_are_checked_altered_and_dropped() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE TABLE s.st (a int, b int, c int)",
        "CREATE STATISTICS s.sx (mcv, ndistinct) ON c, a FROM s.st",
        "CREATE STATISTICS s.sy (dependencies) ON a, b FROM s.st",
        "CREATE TABLE t (x int, y int, z int)",
        "CREATE STATISTICS ON y, x FROM t",
        "CREATE STATISTICS ON y, x FROM t",
        "CREATE VIEW v AS SELECT 1 AS a, 2 AS b",
        "CREATE TABLE n9 (a1 int, a2 int, a3 int, a4 int, a5 int, a6 int, a7 int, a8 int, a9 int)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "CREATE STATISTICS sa ON nosuch, x FROM t",
            "42703 column \"nosuch\" does not exist",
        ),
        (
            "CREATE STATISTICS sa ON x, x FROM t",
            "42701 duplicate column name in statistics definition",
        ),
        (
            "CREATE STATISTICS sa ON x FROM t",
            "42P17 extended statistics require at least 2 columns",
        ),
        (
            "CREATE STATISTICS sa (bogus) ON x, y FROM t",
            "42601 unrecognized statistics kind \"bogus\"",
        ),
        (
            "CREATE STATISTICS s.sx ON a, b FROM s.st",
            "42710 statistics object \"sx\" already exists",
        ),
        (
            "CREATE STATISTICS sv ON a, b FROM v",
            "42809 cannot define statistics for relation \"v\"",
        ),
        (
            "CREATE STATISTICS s9 ON a1, a2, a3, a4, a5, a6, a7, a8, a9 FROM n9",
            "54011 cannot have more than 8 columns in statistics",
        ),
        (
            "CREATE STATISTICS nosch.q ON x, y FROM t",
            "3F000 schema \"nosch\" does not exist",
        ),
        (
            "DROP STATISTICS nosuch",
            "42704 statistics object \"nosuch\" does not exist",
        ),
        (
            "ALTER STATISTICS t_y_x_stat RENAME TO t_y_x_stat1",
            "42710 statistics object \"t_y_x_stat1\" already exists in schema \"public\"",
        ),
        (
            "ALTER STATISTICS IF EXISTS t_y_x_stat RENAME TO x",
            "42601 syntax error at or near \"RENAME\"",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    assert_eq!(
        notices(
            &mut s,
            "CREATE STATISTICS IF NOT EXISTS s.sx ON a, b FROM s.st"
        ),
        [(
            "statistics object \"sx\" already exists, skipping".to_string(),
            String::new()
        )]
    );
    assert_eq!(
        notices(&mut s, "DROP STATISTICS IF EXISTS nosuch"),
        [(
            "statistics object \"nosuch\" does not exist, skipping".to_string(),
            String::new()
        )]
    );
    for sql in [
        "ALTER STATISTICS t_y_x_stat RENAME TO ty",
        "ALTER STATISTICS ty SET SCHEMA s",
        "ALTER TABLE t RENAME COLUMN y TO yy",
        "ALTER TABLE t RENAME TO t2",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err(&mut s, "ALTER STATISTICS s.ty SET STATISTICS -2"),
        "22023 statistics target -2 is too low"
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT stxname, stxnamespace::regnamespace, pg_get_statisticsobjdef(oid) FROM pg_statistic_ext ORDER BY 1"
        ),
        [
            "sx|s|CREATE STATISTICS s.sx (ndistinct, mcv) ON a, c FROM s.st",
            "sy|s|CREATE STATISTICS s.sy (dependencies) ON a, b FROM s.st",
            "t_y_x_stat1|public|CREATE STATISTICS public.t_y_x_stat1 ON x, yy FROM t2",
            "ty|s|CREATE STATISTICS s.ty ON x, yy FROM t2",
        ]
    );
    let names = "SELECT stxname FROM pg_statistic_ext ORDER BY 1";
    ok(&mut s, "ALTER TABLE s.st DROP COLUMN c");
    assert_eq!(ok(&mut s, names), ["sy", "t_y_x_stat1", "ty"]);
    assert_eq!(
        err(&mut s, "DROP SCHEMA s"),
        "2BP01 cannot drop schema s because other objects depend on it"
    );
    ok(&mut s, "DROP TABLE t2");
    assert_eq!(ok(&mut s, names), ["sy"]);
    for sql in [
        "CREATE TABLE w (a int, b int)",
        "CREATE STATISTICS s.sw ON a, b FROM w",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        notices(&mut s, "DROP SCHEMA s CASCADE"),
        [(
            "drop cascades to 2 other objects".to_string(),
            "drop cascades to table s.st\ndrop cascades to statistics object s.sw".to_string()
        )]
    );
    assert_eq!(ok(&mut s, names), Vec::<String>::new());
    child.kill().unwrap();
    child.wait().unwrap();
}

/// Only the table's owner creates one, and only the object's owner alters
/// or drops it.
#[test]
fn a_statistics_object_answers_to_its_owner() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (x int, y int)",
        "CREATE STATISTICS so ON x, y FROM t",
        "CREATE ROLE ru",
        "CREATE ROLE rv",
        "GRANT ALL ON SCHEMA public TO ru",
        "GRANT ALL ON t TO ru",
        "SET ROLE ru",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err(&mut s, "CREATE STATISTICS sr ON x, y FROM t"),
        "42501 must be owner of table t"
    );
    for sql in [
        "DROP STATISTICS so",
        "ALTER STATISTICS so SET STATISTICS 5",
        "ALTER STATISTICS so RENAME TO so2",
        "ALTER STATISTICS so OWNER TO ru",
    ] {
        assert_eq!(
            err(&mut s, sql),
            "42501 must be owner of statistics object so",
            "{sql}"
        );
    }
    for sql in [
        "RESET ROLE",
        "ALTER STATISTICS so OWNER TO ru",
        "SET ROLE ru",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT stxowner::regrole FROM pg_statistic_ext WHERE stxname = 'so'"
        ),
        "ru"
    );
    for sql in [
        "ALTER STATISTICS so SET STATISTICS 5",
        "ALTER STATISTICS so RENAME TO so2",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err(&mut s, "ALTER STATISTICS so2 OWNER TO rv"),
        "42501 must be able to SET ROLE \"rv\""
    );
    ok(&mut s, "DROP STATISTICS so2");
    ok(&mut s, "RESET ROLE");
    assert_eq!(one(&mut s, "SELECT count(*) FROM pg_statistic_ext"), "0");
    child.kill().unwrap();
    child.wait().unwrap();
}
