//! Databases an older release left, whose texts call `position(a, b)` for
//! `POSITION(a IN b)`, opened by this one from the log and from the image.
//! `*.read` and `*.after` beside the fixtures hold statements and what the
//! release that made the database answered: `> ` starts a statement, `!`
//! stands for an error.

use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::Duration;

use crate::common::{ChildGuard, ServerBuilder};
use crate::e2e_comments_920::copy_dir;
use crate::e2e_drop_column_920::{across_restarts, one, reconnect};
use crate::e2e_mysqlwire_query::{auth_open_mode, err_of, exec_ok, query_scalar};
use crate::e2e_replay_older_public_view_writes_920::start_refuses;
use crate::e2e_table_locks_920::{connect, q, unique_dir};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../xtests/upgrade-fixtures/position-910")
}

fn text(name: &str) -> String {
    std::fs::read_to_string(fixtures().join(name)).unwrap()
}

pub(crate) fn copied(fixture: &str) -> PathBuf {
    let dir = unique_dir();
    copy_dir(&fixtures().join(fixture), &dir);
    dir
}

/// A server on `dir`, as `e2e_drop_column_920::start`: replaying the
/// fixtures' log takes a debug build most of the usual wait.
pub(crate) fn start(dir: &Path) -> (Child, TcpStream) {
    let (child, addrs) = ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .startup_timeout(Duration::from_secs(60))
        .spawn();
    let addr = addrs.pgwire.unwrap();
    std::fs::write(dir.join("addr"), &addr).unwrap();
    (child, connect(&addr))
}

/// The statements of `file` whose answer is another than it says. A
/// statement that names one of `known` is held to the answer there.
fn unlike(s: &mut TcpStream, file: &str, known: &[(&str, &str)]) -> Vec<String> {
    let said = text(file);
    let mut unlike = Vec::new();
    for part in said.trim_start_matches("> ").split("\n> ") {
        let (sql, was) = part.split_once('\n').unwrap_or((part, ""));
        let known = (known.iter()).find(|(label, _)| sql.contains(&format!("'{label}'")));
        let was = known.map_or(was.trim_end(), |(_, now)| now);
        // each statement runs: the ones after it read what it wrote
        let now = q(s, sql).map_or_else(|_| String::from("!"), |rows| rows.join("\n"));
        // 9.1.0 did not sort by a position that counts into `*`
        let sorted = |text: &str| {
            let mut lines: Vec<&str> = text.lines().collect();
            lines.sort_unstable();
            lines.join("\n")
        };
        if sorted(&now) != sorted(was) {
            unlike.push(format!("{sql}: {now:?} for {was:?}"));
        }
    }
    unlike
}

/// What the older release did not answer: the built-in in FROM.
const ANSWERED_NOW: [(&str, &str); 3] =
    [("f1_b", "f1_b|0"), ("f1_q", "f1_q|0"), ("f1_c", "f1_c|0")];

#[test]
fn an_older_log_reads_as_it_was_written() {
    let dir = copied("pg-wal");
    let known = ANSWERED_NOW;
    let (child, _) = start(&dir);
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(unlike(s, "pg.read", &known), [""; 0]);
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn an_older_image_reads_as_it_was_written() {
    let dir = copied("pg-ckpt");
    let mut known = ANSWERED_NOW.to_vec();
    // this database was made without the ALTER of these tables
    known.extend([
        ("up_b", "up_b|1|hello|3"),
        ("up_q", "up_q|1|hello|3"),
        ("up_c", "up_c|1|hello|3"),
    ]);
    let (child, _) = start(&dir);
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(unlike(s, "pg.read", &known), [""; 0]);
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

/// Each body holds the call respelled and is otherwise what it was.
#[test]
fn a_body_keeps_every_byte_but_the_calls() {
    for fixture in ["pg-wal", "pg-ckpt"] {
        let (mut child, mut s) = start(&copied(fixture));
        let mut unlike = Vec::new();
        for part in text("pg.prosrc").trim_start_matches("== ").split("\n== ") {
            let (name, want) = part.split_once('\n').unwrap();
            let name = name.trim_end_matches(" (unchanged)");
            let now = one(
                &mut s,
                &format!("SELECT prosrc FROM pg_proc WHERE proname = '{name}'"),
            );
            if now.trim_end_matches('\n') != want.trim_end_matches('\n') {
                unlike.push(format!("{name}: {now:?} for {want:?}"));
            }
        }
        assert_eq!(unlike, [""; 0], "{fixture}");
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

#[test]
fn writes_after_the_upgrade_meet_the_older_rules() {
    for fixture in ["pg-wal", "pg-ckpt"] {
        let (mut child, mut s) = start(&copied(fixture));
        // the index is shown as it reads now, and the trigger function's
        // RETURNING … INTO, which 9.1.0 stored and could not run, runs
        let index = |x: &str| {
            let call = "POSITION(('1'::text) IN ((id)::text))";
            format!(
                "a_pb_{x}|pb_{x}_3_position_idx|CREATE INDEX pb_{x}_3_position_idx ON \
                 public.pb_{x}_3 USING btree ({call})"
            )
        };
        let shown = ["b", "q", "c"].map(|x| (format!("a_pb_{x}"), index(x)));
        let ran = ["b", "q", "c"].map(|x| (format!("a_ri_{x}"), format!("a_ri_{x}|3")));
        let known: Vec<_> = (shown.iter().chain(&ran))
            .map(|(l, now)| (l.as_str(), now.as_str()))
            .collect();
        assert_eq!(unlike(&mut s, "pg.after", &known), [""; 0], "{fixture}");
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

#[test]
fn a_set_returning_position_in_from_is_the_users() {
    for (fixture, file) in [
        ("srf-from-wal", "srf-from.read"),
        ("srf-from-ckpt", "srf-from.read"),
        ("srf-from-int-wal", "srf-from-int.read"),
        ("srf-from-int-ckpt", "srf-from-int.read"),
    ] {
        let (mut child, mut s) = start(&copied(fixture));
        // 9.1.0 stored these views and could not read them, and the image
        // holds the ones over ROWS FROM without the call
        let mut known = Vec::new();
        for x in ["b", "q", "c"] {
            for v in ["k", "l"].map(|v| format!("v_{v}_{x}")) {
                known.push((v.clone(), format!("{v}|515\n{v}|514")));
            }
            if fixture == "srf-from-wal" {
                known.push((format!("v_r_{x}"), format!("v_r_{x}|515")));
            }
        }
        let known: Vec<_> = known
            .iter()
            .map(|(l, now)| (l.as_str(), now.as_str()))
            .collect();
        assert_eq!(unlike(&mut s, file, &known), [""; 0], "{fixture}");
        let views = "SELECT count(*) FROM pg_views WHERE viewname LIKE 'v\\_%' \
                     AND definition LIKE '%\"position\"(%'";
        assert_ne!(one(&mut s, views), "0", "{fixture}");
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

#[test]
fn releases_before_9_1_0_are_read_the_same_way() {
    for (fixture, file) in [("p804-ckpt", "p804.read"), ("p73913-wal", "p73913.read")] {
        let (mut child, mut s) = start(&copied(fixture));
        // the last statement is a client's of this release
        let known = [("direct", "direct|0")];
        assert_eq!(unlike(&mut s, file, &known), [""; 0], "{fixture}");
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

#[test]
fn a_mysql_sessions_texts_read_as_they_were_written() {
    for fixture in ["my-wal", "my-ckpt"] {
        let dir = copied(fixture);
        let (child, addrs) = ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .arg("-")
            .arg_path(&dir.join("d.wal"))
            .with_mysqlwire()
            .startup_timeout(Duration::from_secs(60))
            .spawn();
        let _child = ChildGuard(child);
        let mut s = auth_open_mode(addrs.mysqlwire.as_ref().unwrap());
        for x in ["b", "q", "c"] {
            for (sql, want) in [
                (format!("SELECT n FROM dc_{x}"), "3"),
                (format!("SELECT g FROM gn_{x}"), "3"),
                (format!("SELECT g FROM gv_{x}"), "3"),
                (format!("SELECT p FROM v_{x} WHERE id = 2"), "4"),
                (format!("SELECT f_{x}('hello')"), "3"),
                (
                    format!("SELECT id FROM ix_{x} WHERE position('l' IN a) = 3"),
                    "1",
                ),
            ] {
                assert_eq!(query_scalar(&mut s, &sql), want, "{fixture}: {sql}");
            }
            exec_ok(&mut s, &format!("INSERT INTO dc_{x} (id) VALUES (2)"));
            exec_ok(&mut s, &format!("INSERT INTO ck_{x} VALUES ('hello')"));
            let refused = err_of(&mut s, &format!("INSERT INTO ck_{x} VALUES ('lxxxx')"));
            assert!(refused.2.contains(&format!("'ck_{x}_c'")), "{refused:?}");
            exec_ok(&mut s, &format!("INSERT INTO gn_{x} (a) VALUES ('pool')"));
            exec_ok(&mut s, &format!("INSERT INTO gv_{x} (a) VALUES ('pool')"));
            for (sql, want) in [
                (format!("SELECT n FROM dc_{x} WHERE id = 2"), "3"),
                (format!("SELECT g FROM gn_{x} WHERE a = 'pool'"), "4"),
                (format!("SELECT g FROM gv_{x} WHERE a = 'pool'"), "4"),
            ] {
                assert_eq!(query_scalar(&mut s, &sql), want, "{fixture}: {sql}");
            }
        }
    }
}

/// `position(…) IGNORE NULLS` without OVER, and `select"position"(…)`.
#[test]
fn a_call_beside_words_reads_as_it_was_written() {
    for fixture in ["words-wal", "words-ckpt"] {
        let dir = copied(fixture);
        let (child, _) = start(&dir);
        let mut child = across_restarts(&dir, child, |s| {
            assert_eq!(unlike(s, "words.read", &[]), [""; 0], "{fixture}");
        });
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

/// The database a refusal's statements were run on, on the release that made
/// it, does what it did before them.
#[test]
fn a_database_rewritten_as_told_reads_as_it_was_written() {
    let (mut child, mut s) = start(&copied("srf-objects-rewritten-ckpt"));
    assert_eq!(unlike(&mut s, "srf-objects.read", &[]), [""; 0]);
    child.kill().unwrap();
    child.wait().unwrap();
}

/// The files of `dir` and what they hold.
pub(crate) fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            let held = std::fs::read(&path).unwrap();
            found.push((path, held));
        }
    }
    found.sort();
    found
}

/// Calls with a blank or ALL between their tokens.
const SPACED: &[&str] = &[
    "select POSITION (('l') IN ( a)) from t",
    "select POSITION(all( 'l') IN ( a)) from t",
];

/// That release ran a set-returning `position` of the user's for some calls
/// and the built-in for others: neither is taken for the other.
#[test]
fn a_set_returning_position_and_a_call_stop_the_start() {
    for (fixture, named) in [
        (
            "srf-view-ckpt",
            &["view v_b: CREATE OR REPLACE VIEW v_b AS SELECT id, POSITION(("][..],
        ),
        ("srf-body-ckpt", &["CREATE OR REPLACE FUNCTION"]),
        (
            "srf-stored-ckpt",
            &[
                "routine b_b(): CREATE OR REPLACE FUNCTION b_b()",
                "view v_b: CREATE OR REPLACE VIEW v_b AS SELECT id, POSITION((",
                "the default of column n of table d_b: ALTER TABLE d_b ALTER COLUMN n SET DEFAULT",
                "trigger tr_b_t on tr_b: DROP TRIGGER tr_b_t ON tr_b; CREATE TRIGGER tr_b_t",
            ],
        ),
        ("srf-view-wal", &["CREATE OR REPLACE VIEW"]),
        ("srf-body-wal", &["CREATE OR REPLACE FUNCTION"]),
        ("srf-stored-wal", &["CREATE OR REPLACE FUNCTION"]),
        ("srf-blank-wal", SPACED),
        ("srf-blank-ckpt-wal", SPACED),
        ("srf-objects-ckpt", &["ALTER TABLE tr2 DISABLE TRIGGER"]),
    ] {
        let dir = copied(fixture);
        let before = files(&dir);
        for _ in 0..2 {
            let said = start_refuses(&dir, "position");
            for name in named {
                assert!(said.contains(name), "{fixture}: {name}: {said}");
            }
            assert!(said.contains("CHECKPOINT"), "{fixture}: {said}");
        }
        assert!(before == files(&dir), "{fixture}: the files changed");
    }
}

/// Routines that hand a string they hold or are given to EXECUTE, and the
/// ones their triggers create again.
fn executed_as_910(s: &mut TcpStream, tag: &str) {
    for (table, row) in [
        ("t1", "'y'"),
        ("t2", "'y'"),
        ("d1", "'y'"),
        ("d2", "'y'"),
        ("d3", "'y'"),
        ("d4", "'y'"),
    ] {
        q(s, &format!("INSERT INTO {table} VALUES ({row})")).unwrap();
    }
    for (x, call) in [
        ("q", "\"position\""),
        ("c", "pg_catalog.position"),
        ("b", "position"),
    ] {
        for table in ["src", "src2"] {
            let log = format!(
                "INSERT INTO {table} VALUES ('insert into log values (''{table}_{tag}_{x}'', \
                 {call}(''l'', ''hello''))')"
            );
            q(s, &log).unwrap();
            let logged = format!("SELECT n FROM log WHERE tag = '{table}_{tag}_{x}'");
            assert_eq!(one(s, &logged), "3", "{table} {tag} {call}");
        }
        let made = format!("made_{tag}_{x}");
        let create = format!(
            "INSERT INTO src VALUES ('create function {made}(s text) returns int language sql as \
             ''select {call}(''''l'''', s)''')"
        );
        q(s, &create).unwrap();
        assert_eq!(one(s, &format!("SELECT {made}('hello')")), "3", "{made}");
        let body = format!("SELECT prosrc FROM pg_proc WHERE proname = '{made}'");
        assert_eq!(one(s, &body), "select POSITION(('l') IN ( s))");
        let text = format!("'select {call}(''l'', ''hello'') as p'");
        for (call, want) in [
            (format!("exq({text})"), "3"),
            (format!("exq2({text}, 'hello')"), "33"),
            (format!("exb({text})"), "33"),
        ] {
            assert_eq!(one(s, &format!("SELECT {call}")), want, "{tag}: {call}");
        }
    }
    for call in [
        "g()",
        "gx()",
        "h()",
        "htop()",
        "hs('hello')",
        "he('hello')",
        "callq()",
        "ecfg(1)",
        "ecfg(2)",
        "ecfg(3)",
    ] {
        assert_eq!(one(s, &format!("SELECT {call}")), "3", "{tag}: {call}");
    }
    assert_eq!(
        one(s, "SELECT count(*) FROM log WHERE tag = 'mkc' AND n <> 3"),
        "0"
    );
}

#[test]
fn a_string_an_older_routine_executes_reads_as_before() {
    for fixture in ["pg-wal", "pg-ckpt"] {
        let dir = copied(fixture);
        let (child, _) = start(&dir);
        let round = std::cell::Cell::new(0);
        let mut child = across_restarts(&dir, child, |s| {
            round.set(round.get() + 1);
            executed_as_910(s, &format!("r{}", round.get()));
        });
        let mut s = reconnect(&dir);
        // a procedure reads as whoever stored it, also under CALL
        let procedure = "create or replace procedure pr(tag text) language plpgsql as \
                         $p$ begin execute 'insert into log values ($1, \
                         \"position\"(''l'', ''hello''))' using tag; end $p$";
        q(
            &mut s,
            &format!("INSERT INTO src VALUES ($s${procedure}$s$)"),
        )
        .unwrap();
        q(&mut s, "CALL pr('older')").unwrap();
        q(&mut s, procedure).unwrap();
        q(&mut s, "CALL pr('client')").unwrap();
        for (tag, want) in [("older", "3"), ("client", "0")] {
            let logged = format!("SELECT n FROM log WHERE tag = '{tag}'");
            assert_eq!(one(&mut s, &logged), want, "{fixture}: {tag}");
        }
        // created by the client, a routine's strings are the client's
        for routine in ["g()", "gx()", "h()"] {
            let def = one(
                &mut s,
                &format!("SELECT pg_get_functiondef('{routine}'::regprocedure)"),
            );
            q(&mut s, &def).unwrap();
            assert_eq!(one(&mut s, &format!("SELECT {routine}")), "0", "{fixture}");
        }
        let block = "DO $d$ BEGIN CREATE OR REPLACE FUNCTION htop() RETURNS int \
                     LANGUAGE plpgsql AS $q$ DECLARE r record; BEGIN FOR r IN \
                     EXECUTE 'select \"position\"(''l'', ''hello'') as p' LOOP RETURN r.p; \
                     END LOOP; RETURN NULL; END $q$; END $d$";
        q(&mut s, block).unwrap();
        assert_eq!(one(&mut s, "SELECT htop()"), "0", "{fixture}");
        // the routine's EXECUTE does not take the user's function for the
        // built-in, or the other way round
        q(
            &mut s,
            "CREATE FUNCTION public.\"position\"(a text, b text) RETURNS SETOF int \
             LANGUAGE sql AS 'select 515'",
        )
        .unwrap();
        let refused = q(
            &mut s,
            "SELECT exq('select \"position\"(''l'', ''hello'') as p')",
        );
        let refused = format!("{:?}", refused.unwrap_err());
        assert!(refused.contains("POSITION(x IN y)"), "{refused}");
        let given = "SELECT exq('select position(''l'' in ''hello'') as p')";
        assert_eq!(one(&mut s, given), "3");
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

/// An index key is computed without the engine at hand, and an EXECUTE there
/// is refused as elsewhere.
#[test]
fn an_index_key_does_not_take_one_position_for_the_other() {
    let dir = copied("srf-index-ckpt");
    let (mut child, mut s) = start(&dir);
    for f in ["fx", "fq"] {
        q(&mut s, &format!("CREATE TABLE {f}_t (a text)")).unwrap();
        q(&mut s, &format!("CREATE UNIQUE INDEX ON {f}_t ({f}(a))")).unwrap();
        for sql in [
            format!("SELECT {f}('hello')"),
            format!("INSERT INTO {f}_t VALUES ('hello')"),
        ] {
            let refused = q(&mut s, &sql).unwrap_err();
            assert!(refused.contains("POSITION(x IN y)"), "{sql}: {refused}");
        }
        assert_eq!(one(&mut s, &format!("SELECT count(*) FROM {f}_t")), "0");
    }
    q(&mut s, "INSERT INTO t VALUES ('hello')").unwrap();
    let refused = q(&mut s, "CREATE INDEX ON t (fx(a))").unwrap_err();
    assert!(refused.contains("POSITION(x IN y)"), "{refused}");
    // without the user's function the built-in is meant
    q(&mut s, "DROP FUNCTION public.\"position\"(text, text)").unwrap();
    q(&mut s, "CREATE INDEX ON t (fx(a))").unwrap();
    for f in ["fx", "fq"] {
        q(&mut s, &format!("INSERT INTO {f}_t VALUES ('hello')")).unwrap();
        let twice = q(&mut s, &format!("INSERT INTO {f}_t VALUES ('pals')")).unwrap_err();
        assert!(twice.starts_with("23505"), "{f}: {twice}");
        let key = format!("SELECT a FROM {f}_t WHERE {f}(a) = 3");
        assert_eq!(one(&mut s, &key), "hello");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
