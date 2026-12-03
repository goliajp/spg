//! The functions where a trigger's function really calls them: in a write's
//! VALUES, joined with a catalog, under WITH and IN; a temporary table's
//! index; what a log an older release wrote replays as; and what a DROP
//! costs when only `ddl_command_end` is watched. Expected rows are
//! PostgreSQL 18.6's.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::e2e_comments_920::copy_dir;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{connect, ok, spawn, unique_dir};

fn log_lines(s: &mut std::net::TcpStream) -> Vec<String> {
    ok(s, "SELECT l FROM mlog ORDER BY n")
}

/// A `table_rewrite` function that logs with `INSERT … VALUES`.
#[test]
fn a_rewrite_function_can_log_with_values() {
    let (mut child, mut s) = start(&unique_dir());
    for sql in [
        "CREATE TABLE mlog (n serial, l text)",
        "CREATE FUNCTION g() RETURNS event_trigger LANGUAGE plpgsql AS $$ BEGIN \
         INSERT INTO mlog (l) VALUES ('R' || pg_event_trigger_table_rewrite_reason() || ' ' \
         || pg_event_trigger_table_rewrite_oid()::regclass); END $$",
        "CREATE EVENT TRIGGER r ON table_rewrite EXECUTE FUNCTION g()",
        "CREATE TABLE a (x int)",
        "INSERT INTO a VALUES (1)",
        "ALTER TABLE a ADD COLUMN r float DEFAULT random()",
        "ALTER TABLE a SET UNLOGGED",
        "ALTER TABLE a ADD COLUMN s serial",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(log_lines(&mut s), ["R2 a", "R1 a", "R2 a"]);
    child.kill().unwrap();
    child.wait().unwrap();
}

/// Joined with a catalog, read under WITH and IN, and compared in WHERE.
#[test]
fn the_functions_read_like_any_table_function() {
    let (mut child, mut s) = start(&unique_dir());
    for sql in [
        "CREATE TABLE mlog (n serial, l text)",
        "CREATE FUNCTION h() RETURNS event_trigger LANGUAGE plpgsql AS $$ \
         DECLARE r record; n int; BEGIN \
         FOR r IN SELECT c.relname, d.command_tag FROM pg_event_trigger_ddl_commands() d \
         JOIN pg_class c ON c.oid = d.objid ORDER BY 1 LOOP \
         INSERT INTO mlog (l) VALUES ('join ' || r.command_tag || ' ' || r.relname); END LOOP; \
         WITH q AS (SELECT * FROM pg_event_trigger_ddl_commands()) \
         INSERT INTO mlog (l) SELECT 'with ' || object_identity FROM q; \
         SELECT count(*) INTO n FROM pg_class \
         WHERE oid IN (SELECT objid FROM pg_event_trigger_ddl_commands()); \
         INSERT INTO mlog (l) VALUES ('in ' || n); END $$",
        "CREATE FUNCTION hd() RETURNS event_trigger LANGUAGE plpgsql AS $$ \
         DECLARE r record; BEGIN \
         FOR r IN SELECT d.object_identity, n.nspname FROM pg_event_trigger_dropped_objects() d \
         LEFT JOIN pg_namespace n ON n.nspname = d.schema_name WHERE d.original ORDER BY 1 LOOP \
         INSERT INTO mlog (l) VALUES ('dropjoin ' || r.object_identity || ' ' \
         || coalesce(r.nspname, '-')); END LOOP; \
         WITH q AS (SELECT * FROM pg_event_trigger_dropped_objects()) \
         INSERT INTO mlog (l) SELECT 'dropwith ' || object_type || ' ' || object_identity \
         FROM q ORDER BY object_identity; END $$",
        "CREATE FUNCTION hr() RETURNS event_trigger LANGUAGE plpgsql AS $$ BEGIN \
         PERFORM 1 FROM pg_class WHERE oid = pg_event_trigger_table_rewrite_oid(); \
         INSERT INTO mlog (l) SELECT 'rw ' || relname FROM pg_class \
         WHERE oid = pg_event_trigger_table_rewrite_oid(); END $$",
        "CREATE EVENT TRIGGER h1 ON ddl_command_end EXECUTE FUNCTION h()",
        "CREATE EVENT TRIGGER h2 ON sql_drop EXECUTE FUNCTION hd()",
        "CREATE EVENT TRIGGER h3 ON table_rewrite EXECUTE FUNCTION hr()",
        "CREATE TABLE b (i int PRIMARY KEY)",
        "ALTER TABLE b ALTER i TYPE bigint",
        "DROP TABLE b",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        log_lines(&mut s),
        [
            "join CREATE TABLE b",
            "join CREATE INDEX b_pkey",
            "with public.b",
            "with public.b_pkey",
            "in 2",
            "rw b",
            "join ALTER TABLE b",
            "with public.b",
            "in 1",
            "dropjoin public.b public",
            "dropwith table constraint b_i_not_null on public.b",
            "dropwith table constraint b_pkey on public.b",
            "dropwith table public.b",
            "dropwith type public.b",
            "dropwith type public.b[]",
            "dropwith index public.b_pkey",
            "in 0",
        ]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A temporary table's indexes are in `pg_temp` and temporary.
#[test]
fn a_temporary_tables_index_is_temporary() {
    let (mut child, mut s) = start(&unique_dir());
    for sql in [
        "CREATE TABLE mlog (n serial, l text)",
        "CREATE FUNCTION c5() RETURNS event_trigger LANGUAGE plpgsql AS $$ DECLARE r record; \
         BEGIN FOR r IN SELECT * FROM pg_event_trigger_ddl_commands() LOOP \
         INSERT INTO mlog (l) VALUES ('cmd ' || r.command_tag || ' ' || r.object_type || ' ' \
         || r.schema_name || ' ' || r.object_identity); END LOOP; END $$",
        "CREATE FUNCTION d5() RETURNS event_trigger LANGUAGE plpgsql AS $$ DECLARE r record; \
         BEGIN FOR r IN SELECT * FROM pg_event_trigger_dropped_objects() LOOP \
         INSERT INTO mlog (l) VALUES ('drop ' || r.object_type || ' ' || r.schema_name || ' ' \
         || r.object_identity || ' ' || r.is_temporary); END LOOP; END $$",
        "CREATE EVENT TRIGGER c5 ON ddl_command_end EXECUTE FUNCTION c5()",
        "CREATE EVENT TRIGGER d5 ON sql_drop EXECUTE FUNCTION d5()",
        "CREATE TEMP TABLE tt (i int PRIMARY KEY, j int)",
        "CREATE INDEX tt_j ON tt (j)",
        "ALTER INDEX tt_j RENAME TO tt_j2",
        "DROP TABLE tt",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        log_lines(&mut s),
        [
            "cmd CREATE TABLE table pg_temp pg_temp.tt",
            "cmd CREATE INDEX index pg_temp pg_temp.tt_pkey",
            "cmd CREATE INDEX index pg_temp pg_temp.tt_j",
            "cmd ALTER INDEX index pg_temp pg_temp.tt_j2",
            "drop table pg_temp pg_temp.tt true",
            "drop type pg_temp pg_temp.tt true",
            "drop type pg_temp pg_temp.tt[] true",
            "drop table constraint pg_temp tt_i_not_null on pg_temp.tt true",
            "drop table constraint pg_temp tt_pkey on pg_temp.tt true",
            "drop index pg_temp pg_temp.tt_pkey true",
            "drop index pg_temp pg_temp.tt_j2 true",
        ]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// 9.1.0 kept a dropped column's sequences, and the statements it logged
/// after the drop use them: its log, killed before any checkpoint, replays
/// to what it committed. A drop this release logs into the same log still
/// takes the sequence, after a crash too.
#[test]
fn an_older_release_log_replays_as_it_ran() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/drop-column-sequence/910-wal");
    let dir = unique_dir();
    copy_dir(&fixture, &dir);
    let check = "SELECT (SELECT string_agg(concat_ws(':', i, j, t), ',' ORDER BY t) FROM u) \
                 || ' ' || (SELECT string_agg(v, ',') FROM k2) || ' ' \
                 || (SELECT last_value FROM own) || ' ' || (to_regclass('s1_a_seq') IS NOT NULL)";
    // what 9.1.0 answered before it was killed
    let committed = "1:3:x,2:4:y,100:5:z z101 101 true";
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    assert_eq!(one(&mut s, check), committed);
    for sql in [
        "CREATE TABLE s4 (a int, b int)",
        "CREATE SEQUENCE own4 OWNED BY s4.a",
        "ALTER TABLE s4 DROP COLUMN a",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT to_regclass('own4') IS NULL"), "t");
    ok(&mut s, "CREATE SEQUENCE own4 START 50");
    ok(&mut s, "SELECT nextval('own4')");
    child.kill().unwrap();
    child.wait().unwrap();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    assert_eq!(one(&mut s, check), committed);
    assert_eq!(one(&mut s, "SELECT last_value FROM own4"), "50");
    child.kill().unwrap();
    child.wait().unwrap();
}

fn median_drop(s: &mut std::net::TcpStream, round: &str) -> Duration {
    let mut took: Vec<Duration> = (0..5)
        .map(|i| {
            ok(s, &format!("CREATE TABLE gone_{round}_{i} (a int, b int)"));
            let at = Instant::now();
            ok(s, &format!("ALTER TABLE gone_{round}_{i} DROP COLUMN b"));
            ok(s, &format!("DROP TABLE gone_{round}_{i}"));
            at.elapsed()
        })
        .collect();
    took.sort();
    took[2]
}

/// With only a `ddl_command_end` trigger nothing asks what a DROP dropped:
/// watching it costs about as much with 300 tables as with 20.
#[test]
fn a_drop_watched_only_at_its_end_costs_no_more_with_more_tables() {
    let (mut child, mut s) = start(&unique_dir());
    ok(
        &mut s,
        "CREATE FUNCTION e() RETURNS event_trigger LANGUAGE plpgsql AS \
         $$ BEGIN PERFORM count(*) FROM pg_event_trigger_ddl_commands(); END $$",
    );
    let mut made = 0;
    let mut timings = Vec::new();
    for tables in [20, 150, 300] {
        for i in made..tables {
            ok(
                &mut s,
                &format!("CREATE TABLE t{i} (a int PRIMARY KEY, b text)"),
            );
        }
        made = tables;
        let unwatched = median_drop(&mut s, &format!("u{tables}"));
        ok(
            &mut s,
            "CREATE EVENT TRIGGER e1 ON ddl_command_end EXECUTE FUNCTION e()",
        );
        let watched = median_drop(&mut s, &format!("w{tables}"));
        ok(&mut s, "DROP EVENT TRIGGER e1");
        timings.push((tables, unwatched, watched));
    }
    eprintln!("drop column + drop table, median of 5, (tables, unwatched, watched): {timings:?}");
    // what watching adds, at 20 tables and at 300: less than the DROP
    // itself costs, and not growing with the tables
    let added = |(_, u, w): (usize, Duration, Duration)| w.saturating_sub(u);
    let (small, large) = (added(timings[0]), added(timings[2]));
    assert!(
        large < timings[2].1 && large < small * 3 + Duration::from_millis(10),
        "watching a DROP added {large:?} at 300 tables, {small:?} at 20: {timings:?}"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
