//! 9.2.0 — a collation name a data directory written before this release
//! holds resolves as it did when it was written.
//!
//! This release resolves a `COLLATE` name to a row of `pg_collation`
//! exactly, as PostgreSQL 18.6 does: an unquoted `C` folds to `c` and names
//! nothing, and a locale spelled the POSIX way (`de_DE.utf8`) is refused in
//! an expression. Recovery re-runs logged statements, and views and
//! routines keep their SQL text, so the statements and bodies an earlier
//! build accepted must not be refused on the way back in: a quarantined
//! `CREATE TABLE` loses every row written to the table after it.
//!
//! The fixtures are what release 9.1.0 (`goliakk/spg:9.1.0`) left after
//! SIGKILL; its log names no release, so every statement in it replays as an
//! older release's, and its image marks no body as this release's:
//!
//! ```text
//!   CREATE TABLE t(id int PRIMARY KEY, a text COLLATE C)
//!   CREATE TABLE k(a text)                      -- no key: rows replay as statements
//!   CREATE TABLE p2(a text COLLATE POSIX)
//!   CREATE DOMAIN dm AS text COLLATE c;  CREATE TABLE dt(a dm)
//!   CREATE TABLE al(a varchar(5));  ALTER TABLE al ALTER COLUMN a TYPE text COLLATE posix
//!   CREATE TYPE pr AS (x text COLLATE c)
//!   CREATE VIEW v_c AS SELECT a COLLATE c AS a FROM k
//!   CREATE VIEW v_de AS SELECT a FROM k ORDER BY a COLLATE "de_DE.utf8"
//!   CREATE VIEW v_cat AS SELECT a COLLATE pg_catalog."de_DE.utf8" AS a FROM k
//!   CREATE FUNCTION f_decl() … plpgsql: DECLARE x text COLLATE "de_DE.utf8" := 'q'
//!   CREATE FUNCTION f_sql() … sql: SELECT 'a' COLLATE "de_DE.utf8"
//!   CREATE FUNCTION f_body() … plpgsql: RETURN (SELECT min(a COLLATE c) FROM k)
//!   CREATE PROCEDURE p_decl() … plpgsql: DECLARE x text COLLATE "de_DE.utf8" := 'p'; INSERT
//!   CREATE FUNCTION f_int() … plpgsql: DECLARE n int COLLATE "C" := 1  -- refused when called
//!   CREATE TABLE k2(a text) with a BEFORE INSERT trigger: NEW.a := NEW.a COLLATE c
//!   CREATE FUNCTION f_w() … plpgsql: INSERT INTO k2 VALUES ('w' COLLATE c);
//!     RETURN (SELECT max(a COLLATE c) FROM k2)  -- a function that writes
//!   SQL and PL/pgSQL functions returning E'n\0ul' (and a view selecting it,
//!     which that build could not read back either)
//!   CREATE FUNCTION f_ret() … plpgsql: RETURN 'r' COLLATE c
//!   CREATE FUNCTION f_exec(q text) … plpgsql: EXECUTE q INTO r
//!   CREATE FUNCTION f_rqe(q text) … plpgsql: RETURN QUERY EXECUTE q
//!   rows, then UPDATE / DELETE whose WHERE spells the same names, CALL p_decl(),
//!   a DO declaring one, and INSERT INTO k VALUES (E'n\0ul')
//! ```
//!
//! `wal` never checkpointed; `checkpoint` checkpointed after the DDL and
//! the first rows, so its views and routines come back from the image and
//! the later writes by replay. 9.1.0 kept no `p_decl` in its image, so
//! only `wal` has it.

use std::path::Path;

use crate::e2e_comments_920::copy_dir;
use crate::e2e_drop_column_920::err;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};
use crate::e2e_wal_quarantine_visible_920::start_logged;

const K: [&str; 5] = ["a", "from-b", "last", "n\0ul", "y"];

fn sorted(mut rows: Vec<String>) -> Vec<String> {
    rows.sort();
    rows
}

#[test]
fn collation_names_an_earlier_build_logged_and_stored_still_resolve() {
    let fixtures =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../xtests/upgrade-fixtures/collation-names");
    for case in ["wal", "checkpoint"] {
        let dir = unique_dir();
        copy_dir(&fixtures.join(case), &dir);
        let log = dir.join("server.log");
        let (_guard, addr, _) = start_logged(&dir, &log, &[]);
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(!text.contains("QUARANTINED"), "{case}: {text}");
        assert!(
            text.contains("WAL recovery quarantined 0 record(s)"),
            "{case}: {text}"
        );
        let mut s = connect(&addr);
        assert_eq!(
            ok(&mut s, "SELECT id, a FROM t ORDER BY id"),
            ["1|b", "2|A", "3|C"],
            "{case}"
        );
        assert_eq!(
            ok(&mut s, "SELECT a FROM k ORDER BY a COLLATE \"C\""),
            K,
            "{case}"
        );
        for t in ["p2", "dt", "al"] {
            assert_eq!(ok(&mut s, &format!("SELECT a FROM {t}")), [t], "{case}");
        }
        for v in ["v_c", "v_de", "v_cat"] {
            let rows = sorted(ok(&mut s, &format!("SELECT * FROM {v}")));
            assert_eq!(rows, K, "{case}: {v}");
        }
        assert_eq!(
            ok(&mut s, "SELECT f_decl(), f_sql(), f_body()"),
            ["q|a|a"],
            "{case}"
        );
        if case == "wal" {
            ok(&mut s, "CALL p_decl()");
        }
        ok(&mut s, "INSERT INTO k2 VALUES ('z')");
        assert_eq!(ok(&mut s, "SELECT a FROM k2"), ["z"], "{case}");
        assert_eq!(ok(&mut s, "SELECT f_w()"), ["z"], "{case}");
        assert_eq!(
            ok(&mut s, "SELECT a FROM k2 ORDER BY 1"),
            ["w", "z"],
            "{case}"
        );
        assert_eq!(
            ok(&mut s, "SELECT f_nul(), f_nulp()"),
            ["n\0ul|n\0ul"],
            "{case}"
        );
        // that build refused it at the call too
        assert_eq!(
            err(&mut s, "SELECT f_int()"),
            "42804 collations are not supported by type integer",
            "{case}"
        );
        assert_eq!(ok(&mut s, "SELECT f_ret()"), ["r"], "{case}");
        // the text a stored body runs is a client's statement
        assert_eq!(
            ok(&mut s, "SELECT f_exec('SELECT ''x'' COLLATE \"C\"')"),
            ["x"],
            "{case}"
        );
        for (sql, code) in [
            ("SELECT f_exec('SELECT ''x'' COLLATE c')", "42704 "),
            ("SELECT f_exec('SELECT E''\\000''')", "22021 "),
            (
                "SELECT * FROM f_rqe('SELECT ''y'' COLLATE \"de_DE.utf8\"')",
                "42704 ",
            ),
        ] {
            let e = err(&mut s, sql);
            assert!(e.starts_with(code), "{case}: {sql}: {e}");
        }
        let rows = if case == "wal" { "6" } else { "5" };
        assert_eq!(ok(&mut s, "SELECT count(*) FROM k"), [rows], "{case}");
        // a client's statement is answered as PostgreSQL 18.6 answers it
        for sql in [
            "SELECT 'x' COLLATE \"de_DE.utf8\"",
            "CREATE TABLE t2(a text COLLATE C)",
            "SELECT E'n\\0ul'",
        ] {
            let e = err(&mut s, sql);
            assert!(
                e.starts_with("42704 ") || e.starts_with("22021 "),
                "{case}: {sql}: {e}"
            );
        }
    }
}
