//! Later arms of a set operation, LATERAL bodies and joined derived tables
//! in a log 9.1.0 wrote replay to what 9.1.0 itself reads when it is started
//! again on that log. It ran an arm after the first and a LATERAL body as
//! written: a partitioned or inherited table gave its own rows only, a view
//! was no relation, and a body it could not run ahead of its rows had text
//! columns. This release, like PostgreSQL 18.6, reads a view as its body and
//! a partitioned table as its partitions.
//!
//! Each fixture is the log the published 9.1.0 server left when killed before
//! any checkpoint. Table `z` holds a row per statement and row it gave, the
//! statement named in `how`.

mod arms;
mod counts;
mod handled;
mod nested;

use std::path::Path;

use crate::e2e_comments_920::copy_dir;
use crate::e2e_drop_column_920::{err, start};
use crate::e2e_table_locks_920::{ok, q, unique_dir};

/// Each query's rows, or its error, after the replay and after a restart.
fn replays_to(fixture: &str, reads: &[(&str, &str)]) {
    let from = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution")
        .join(fixture);
    let dir = unique_dir();
    copy_dir(&from, &dir);
    for round in ["replayed", "restarted"] {
        let (mut child, mut s) = start(&dir);
        for (sql, want) in reads {
            let got = q(&mut s, sql).map_or_else(|e| e, |rows| rows.join("\n"));
            assert_eq!(got.replace('|', ","), want.trim(), "{round}: {sql}");
        }
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

/// `(SELECT e.n + 1 AS j)` over no left row: 9.1.0 made `j` a text column.
#[test]
fn lateral_text_column_log_910_left_reads_as_910_replayed_it() {
    replays_to(
        "910-wal-lateral-text-column",
        &[
            (
                r#"SELECT column_name, data_type FROM information_schema.columns WHERE table_name = 'k3' ORDER BY ordinal_position"#,
                r#"
x,text
j,text
"#,
            ),
            (
                r#"SELECT * FROM k3"#,
                r#"
later,abc
"#,
            ),
        ],
    );
}

/// `d.*` over a LATERAL `(SELECT * FROM w)`, `w` a view.
#[test]
fn lateral_star_log_910_left_reads_as_910_replayed_it() {
    replays_to(
        "910-wal-lateral-star",
        &[
            (
                r#"SELECT column_name, data_type FROM information_schema.columns WHERE table_name = 'c4' ORDER BY ordinal_position"#,
                r#"
x,text
col0,text
"#,
            ),
            (
                r#"SELECT * FROM c4"#,
                r#"
k,v
"#,
            ),
        ],
    );
}

/// Joined derived tables that read nothing to their left.
#[test]
fn once_log_910_left_reads_as_910_replayed_it() {
    replays_to(
        "910-wal-later-arms-once",
        &[
            (
                r#"SELECT how, x, a FROM z ORDER BY how COLLATE "C", x COLLATE "C", a"#,
                r#"
O1 series union,a,1
O1 series union,a,2
O1 series union,b,1
O1 series union,b,2
O2 plain union,a,1
O2 plain union,a,2
O2 plain union,a,7
O2 plain union,b,1
O2 plain union,b,2
O2 plain union,b,7
O3 parent,a,1
O3 parent,a,2
O3 parent,b,1
O3 parent,b,2
O4 parent union,a,0
O4 parent union,b,0
O5 lateral,a,1
O5 lateral,a,2
O5 lateral,b,1
O5 lateral,b,2
O6 distinct on,a,1
O6 distinct on,a,2
O6 distinct on,a,3
O6 distinct on,a,4
O6 distinct on,b,1
O6 distinct on,b,2
O6 distinct on,b,3
O6 distinct on,b,4
O7 from first,a,1
O7 from first,a,2
O7 from first,a,7
O7 from first,b,1
O7 from first,b,2
O7 from first,b,7
"#,
            ),
            (
                r#"SELECT table_name, column_name, data_type FROM information_schema.columns WHERE table_name IN ('c','c2') ORDER BY 1, ordinal_position"#,
                r#"
c,y,text
c,n,text
c2,y,text
c2,z,text
"#,
            ),
            (
                r#"SELECT * FROM c"#,
                r#"
later,abc
"#,
            ),
        ],
    );
}

/// Bodies that read the left row by a bare name, a row count or `e.*`.
#[test]
fn correlation_log_910_left_reads_as_910_replayed_it() {
    replays_to(
        "910-wal-later-arms-correlation",
        &[
            (
                r#"SELECT how, x, a FROM z ORDER BY how COLLATE "C", x COLLATE "C", a"#,
                r#"
R5 limit subquery,a,1
R5 limit subquery,a,2
R5 limit subquery,b,1
R5 limit subquery,b,2
"#,
            ),
            (
                r#"SELECT table_name, column_name, data_type FROM information_schema.columns WHERE table_name IN ('s1','s2','s3','s4') ORDER BY 1, ordinal_position"#,
                r#"
s1,y,text
s1,z,text
s2,x,text
s2,n,integer
s2,m,integer
s3,q,text
s3,col0,text
"#,
            ),
        ],
    );
}

#[test]
fn mysql_log_910_left_reads_as_910_replayed_it() {
    replays_to(
        "910-wal-later-arms-mysql",
        &[
            (r#"SELECT * FROM z ORDER BY 1, 2, 3"#, ""),
            (
                r#"SELECT table_name, column_name, data_type FROM information_schema.columns WHERE table_name IN ('y1','y2','y3') ORDER BY 1, ordinal_position"#,
                r#"
y1,x,character varying
y1,j,text
y2,x,character varying
y2,k,integer
y3,x,character varying
y3,n,text
"#,
            ),
            (
                r#"SELECT * FROM y1"#,
                r#"
later,abc
"#,
            ),
            (
                r#"SELECT * FROM y2 ORDER BY 1, 2"#,
                r#"
a,10
a,11
b,20
"#,
            ),
        ],
    );
}

/// The statements of the text-column log, run by this release: `j` has its type.
#[test]
fn this_release_types_a_lateral_column_from_its_left_table() {
    let (mut child, mut s) = start(&unique_dir());
    ok(&mut s, "CREATE TABLE e (x text, n int)");
    ok(
        &mut s,
        "CREATE TABLE k3 AS SELECT e.x, d.j FROM e, LATERAL (SELECT e.n + 1 AS j) d",
    );
    let columns = "SELECT column_name, data_type FROM information_schema.columns \
                   WHERE table_name = 'k3' ORDER BY ordinal_position";
    assert_eq!(ok(&mut s, columns), ["x|text", "j|integer"]);
    let refused = err(&mut s, "INSERT INTO k3 VALUES ('later', 'abc')");
    assert!(refused.starts_with("22P02"), "{refused}");
    child.kill().unwrap();
    child.wait().unwrap();
}

/// The statements of the star log, run by this release: `w` is read as its body.
#[test]
fn this_release_refuses_a_lateral_star_that_repeats_a_column() {
    let (mut child, mut s) = start(&unique_dir());
    ok(&mut s, "CREATE TABLE t (x text, n int)");
    ok(&mut s, "CREATE VIEW w AS SELECT x, n FROM t WHERE n = 2");
    ok(&mut s, "CREATE TABLE e (x text, n int)");
    let c4 = "CREATE TABLE c4 AS SELECT e.x, d.* \
              FROM e LEFT JOIN LATERAL (SELECT * FROM w) d ON true";
    assert_eq!(
        err(&mut s, c4),
        r#"42701 column "x" specified more than once"#
    );
    let missing = err(&mut s, "SELECT * FROM c4");
    assert!(missing.starts_with("42P01"), "{missing}");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn this_release_runs_a_joined_derived_table_reading_nothing_left_once() {
    let (mut child, mut s) = start(&unique_dir());
    ok(&mut s, "CREATE TABLE t (k int)");
    ok(&mut s, "INSERT INTO t VALUES (1), (2)");
    let runs = "SELECT count(DISTINCT x.r) FROM t, (SELECT random() r) x";
    assert_eq!(ok(&mut s, runs), ["1"]);
    child.kill().unwrap();
    child.wait().unwrap();
}
