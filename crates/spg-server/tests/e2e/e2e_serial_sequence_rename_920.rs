//! A renamed sequence is the one its column goes on counting in.
//!
//! `ALTER SEQUENCE t_id_seq RENAME TO s` left a serial column drawing from
//! a second sequence under the old name: `nextval('s')` gave numbers the
//! column had handed out already, `pg_class` listed both and `pg_dump`
//! wrote both. A default, a view or any other stored expression naming a
//! sequence kept the old name too. Expected values are PostgreSQL 18.6's
//! for the same statements.

use std::net::TcpStream;
use std::time::Duration;

use crate::e2e_database_names_920::login;
use crate::e2e_drop_column_920::{across_restarts, err, one, reconnect, start};
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

fn run(s: &mut TcpStream, sqls: &[&str]) {
    for sql in sqls {
        ok(s, sql);
    }
}

fn default_of(s: &mut TcpStream, table: &str, column: &str) -> String {
    one(
        s,
        &format!(
            "SELECT column_default FROM information_schema.columns \
             WHERE table_name = '{table}' AND column_name = '{column}'"
        ),
    )
}

const SEQUENCES: &str = "SELECT string_agg(relname, ',' ORDER BY relname) \
                         FROM pg_class WHERE relkind = 'S'";

#[test]
fn a_serial_column_counts_in_its_renamed_sequence() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    run(
        &mut s,
        &[
            "CREATE TABLE t (id serial PRIMARY KEY, v text)",
            "INSERT INTO t (v) VALUES ('a'), ('b'), ('c')",
            "ALTER SEQUENCE t_id_seq RENAME TO s",
            "CREATE TABLE \"Mix\" (\"Id\" bigserial, v int)",
            "ALTER SEQUENCE \"Mix_Id_seq\" RENAME TO \"New.Seq\"",
            "CREATE SCHEMA sc",
            "CREATE TABLE sc.u (id serial, v int)",
            "ALTER SEQUENCE sc.u_id_seq RENAME TO us",
            "CREATE TABLE i (id int GENERATED ALWAYS AS IDENTITY (START 10 INCREMENT 5), v int)",
            "INSERT INTO i (v) VALUES (0)",
            "ALTER SEQUENCE i_id_seq RENAME TO is1",
        ],
    );
    assert_eq!(one(&mut s, SEQUENCES), "New.Seq,is1,s,us");
    assert_eq!(one(&mut s, "SELECT currval('s'), lastval()"), "3|10");
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(default_of(s, "t", "id"), "nextval('s'::regclass)");
        assert_eq!(
            default_of(s, "Mix", "Id"),
            "nextval('\"New.Seq\"'::regclass)"
        );
        assert_eq!(default_of(s, "u", "id"), "nextval('sc.us'::regclass)");
        assert_eq!(
            one(
                s,
                "SELECT column_default IS NULL, is_identity FROM information_schema.columns \
                 WHERE table_name = 'i' AND column_name = 'id'"
            ),
            "t|YES"
        );
        assert_eq!(
            one(
                s,
                "SELECT pg_get_serial_sequence('t', 'id'), \
                 pg_get_serial_sequence('\"Mix\"', 'Id'), \
                 pg_get_serial_sequence('sc.u', 'id'), pg_get_serial_sequence('i', 'id')"
            ),
            "public.s|public.\"New.Seq\"|sc.us|public.is1"
        );
        assert_eq!(one(s, SEQUENCES), "New.Seq,is1,s,us");
        for (next, insert) in [
            ("s", "INSERT INTO t (v) VALUES ('x') RETURNING id"),
            (
                "\"New.Seq\"",
                "INSERT INTO \"Mix\" (v) VALUES (1) RETURNING \"Id\"",
            ),
            ("sc.us", "INSERT INTO sc.u (v) VALUES (1) RETURNING id"),
        ] {
            let drawn: i64 = one(s, &format!("SELECT nextval('{next}')"))
                .parse()
                .unwrap();
            assert_eq!(one(s, insert), (drawn + 1).to_string(), "{next}");
        }
        let drawn: i64 = one(s, "SELECT nextval('is1')").parse().unwrap();
        assert_eq!(
            one(s, "INSERT INTO i (v) VALUES (1) RETURNING id"),
            (drawn + 5).to_string()
        );
    });
    let mut s = reconnect(&dir);
    // as pg_dump reads a default
    ok(&mut s, "SET search_path = ''");
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(pg_get_expr(adbin, adrelid), ' ' ORDER BY adrelid::regclass::text) \
             FROM pg_attrdef"
        ),
        "nextval('public.\"New.Seq\"'::regclass) nextval('public.s'::regclass) \
         nextval('sc.us'::regclass)"
    );
    ok(&mut s, "RESET search_path");
    assert_eq!(
        err(&mut s, "SELECT nextval('t_id_seq')"),
        "42P01 relation \"t_id_seq\" does not exist"
    );
    // a later rename of the table, the column, and the sequence as a table
    run(
        &mut s,
        &[
            "TRUNCATE t, i RESTART IDENTITY",
            "ALTER TABLE t RENAME TO t2",
            "ALTER TABLE t2 RENAME COLUMN id TO k",
            "ALTER TABLE s RENAME TO s2",
            "ALTER TABLE i RENAME TO i2",
            "ALTER TABLE i2 RENAME COLUMN id TO k",
        ],
    );
    assert_eq!(
        one(&mut s, "INSERT INTO t2 (v) VALUES ('y') RETURNING k"),
        "1"
    );
    assert_eq!(
        one(&mut s, "INSERT INTO i2 (v) VALUES (2) RETURNING k"),
        "10"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT pg_get_serial_sequence('t2', 'k'), pg_get_serial_sequence('i2', 'k')"
        ),
        "public.s2|public.is1"
    );
    assert!(err(&mut s, "DROP SEQUENCE s2").starts_with("2BP01 "));
    run(&mut s, &["DROP TABLE t2, i2, \"Mix\"", "DROP TABLE sc.u"]);
    assert_eq!(one(&mut s, "SELECT count(*) FROM pg_sequences"), "0");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_taken_name_is_refused_and_changes_nothing() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    run(
        &mut s,
        &["CREATE TABLE t (id serial)", "CREATE TABLE other (a int)"],
    );
    for name in ["other", "t", "t_id_seq"] {
        assert_eq!(
            err(&mut s, &format!("ALTER SEQUENCE t_id_seq RENAME TO {name}")),
            format!("42P07 relation \"{name}\" already exists")
        );
    }
    assert_eq!(
        default_of(&mut s, "t", "id"),
        "nextval('t_id_seq'::regclass)"
    );
    // a column's new name is not its sequence's
    run(
        &mut s,
        &[
            "CREATE TABLE c (k serial)",
            "ALTER TABLE c RENAME COLUMN k TO k2",
        ],
    );
    assert_eq!(
        one(&mut s, "SELECT pg_get_serial_sequence('c', 'k2')"),
        "public.c_k_seq"
    );
    assert_eq!(one(&mut s, "SELECT nextval('c_k_seq')"), "1");
    assert_eq!(
        one(&mut s, "INSERT INTO c DEFAULT VALUES RETURNING k2"),
        "2"
    );
    assert_eq!(
        default_of(&mut s, "c", "k2"),
        "nextval('c_k_seq'::regclass)"
    );
    // the freed name is another sequence's from here on
    run(
        &mut s,
        &[
            "ALTER SEQUENCE t_id_seq RENAME TO s",
            "CREATE SEQUENCE t_id_seq START 50",
        ],
    );
    assert_eq!(
        one(&mut s, "INSERT INTO t DEFAULT VALUES RETURNING id"),
        "1"
    );
    assert_eq!(one(&mut s, "SELECT nextval('t_id_seq')"), "50");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn every_expression_naming_the_sequence_follows_it() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    run(
        &mut s,
        &[
            "CREATE SEQUENCE s",
            "CREATE TABLE d (a int DEFAULT nextval('s'), b text DEFAULT 'n' || nextval('s'), v int)",
            "CREATE DOMAIN dm AS int DEFAULT nextval('s')",
            "CREATE TABLE dd (x dm, v int)",
            "CREATE VIEW vw AS SELECT 's'::regclass AS r, (SELECT count(last_value) FROM s) AS l",
            "CREATE TABLE src (a int)",
            "CREATE TABLE log (n bigint)",
            "CREATE RULE r AS ON INSERT TO src DO ALSO INSERT INTO log VALUES (nextval('s'))",
            "CREATE TABLE late (a int, b int DEFAULT nextval('s'::text))",
            "ALTER SEQUENCE s RENAME TO s2",
            "CREATE SCHEMA sc",
            "ALTER SEQUENCE s2 SET SCHEMA sc",
            "ALTER SCHEMA sc RENAME TO sc2",
            "ALTER SEQUENCE sc2.s2 RENAME TO \"S\"",
        ],
    );
    let mut child = across_restarts(&dir, child, |s| {
        ok(s, "ALTER SEQUENCE sc2.\"S\" RESTART");
        assert_eq!(
            one(s, "INSERT INTO d (v) VALUES (1) RETURNING a, b"),
            "1|n2"
        );
        assert_eq!(one(s, "INSERT INTO dd (v) VALUES (1) RETURNING x"), "3");
        assert_eq!(one(s, "SELECT r, l FROM vw"), "sc2.\"S\"|1");
        ok(s, "DELETE FROM log");
        ok(s, "INSERT INTO src VALUES (1)");
        assert_eq!(one(s, "SELECT n FROM log"), "4");
        assert_eq!(default_of(s, "d", "a"), "nextval('sc2.\"S\"'::regclass)");
        assert_eq!(
            default_of(s, "d", "b"),
            "('n'::text || nextval('sc2.\"S\"'::regclass))"
        );
        // a name given as text is looked up at each use
        assert_eq!(
            err(s, "INSERT INTO late (a) VALUES (1)"),
            "42P01 relation \"s\" does not exist"
        );
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_temporary_table_and_a_made_database_behave_the_same() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    run(
        &mut s,
        &[
            "CREATE TABLE tt (id serial, v int)",
            "CREATE DATABASE made",
            "CREATE TEMP TABLE tt (id serial, v int)",
            "ALTER SEQUENCE tt_id_seq RENAME TO ts",
        ],
    );
    assert_eq!(
        one(&mut s, "INSERT INTO tt (v) VALUES (1) RETURNING id"),
        "1"
    );
    assert_eq!(one(&mut s, "SELECT nextval('ts')"), "2");
    assert_eq!(
        one(&mut s, "INSERT INTO tt (v) VALUES (1) RETURNING id"),
        "3"
    );
    ok(&mut s, "DROP TABLE tt");
    assert!(err(&mut s, "SELECT nextval('ts')").starts_with("42P01 "));
    run(
        &mut s,
        &[
            "CREATE TEMP SEQUENCE ta",
            "ALTER SEQUENCE ta RENAME TO tb",
            "SELECT nextval('tb')",
            "DISCARD TEMP",
        ],
    );
    assert!(err(&mut s, "SELECT nextval('tb')").starts_with("42P01 "));
    assert_eq!(
        one(&mut s, "INSERT INTO tt (v) VALUES (1) RETURNING id"),
        "1"
    );

    let addr = std::fs::read_to_string(dir.join("addr")).unwrap();
    let mut m = login(&addr, Some("made")).unwrap();
    run(
        &mut m,
        &[
            "CREATE TABLE tt (id serial, v int)",
            "INSERT INTO tt (v) VALUES (1), (2)",
            "ALTER SEQUENCE tt_id_seq RENAME TO ms",
        ],
    );
    assert_eq!(one(&mut m, "SELECT nextval('ms')"), "3");
    assert_eq!(
        one(&mut m, "INSERT INTO tt (v) VALUES (1) RETURNING id"),
        "4"
    );
    assert_eq!(default_of(&mut m, "tt", "id"), "nextval('ms'::regclass)");
    assert_eq!(one(&mut m, SEQUENCES), "ms");
    run(
        &mut m,
        &[
            "CREATE TABLE ti (id int NOT NULL, v int)",
            "ALTER TABLE ti ALTER id ADD GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME x START 7)",
            "CREATE VIEW vx AS SELECT last_value FROM x",
            "ALTER SEQUENCE x RENAME TO y",
            "CREATE SEQUENCE q",
            "CREATE TABLE two (a int DEFAULT nextval('q'), b text DEFAULT 'n' || nextval('q'), v int)",
            "ALTER SEQUENCE q RENAME TO r",
        ],
    );
    assert_eq!(
        one(&mut m, "INSERT INTO ti (v) VALUES (1) RETURNING id"),
        "7"
    );
    assert_eq!(one(&mut m, "SELECT last_value FROM vx"), "7");
    assert_eq!(
        one(&mut m, "SELECT pg_get_serial_sequence('ti', 'id')"),
        "public.y"
    );
    assert_eq!(
        one(&mut m, "INSERT INTO two (v) VALUES (1) RETURNING a, b"),
        "1|n2"
    );
    assert_eq!(one(&mut s, SEQUENCES), "tt_id_seq");
    // the other database's view reads its own sequence
    for c in [&mut s, &mut m] {
        run(
            c,
            &[
                "CREATE SEQUENCE both",
                "CREATE VIEW vb AS SELECT last_value FROM both",
            ],
        );
    }
    ok(&mut s, "ALTER SEQUENCE both RENAME TO mine");
    assert_eq!(one(&mut s, "SELECT last_value FROM vb"), "1");
    assert_eq!(one(&mut m, "SELECT last_value FROM vb"), "1");
    assert_eq!(
        one(&mut s, "INSERT INTO tt (v) VALUES (1) RETURNING id"),
        "2"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_transaction_takes_no_number_back() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let insert = "INSERT INTO t (v) VALUES (1) RETURNING id";
    ok(&mut s, "CREATE TABLE t (id serial, v int)");
    assert_eq!(one(&mut s, insert), "1");
    run(&mut s, &["BEGIN", "ALTER SEQUENCE t_id_seq RENAME TO s"]);
    assert_eq!(one(&mut s, insert), "2");
    ok(&mut s, "ROLLBACK");
    assert_eq!(one(&mut s, insert), "3");
    assert_eq!(one(&mut s, "SELECT currval('t_id_seq'), lastval()"), "3|3");
    // the old name taken again in the same transaction
    run(
        &mut s,
        &[
            "BEGIN",
            "ALTER SEQUENCE t_id_seq RENAME TO s",
            "CREATE SEQUENCE t_id_seq START 70",
        ],
    );
    assert_eq!(one(&mut s, "SELECT nextval('t_id_seq')"), "70");
    assert_eq!(one(&mut s, insert), "4");
    ok(&mut s, "COMMIT");
    assert_eq!(
        one(&mut s, "SELECT nextval('t_id_seq'), nextval('s')"),
        "71|5"
    );
    assert_eq!(
        one(&mut s, "SELECT currval('t_id_seq'), currval('s')"),
        "71|5"
    );
    run(&mut s, &["BEGIN", "ALTER SEQUENCE s RENAME TO s2"]);
    ok(&mut s, "ALTER SEQUENCE s2 RESTART WITH 1");
    ok(&mut s, "ROLLBACK");
    assert_eq!(one(&mut s, insert), "6");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn an_insert_beside_an_open_rename_waits_for_it() {
    let dir = unique_dir();
    let (mut child, mut a) = start(&dir);
    let addr = std::fs::read_to_string(dir.join("addr")).unwrap();
    ok(&mut a, "CREATE TABLE t (id serial, v int)");
    ok(&mut a, "INSERT INTO t (v) VALUES (1)");
    run(&mut a, &["BEGIN", "ALTER SEQUENCE t_id_seq RENAME TO s"]);
    let b = std::thread::spawn(move || {
        one(
            &mut connect(&addr),
            "INSERT INTO t (v) VALUES (2) RETURNING id",
        )
    });
    std::thread::sleep(Duration::from_millis(700));
    assert!(!b.is_finished());
    assert_eq!(
        one(&mut a, "INSERT INTO t (v) VALUES (3) RETURNING id"),
        "2"
    );
    ok(&mut a, "COMMIT");
    assert_eq!(b.join().unwrap(), "3");
    assert_eq!(
        one(
            &mut a,
            "SELECT string_agg(id::text, ',' ORDER BY id) FROM t"
        ),
        "1,2,3"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
