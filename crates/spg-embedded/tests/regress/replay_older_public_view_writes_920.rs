//! A log of 9.1.0 whose statements write a view of `public` by its bare name:
//! it took them through that view whatever the search path, and by rules of
//! its own on into a view that reads another. The statements are appended to
//! a log 9.1.0 left; the server's tests replay logs it wrote whole.

use super::replay_older_release_log_920::{log_910_left, quarantine_files, sql_record, text};
use spg_embedded::Database;

fn rows(db: &mut Database, table: &str) -> String {
    text(
        db,
        &format!("SELECT coalesce(string_agg(a || b, ',' ORDER BY a), '') FROM {table}"),
    )
}

/// Tables of `s` that have the names of a view, a materialized view and a
/// sequence of `public`.
const NAMESAKES: &[&str] = &[
    "CREATE SCHEMA s",
    "CREATE TABLE pv_b (a int, b text)",
    "CREATE VIEW pv AS SELECT a, b FROM pv_b",
    "CREATE MATERIALIZED VIEW mv AS SELECT 1 AS a",
    "CREATE SEQUENCE sq",
    "CREATE TABLE s.pv (a int, b text)",
    "CREATE TABLE s.mv (a int)",
    "CREATE TABLE s.sq (a int)",
    "SET search_path = s, public",
];

const PV_WRITES: &[&str] = &[
    "INSERT INTO pv VALUES (1,'i'),(2,'i'),(3,'i'),(6,'i'),(7,'i')",
    "UPDATE pv SET b = 'u' WHERE pv.a = 2",
    "DELETE FROM pv WHERE a = 3",
    "MERGE INTO pv USING (SELECT 4 AS a) n ON pv.a = n.a \
     WHEN NOT MATCHED THEN INSERT (a, b) VALUES (n.a, 'm')",
    "WITH w AS (INSERT INTO pv VALUES (5,'c') RETURNING a) SELECT a FROM w",
    "WITH w AS (UPDATE pv SET b = 'cu' WHERE a = 6 RETURNING a) SELECT a FROM w",
    "WITH w AS (DELETE FROM pv WHERE a = 7 RETURNING a) SELECT a FROM w",
];

const WRITTEN: &str = "1i,2u,4m,5c,6cu";

/// A temporary table of a base's name, and three views deep with tables of
/// the inner two's names.
const DEEPER: &[&str] = &[
    "INSERT INTO mv VALUES (7)",
    "INSERT INTO sq VALUES (8)",
    "INSERT INTO s.pv VALUES (9,'s')",
    "CREATE TABLE public.tv_b (a int)",
    "CREATE VIEW public.tv AS SELECT a FROM tv_b",
    "CREATE TEMP TABLE tv_b (a int)",
    "INSERT INTO tv VALUES (1)",
    "CREATE TABLE public.z_b (a int, b text)",
    "CREATE VIEW public.z2 AS SELECT a, b FROM z_b",
    "CREATE VIEW public.z1 AS SELECT a, b FROM z2",
    "CREATE VIEW public.z AS SELECT a, b FROM z1",
    "CREATE TABLE s.z1 (a int, b text)",
    "CREATE TABLE s.z2 (a int, b text)",
    "INSERT INTO public.z_b VALUES (1,'b'),(2,'b')",
    "INSERT INTO z VALUES (10,'v')",
    "INSERT INTO z SELECT 11, 'q'",
    "UPDATE z SET b = 'u' WHERE a = 1",
    "DELETE FROM z WHERE a = 2",
];

/// The database a log of 9.1.0 opens to with `statements` after it, and its
/// WAL directory.
fn replayed<'s>(
    label: &str,
    statements: impl Iterator<Item = &'s &'s str>,
) -> (Database, std::path::PathBuf) {
    let (path, wal) = log_910_left(label);
    let chunk = std::fs::read_dir(&wal)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|x| x == "wal"))
        .unwrap();
    let mut bytes = std::fs::read(&chunk).unwrap();
    for sql in statements {
        bytes.extend_from_slice(&sql_record(sql));
    }
    std::fs::write(&chunk, &bytes).unwrap();
    (Database::open_path(&path).unwrap(), wal)
}

/// A MySQL session's INSERT goes where one made now goes, down to `z_b`.
#[test]
fn a_910_mysql_write_replays_as_one_made_now() {
    let writes = [
        "SET sql_mode = 'STRICT_TRANS_TABLES'",
        "INSERT INTO z VALUES (12, 'm')",
    ];
    let statements = NAMESAKES.iter().chain(DEEPER).chain(&writes);
    let (mut db, wal) = replayed("mysql-view", statements);
    // the next open is a session of the default dialect
    db.execute("CHECKPOINT").unwrap();
    drop(db);
    let mut db = Database::open_path(wal.with_extension("")).unwrap();
    let both = ["s.z1", "public.z_b"].map(|table| rows(&mut db, table));
    assert_eq!(both, ["10v", "1u,12m"]);
    assert_eq!(quarantine_files(&wal), 0);
}

/// Whether a view is updatable is judged by the base its stored body names,
/// in an older statement as in one made now.
#[test]
fn a_910_statement_reads_updatability_as_one_made_now() {
    let judged = [
        "CREATE TABLE public.g_b (a int)",
        "CREATE VIEW public.g1 AS SELECT a FROM g_b GROUP BY a",
        "CREATE VIEW public.g AS SELECT a FROM g1",
        "CREATE TABLE s.g1 (a int)",
        "CREATE TABLE public.seen AS SELECT is_updatable::text AS u \
         FROM information_schema.views WHERE table_name = 'g'",
    ];
    let (mut db, wal) = replayed("updatability", NAMESAKES.iter().chain(&judged));
    assert_eq!(text(&mut db, "SELECT u FROM public.seen"), "NO");
    assert_eq!(quarantine_files(&wal), 0);
}

#[test]
fn a_910_bare_write_replays_through_publics_view() {
    let statements = NAMESAKES.iter().chain(PV_WRITES).chain(DEEPER);
    let (mut db, wal) = replayed("public-view", statements);
    assert_eq!(rows(&mut db, "public.pv_b"), WRITTEN);
    assert_eq!(rows(&mut db, "s.pv"), "9s");
    assert_eq!(
        text(&mut db, "SELECT string_agg(a::text, ',') FROM s.mv"),
        "7"
    );
    assert_eq!(
        text(&mut db, "SELECT string_agg(a::text, ',') FROM s.sq"),
        "8"
    );
    assert_eq!(text(&mut db, "SELECT count(*)::text FROM public.tv_b"), "0");
    let deep = ["s.z1", "s.z2", "public.z_b"].map(|table| rows(&mut db, table));
    assert_eq!(deep, ["10v", "11q", "1u"]);
    assert_eq!(quarantine_files(&wal), 0);
}

/// PostgreSQL 18.6 reads a bare name along the search path, and so does what
/// a client sends.
#[test]
fn a_bare_write_online_goes_where_the_path_leads() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Database::open_path(dir.path().join("d.spgdb")).unwrap();
    for database in ["", "app"] {
        if !database.is_empty() {
            db.execute("CREATE DATABASE app").unwrap();
            db.execute("SET spg.database = 'app'").unwrap();
            db.execute("SET search_path = public").unwrap();
        }
        for sql in NAMESAKES.iter().chain(PV_WRITES) {
            db.execute(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
        }
        assert_eq!(rows(&mut db, "s.pv"), WRITTEN, "{database}");
        assert_eq!(rows(&mut db, "public.pv_b"), "", "{database}");
    }
}
