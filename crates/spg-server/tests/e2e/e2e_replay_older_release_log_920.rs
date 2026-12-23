//! A log a release before 9.2.0 wrote, replayed by this one: its
//! statements run as they ran there, they are replayed once, and one this
//! release cannot run at all stops the start instead of being skipped.
//!
//! The fixture is the log the published 9.1.0 server left when killed
//! after these statements, before any checkpoint:
//!
//! ```text
//!   CREATE FUNCTION num_nulls(a int, b int) RETURNS int LANGUAGE sql AS 'SELECT 42'
//!   CREATE TABLE t (id int, v int)
//!   INSERT INTO t VALUES (1, num_nulls(1,'abc'))    9.1.0 ran the built-in: 0
//!   INSERT INTO t VALUES (2, num_nulls(1,2))        9.1.0 ran the built-in: 0
//!   INSERT INTO t VALUES (3, 10)
//!   CREATE TABLE u (a int PRIMARY KEY, b text)
//!   INSERT INTO u VALUES (1, 'x'), (2, 'y')
//!   UPDATE u SET b = 'z' WHERE a = 2
//! ```
//!
//! PostgreSQL 18.6, and this release, call the user's `num_nulls` for both
//! calls: the first fails to read 'abc' as an integer, the second gives 42.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::e2e_comments_920::copy_dir;
use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const T: &str = "SELECT string_agg(id || ':' || v, ',' ORDER BY id) FROM t";
const U: &str = "SELECT string_agg(a || b, ',' ORDER BY a) FROM u";

pub(crate) fn log_910() -> PathBuf {
    fixture("910-wal")
}

fn fixture(name: &str) -> PathBuf {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution")
        .join(name);
    let dir = unique_dir();
    copy_dir(&fixture, &dir);
    dir
}

#[test]
fn an_older_release_log_replays_to_what_it_committed() {
    let dir = log_910();
    let (mut child, mut s) = start(&dir);
    // what 9.1.0 answered before it was killed
    assert_eq!(one(&mut s, T), "1:0,2:0,3:10");
    assert_eq!(one(&mut s, U), "1x,2z");
    // replayed once: the start checkpointed, and the log no longer holds
    // the statements 9.1.0 wrote, for a later start to replay again
    let log = std::fs::read(dir.join("d.wal")).unwrap();
    assert!(
        !log.windows(9).any(|w| w == b"num_nulls"),
        "9.1.0's statements are still in the log"
    );
    assert!(dir.join("d.spgdb").exists());
    // what this release writes runs by its own rule, after a crash too
    ok(&mut s, "INSERT INTO t VALUES (4, num_nulls(1, 2))");
    err(&mut s, "INSERT INTO t VALUES (5, num_nulls(1, 'abc'))");
    ok(&mut s, "UPDATE u SET b = 'w' WHERE a = 1");
    assert_eq!(one(&mut s, T), "1:0,2:0,3:10,4:42");
    child.kill().unwrap();
    child.wait().unwrap();
    let (mut child, mut s) = start(&dir);
    assert_eq!(one(&mut s, T), "1:0,2:0,3:10,4:42");
    assert_eq!(one(&mut s, U), "1w,2z");
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A call of a built-in replays to what 9.1.0 committed, including where
/// this release, like PostgreSQL 18.6, answers otherwise. The fixture is
/// the log 9.1.0 left after:
///
/// ```text
///   CREATE TABLE o (id int, v bool)
///   INSERT INTO o VALUES (1, (date '2020-01-01', date '2020-02-01')
///       OVERLAPS (date '2020-01-15', date '2020-03-01'))           true
///   INSERT INTO o VALUES (2, (timestamp '2020-01-01', interval '1 day')
///       OVERLAPS (timestamp '2020-01-03', timestamp '2020-01-04'))  false
///   INSERT INTO o VALUES (3, true)
///   INSERT INTO o VALUES (4, (timestamp '2020-01-01', interval '10 days')
///       OVERLAPS (timestamp '2020-01-05', timestamp '2020-01-06'))  false (PG: true)
///   CREATE TABLE z (id int, v text)
///   INSERT INTO z VALUES (1, (date '2020-01-01' AT TIME ZONE 'UTC')::text)
///   INSERT INTO z VALUES (2, (timetz '10:00+02' AT TIME ZONE 'UTC')::text)
/// ```
#[test]
fn an_older_release_log_replays_built_ins_to_what_it_committed() {
    let dir = fixture("910-wal-builtins");
    let (mut child, mut s) = start(&dir);
    let all = |t: &str| format!("SELECT string_agg(id || ':' || v, ',' ORDER BY id) FROM {t}");
    assert_eq!(one(&mut s, &all("o")), "1:true,2:false,3:true,4:false");
    assert_eq!(
        one(&mut s, &all("z")),
        "1:2020-01-01 00:00:00,2:08:00:00+00"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// MySQL's regexp functions replay as 9.1.0 ran them, as PostgreSQL's:
/// three-argument regexp_replace replaces the first match, case counts,
/// `.` matches a newline, `m` does not make `^` see lines, and `$1` is
/// text. This release answers them as MySQL does. The fixture is the log
/// 9.1.0 left, in a MySQL session, after:
///
/// ```text
///   create table t (id int, c varchar(20), f int)
///   insert into t values (1,'banana',0),(2,'ABC',0),(3,'abc',0),(4,'a\nb',0)
///   update t set c = regexp_replace(c,'a','X')
///   update t set f = 1 where regexp_like(c,'B')
///   update t set f = f + 2 where regexp_like(c,'x','i')
///   update t set f = f + 4 where regexp_like(c,'X.b')
///   delete from t where regexp_like(c,'^b','m')
///   create table r (id int, v text, n int)
///   insert into r values (1, regexp_replace('abcABC','B','X'), regexp_instr('abcABC','B'))
///   insert into r values (2, regexp_replace('abcabc','b','X',3), regexp_instr('abcabc','b',3))
///   insert into r values (3, regexp_replace('abcabc','b','X','g'), regexp_instr('abcabc','b',1,2))
///   insert into r values (4, regexp_replace('abcabc','b','X',1,2), regexp_instr('abcabc','b',1,2,1))
///   insert into r values (5, regexp_replace('abcABC','B','X',1,0,'c'), regexp_instr('abcABC','b',1,1,0,'c'))
///   insert into r values (6, regexp_replace('abc','(b)','[$1]'), regexp_instr('aBc','b',1,1,0,'i'))
///   insert into r values (7, regexp_substr('abcABC','B'), 0)
///   insert into r values (8, regexp_substr('abcabc','b.',1,2), 0)
///   insert into r values (9, regexp_substr('abcABC','B.',1,1,'i'), 0)
///   insert into r values (10, regexp_replace('abc','(b)','[\\1]'), 0)
///   create table s (id int)
///   insert into s select id from t where regexp_like(c,'B')
///   insert into s select id + 10 from t where regexp_like(c,'X.b')
/// ```
///
/// The last two take the compiled filter a literal pattern gets.
#[test]
fn an_older_release_log_replays_mysql_regexp_calls_to_what_it_committed() {
    let dir = fixture("910-wal-mysql-regexp");
    let (mut child, mut s) = start(&dir);
    // what 9.1.0 answered before it was killed
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(id || ':' || replace(c, chr(10), '~') || ':' || f, ',' \
             ORDER BY id) FROM t"
        ),
        "2:ABC:1,3:Xbc:2,4:X~b:6"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(id || ':' || v || ':' || n, ',' ORDER BY id) FROM r"
        ),
        "1:abcAXC:5,2:abcaXc:5,3:aXcaXc:5,4:abcaXc:6,5:abcAXC:2,6:a[$1]c:2,\
         7:B:0,8:bc:0,9:bc:0,10:a[b]c:0"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(id::text, ',' ORDER BY id) FROM s"
        ),
        "2,14"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A MySQL CREATE TABLE … SELECT of regexp_substr and regexp_replace that
/// 9.1.0 logged replays to the `text` columns 9.1.0 made, and the row with
/// 12-character values 9.1.0 committed to them survives replay. The
/// fixture is the log 9.1.0 left, in a MySQL session, after:
///
/// ```text
///   create table m (id int, v varchar(9))
///   insert into m values (1, 'abc')
///   create table c as select id, regexp_substr(v,'b') a, regexp_replace(v,'b','X') r,
///       regexp_substr(cast(v as binary),'b') cb, regexp_replace(cast(v as binary),'b','X') cr from m
///   insert into c values (2, 'abcdefghijkl', 'abcdefghijkl', 'abcdefghijkl', 'abcdefghijkl')
/// ```
#[test]
fn an_older_release_log_replays_mysql_regexp_table_columns() {
    let dir = fixture("910-wal-mysql-regexp-ctas");
    let (child, _) = start(&dir);
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(
            one(
                s,
                "SELECT string_agg(column_name || ':' || data_type, ',' ORDER BY ordinal_position) \
                 FROM information_schema.columns WHERE table_name = 'c'"
            ),
            "id:integer,a:text,r:text,cb:text,cr:text"
        );
        assert_eq!(
            one(
                s,
                "SELECT string_agg(concat_ws(':', id, a, r, cb, cr), ',' ORDER BY id) FROM c"
            ),
            "1:b:aXc:b:aXc,2:abcdefghijkl:abcdefghijkl:abcdefghijkl:abcdefghijkl"
        );
        assert_eq!(one(s, "SELECT count(*) FROM spg_wal_quarantine"), "0");
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

/// 9.1.0 committed `7:1` from `'abc' REGEXP BINARY 'B'` in a MySQL INSERT
/// SELECT. The same log created a real DUAL table, copied its rows to
/// another table, and created a view over it.
#[test]
fn an_older_release_log_replays_mysql_binary_regexp_and_real_dual() {
    let dir = fixture("910-wal-binary-regexp-legacy");
    let (child, _) = start(&dir);
    let mut child = across_restarts(&dir, child, |s| {
        for table in ["dual", "saved", "legacy_view"] {
            let sql = format!("SELECT string_agg(x::text, ',' ORDER BY x) FROM {table}");
            assert_eq!(one(s, &sql), "9,11");
        }
        assert_eq!(
            one(s, "SELECT id || ':' || matched FROM regexp_legacy_applied"),
            "7:1"
        );
        assert_eq!(one(s, "SELECT count(*) FROM spg_wal_quarantine"), "0");
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A second 9.1.0 server wrote these INSERT SELECT results using BINARY on
/// a nullable column in RLIKE, on both sides of REGEXP, in NOT REGEXP, and
/// on the pattern of a case-sensitive regexp_like function call.
#[test]
fn an_older_release_log_replays_mysql_binary_regexp_variants() {
    let dir = fixture("910-wal-binary-regexp-independent");
    let (child, _) = start(&dir);
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(
            one(
                s,
                "SELECT string_agg(id || ':' || matched, ',' ORDER BY id) FROM regex_written"
            ),
            "1:1,2:0,3:0,4:1,5:1,6:0"
        );
        assert_eq!(one(s, "SELECT count(*) FROM spg_wal_quarantine"), "0");
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A start that `SPG_REPLAY_UPTO` stops short of the log's end holds the
/// rest back for a later start; the checkpoint after an older release's
/// statements, taken at the file's end, cut that rest away.
#[test]
fn a_pitr_capped_start_keeps_the_held_back_tail() {
    let dir = log_910();
    // where the record in front of `CREATE TABLE u` starts
    let upto = 0x185;
    assert_eq!(
        std::fs::read(dir.join("d.wal")).unwrap()[upto..upto + 4],
        [0x10, 0, 0, 0xc0]
    );
    let (child, addrs) = crate::common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .env("SPG_REPLAY_UPTO", upto.to_string())
        .with_pgwire()
        .spawn();
    let mut child = crate::common::ChildGuard(child);
    let mut s = crate::e2e_table_locks_920::connect(&addrs.pgwire.expect("pgwire"));
    assert_eq!(one(&mut s, T), "1:0,2:0,3:10");
    err(&mut s, U);
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    let (mut child, mut s) = start(&dir);
    assert_eq!(one(&mut s, T), "1:0,2:0,3:10");
    assert_eq!(one(&mut s, U), "1x,2z");
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A v3 auto-commit SQL record.
pub(crate) fn sql_record(sql: &str) -> Vec<u8> {
    let mut body = vec![0x01];
    body.extend_from_slice(sql.as_bytes());
    let mut rec = (u32::try_from(sql.len()).unwrap() | 0xC000_0000)
        .to_le_bytes()
        .to_vec();
    rec.extend_from_slice(&spg_crypto::crc32::crc32(&body).to_le_bytes());
    rec.extend_from_slice(&body);
    rec
}

/// A statement in an older release's log that fails here even as that
/// release ran it (made up: no release logs a statement that failed)
/// stops the start, names itself, and leaves the files as they were,
/// for the release that wrote them to open.
#[test]
fn an_older_release_statement_that_fails_here_stops_the_start() {
    let dir = log_910();
    let wal = dir.join("d.wal");
    let at = crate::common::wal_log_bytes(&wal).len();
    crate::common::append_to_wal(&wal, &sql_record("INSERT INTO no_such_table VALUES (1)"));
    let before = std::fs::read(&wal).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_spg-server"))
        .arg("127.0.0.1:0")
        .arg(dir.join("d.spgdb"))
        .arg("-")
        .arg(&wal)
        .env("SPG_PG_ADDR", "127.0.0.1:0")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("the server started on a log it cannot replay");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let mut stderr = String::new();
    std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut stderr).unwrap();
    assert!(!status.success(), "{stderr}");
    assert!(
        stderr.contains(&format!("WAL replay stopped at offset {at}"))
            && stderr.contains("INSERT INTO no_such_table VALUES (1)")
            && stderr.contains("before 9.2.0")
            && !stderr.contains("QUARANTINED"),
        "{stderr}"
    );
    assert_eq!(std::fs::read(&wal).unwrap(), before);
    assert!(!dir.join("d.spgdb").exists());
}

/// The 9.1.0 WAL records two no-op ALTER COLUMN SET statements, a
/// calculated interval epoch, and two accepted JSONB keys of equal value.
#[test]
fn an_older_log_keeps_the_column_type_epoch_and_jsonb_rows_it_committed() {
    use crate::common::ChildGuard;

    let dir = fixture("910-wal-pg-compatibility");
    let (child, mut s) = start(&dir);
    let _child = ChildGuard(child);
    assert_eq!(
        ok(&mut s, "SELECT v, pg_typeof(v) FROM alter_old ORDER BY v"),
        ["11|text", "words|text"]
    );
    assert_eq!(one(&mut s, "SELECT v FROM epoch_old"), "31104000.000000");
    assert_eq!(
        ok(&mut s, "SELECT v FROM jsonb_old ORDER BY id"),
        ["3", "3.0"]
    );

    ok(&mut s, "DELETE FROM alter_old WHERE v = 'words'");
    ok(
        &mut s,
        "ALTER TABLE alter_old ALTER COLUMN v SET DATA TYPE integer USING v::int + 1",
    );
    assert_eq!(
        one(&mut s, "SELECT v, pg_typeof(v) FROM alter_old"),
        "12|integer"
    );
    assert_eq!(
        one(&mut s, "SELECT extract(epoch FROM interval '1 year')"),
        "31557600.000000"
    );
    let error = err(&mut s, "INSERT INTO jsonb_old VALUES (3, '3.00')");
    assert!(error.starts_with("23505 "), "{error}");
}

/// Casts to a string or bit type of length 0, which builds before 9.2.0
/// read as the unbounded type, replay from the log and read back from a
/// view, a CHECK and a default after a checkpoint; a client's new one is
/// refused. The fixture is the log a develop build from before the refusal
/// left when killed after:
///
/// ```text
///   CREATE TABLE t (id int, v text)
///   INSERT INTO t VALUES (1, 'abc'::varchar(0))
///   INSERT INTO t VALUES (2, CAST('de' AS char(0)))
///   INSERT INTO t VALUES (3, (B'101'::bit varying(0))::text)
///   CREATE VIEW vz AS SELECT id, v::varchar(0) AS w FROM t
///   CREATE TABLE c (id int, a text CHECK (a <> ''::char(0)), b text DEFAULT 'q'::varchar(0))
///   INSERT INTO c (id, a) VALUES (1, 'x')
/// ```
#[test]
fn an_older_log_with_zero_length_casts_replays_and_reloads() {
    let dir = fixture("pre920-wal-zero-length-casts");
    let (child, mut s) = start(&dir);
    ok(&mut s, "INSERT INTO c (id, a) VALUES (2, 'y')");
    let error = err(&mut s, "SELECT 'a'::varchar(0)");
    assert!(
        error.starts_with("22023 length for type varchar must be at least 1"),
        "{error}"
    );
    let check = |s: &mut std::net::TcpStream| {
        assert_eq!(one(s, T), "1:abc,2:de,3:");
        let w = "SELECT string_agg(id || ':' || w, ',' ORDER BY id) FROM vz";
        assert_eq!(one(s, w), "1:abc,2:de,3:");
        let c = "SELECT string_agg(id || ':' || a || b, ',' ORDER BY id) FROM c";
        assert_eq!(one(s, c), "1:xq,2:yq");
        let error = err(s, "INSERT INTO c (id, a) VALUES (3, '')");
        assert!(error.starts_with("23514 "), "{error}");
    };
    let mut child = crate::e2e_drop_column_920::across_restarts(&dir, child, check);
    child.kill().unwrap();
    child.wait().unwrap();
}

/// With `pg_temp` leading the search path, 9.1.0 made what a CREATE named
/// bare in `public`, permanent; its log replays to those objects. This
/// release, as PostgreSQL 18.6, makes a client's relation temporary there
/// and refuses a function or domain. The fixture is the log 9.1.0 left
/// when killed after:
///
/// ```text
///   SET search_path = pg_temp, public
///   CREATE TABLE pt (a int)
///   INSERT INTO pt VALUES (1)
///   CREATE SEQUENCE ps
///   CREATE VIEW pv AS SELECT a + 10 AS b FROM pt
///   CREATE TABLE pas AS SELECT 2 AS a
///   CREATE FUNCTION pf() RETURNS int LANGUAGE sql AS 'SELECT 7'
///   CREATE DOMAIN pd AS int CHECK (VALUE > 0)
///   CREATE MATERIALIZED VIEW pm AS SELECT 3 AS a
/// ```
#[test]
fn an_older_release_log_with_pg_temp_first_replays_its_objects_in_public() {
    const PLACED: &str = "SELECT string_agg(relname || ':' || relpersistence::text || ':' || \
                          left(nspname, 7), ' ' ORDER BY relname) FROM pg_class c JOIN pg_namespace n \
                          ON n.oid = c.relnamespace WHERE relname IN ('pt', 'ps', 'pv', 'pas', \
                          'pm', 'pn')";
    const ALL: &str = "pas:p:public pm:p:public ps:p:public pt:p:public pv:p:public";
    let dir = fixture("910-wal-pg-temp-path");
    let (mut child, mut s) = start(&dir);
    assert_eq!(one(&mut s, PLACED), ALL);
    let read =
        "SELECT (SELECT b FROM pv) + pf() + 5::pd + (SELECT a FROM pas) + (SELECT a FROM pm)";
    assert_eq!(one(&mut s, read), "28");
    ok(&mut s, "SET search_path = pg_temp, public");
    ok(&mut s, "CREATE TABLE pn (a int)");
    let error = err(
        &mut s,
        "CREATE FUNCTION pg() RETURNS int LANGUAGE sql AS 'SELECT 1'",
    );
    assert_eq!(error, "0A000 temporary functions are not supported");
    assert_eq!(
        one(&mut s, PLACED),
        "pas:p:public pm:p:public pn:t:pg_temp ps:p:public pt:p:public pv:p:public"
    );
    // this release's own log replays the temporary table as temporary
    child.kill().unwrap();
    child.wait().unwrap();
    let (mut child, mut s) = start(&dir);
    assert_eq!(one(&mut s, PLACED), ALL);
    assert_eq!(one(&mut s, read), "28");
    child.kill().unwrap();
    child.wait().unwrap();
}
