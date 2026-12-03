//! Stored text that names a sequence means the one it was made for.
//!
//! PostgreSQL keeps `nextval('q')` of a default, a view or a rule as the
//! sequence's OID. SPG kept the text and looked it up at each use: under
//! another search path the insert failed or drew from another schema's
//! sequence, a rename of one `q` renamed what meant the other, and a
//! session's temporary `q` hid the permanent one. Expected values are
//! PostgreSQL 18.6's for the same statements.

use std::net::TcpStream;

use crate::e2e_database_names_920::login;
use crate::e2e_drop_column_920::{across_restarts, err, one, reconnect, start};
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

fn run(s: &mut TcpStream, sqls: &[&str]) {
    for sql in sqls {
        ok(s, sql);
    }
}

fn answers(s: &mut TcpStream, pairs: &[(&str, &str)]) {
    for (sql, want) in pairs {
        assert_eq!(one(s, sql), *want, "{sql}");
    }
}

/// Each default of the database, as `pg_dump` reads it.
const DEFAULTS: &str = "SELECT string_agg(pg_get_expr(adbin, adrelid), ' ' \
                        ORDER BY adrelid, adnum) FROM pg_attrdef";

#[test]
fn a_default_draws_from_its_sequence_under_any_path() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    run(
        &mut s,
        &[
            "CREATE SCHEMA app",
            "SET search_path = app",
            "CREATE SEQUENCE q",
            "CREATE TABLE t (id int DEFAULT nextval('q'), v int)",
            "CREATE DOMAIN d AS int DEFAULT nextval('q')",
        ],
    );
    let domain = "SELECT domain_default FROM information_schema.domains WHERE domain_name = 'd'";
    let typdefault = "SELECT typdefault FROM pg_type WHERE typname = 'd'";
    answers(
        &mut s,
        &[
            (DEFAULTS, "nextval('q'::regclass)"),
            (domain, "nextval('q'::regclass)"),
            (typdefault, "nextval('q'::regclass)"),
        ],
    );
    run(
        &mut s,
        &[
            "RESET search_path",
            "CREATE TABLE dt (x app.d, v int)",
            "CREATE SEQUENCE qq",
            "CREATE TABLE c (a int DEFAULT nextval('QQ'), b bigint DEFAULT nextval(' qq '), \
             c int DEFAULT nextval('PUBLIC.QQ'), v int)",
            "CREATE SEQUENCE \"Mq\"",
            "CREATE TABLE cc (a int DEFAULT nextval('\"Mq\"'), \
             b text DEFAULT 'n' || nextval('public.\"Mq\"'), v int)",
            "CREATE TABLE tx (id int DEFAULT nextval('qq'::text), v int)",
        ],
    );
    let mut child = across_restarts(&dir, child, |s| {
        run(
            s,
            &[
                "ALTER SEQUENCE app.q RESTART",
                "ALTER SEQUENCE qq RESTART",
                "ALTER SEQUENCE \"Mq\" RESTART",
            ],
        );
        answers(
            s,
            &[
                ("INSERT INTO app.t (v) VALUES (2) RETURNING id", "1"),
                ("INSERT INTO dt (v) VALUES (2) RETURNING x", "2"),
                ("INSERT INTO c (v) VALUES (1) RETURNING a, b, c", "1|2|3"),
                ("INSERT INTO cc (v) VALUES (1) RETURNING a, b", "1|n2"),
                ("INSERT INTO tx (v) VALUES (1) RETURNING id", "4"),
                (
                    DEFAULTS,
                    "nextval('app.q'::regclass) nextval('qq'::regclass) nextval('qq'::regclass) \
                     nextval('qq'::regclass) nextval('\"Mq\"'::regclass) \
                     ('n'::text || nextval('\"Mq\"'::regclass)) nextval(('qq'::text)::regclass)",
                ),
                (domain, "nextval('app.q'::regclass)"),
                (typdefault, "nextval('app.q'::regclass)"),
                (
                    "SELECT count(*) FROM pg_depend WHERE classid = 'pg_attrdef'::regclass \
                     AND refobjid IN ('app.q'::regclass, 'qq'::regclass)",
                    "4",
                ),
            ],
        );
        assert!(err(s, "DROP SEQUENCE app.q").starts_with("2BP01 "));
    });
    let mut s = reconnect(&dir);
    ok(&mut s, "ALTER SEQUENCE qq RENAME TO qq2");
    assert_eq!(
        one(&mut s, "INSERT INTO c (v) VALUES (1) RETURNING a, b, c"),
        "5|6|7"
    );
    assert_eq!(
        err(&mut s, "INSERT INTO tx (v) VALUES (1)"),
        "42P01 relation \"qq\" does not exist"
    );
    ok(&mut s, "SET search_path = ''");
    assert_eq!(
        one(&mut s, DEFAULTS),
        "nextval('app.q'::regclass) nextval('public.qq2'::regclass) \
         nextval('public.qq2'::regclass) nextval('public.qq2'::regclass) \
         nextval('public.\"Mq\"'::regclass) \
         ('n'::text || nextval('public.\"Mq\"'::regclass)) nextval(('qq'::text)::regclass)"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_rename_leaves_another_schemas_sequence_of_the_name() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for schema in ["t1", "t2"] {
        run(
            &mut s,
            &[
                &format!("CREATE SCHEMA {schema}"),
                &format!("SET search_path = {schema}"),
                "CREATE SEQUENCE q",
                "CREATE TABLE t (id int DEFAULT nextval('q'), v int)",
                "CREATE VIEW w AS SELECT 'q'::regclass AS r",
                "CREATE DOMAIN d AS int DEFAULT nextval('q')",
                "CREATE TABLE dt (x d, v int)",
                "CREATE TABLE log (n bigint)",
                "CREATE TABLE src (a int)",
                &format!(
                    "CREATE RULE r AS ON INSERT TO src WHERE 'q'::regclass <> 0::oid DO ALSO \
                     INSERT INTO {schema}.log VALUES (nextval('q'))"
                ),
            ],
        );
    }
    run(
        &mut s,
        &["SET search_path = t1", "ALTER SEQUENCE q RENAME TO q2"],
    );
    answers(
        &mut s,
        &[
            ("INSERT INTO t2.t (v) VALUES (1) RETURNING id", "1"),
            ("INSERT INTO t1.t (v) VALUES (1) RETURNING id", "1"),
            ("INSERT INTO t2.dt (v) VALUES (1) RETURNING x", "2"),
            ("INSERT INTO t1.dt (v) VALUES (1) RETURNING x", "2"),
            ("SELECT * FROM t1.w", "q2"),
            ("SELECT * FROM t2.w", "t2.q"),
        ],
    );
    run(
        &mut s,
        &[
            "RESET search_path",
            "INSERT INTO t1.src VALUES (1)",
            "INSERT INTO t2.src VALUES (1)",
            "ALTER SEQUENCE t1.q2 RENAME TO q3",
        ],
    );
    answers(
        &mut s,
        &[
            ("SELECT n FROM t1.log", "3"),
            ("SELECT n FROM t2.log", "3"),
            ("INSERT INTO t1.t (v) VALUES (1) RETURNING id", "4"),
            ("INSERT INTO t1.dt (v) VALUES (1) RETURNING x", "5"),
            ("SELECT * FROM t1.w", "t1.q3"),
            (
                "SELECT string_agg(domain_default, ' ' ORDER BY domain_schema) \
                 FROM information_schema.domains WHERE domain_name = 'd'",
                "nextval('t1.q3'::regclass) nextval('t2.q'::regclass)",
            ),
        ],
    );
    run(
        &mut s,
        &[
            "CREATE SEQUENCE q",
            "CREATE TABLE p (id int DEFAULT nextval('q'), v int)",
            "ALTER SEQUENCE q RENAME TO pq",
        ],
    );
    answers(
        &mut s,
        &[
            ("INSERT INTO p (v) VALUES (1) RETURNING id", "1"),
            ("INSERT INTO t2.t (v) VALUES (1) RETURNING id", "4"),
            ("SELECT * FROM t2.w", "t2.q"),
            (
                DEFAULTS,
                "nextval('t1.q3'::regclass) nextval('t2.q'::regclass) nextval('pq'::regclass)",
            ),
        ],
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_temporary_sequence_hides_no_default_from_its_own() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let addr = std::fs::read_to_string(dir.join("addr")).unwrap();
    run(
        &mut s,
        &[
            "CREATE SEQUENCE s",
            "CREATE TABLE p (a int DEFAULT nextval('public.s'), v int)",
            "CREATE TABLE p2 (a int DEFAULT nextval('s'), v int)",
            "CREATE TABLE ser (id serial, v int)",
            "CREATE TEMP SEQUENCE s",
            "CREATE TEMP SEQUENCE ser_id_seq START 900",
            "CREATE TEMP TABLE tp (a int DEFAULT nextval('s'), b int DEFAULT nextval('public.s'), v int)",
        ],
    );
    let defaults = "SELECT string_agg(column_default, ' ' ORDER BY table_name, ordinal_position) \
                    FROM information_schema.columns WHERE table_name IN ('p', 'p2', 'tp')";
    answers(
        &mut s,
        &[
            (
                defaults,
                "nextval('public.s'::regclass) nextval('public.s'::regclass) \
                 nextval('s'::regclass) nextval('public.s'::regclass)",
            ),
            ("INSERT INTO ser (v) VALUES (1) RETURNING id", "1"),
            ("SELECT currval('public.ser_id_seq')", "1"),
        ],
    );
    ok(&mut s, "ALTER SEQUENCE public.ser_id_seq RESTART WITH 8");
    answers(
        &mut s,
        &[
            ("INSERT INTO ser (v) VALUES (1) RETURNING id", "8"),
            ("SELECT nextval('ser_id_seq')", "900"),
        ],
    );
    ok(&mut s, "ALTER SEQUENCE s RENAME TO z");
    answers(
        &mut s,
        &[
            ("INSERT INTO p (v) VALUES (1) RETURNING a", "1"),
            ("INSERT INTO p2 (v) VALUES (1) RETURNING a", "2"),
            ("INSERT INTO tp (v) VALUES (1) RETURNING a, b", "1|3"),
            (
                defaults,
                "nextval('s'::regclass) nextval('s'::regclass) \
                 nextval('z'::regclass) nextval('s'::regclass)",
            ),
        ],
    );
    run(
        &mut s,
        &[
            "ALTER SEQUENCE z RENAME TO s",
            "ALTER SEQUENCE public.s RESTART WITH 4",
            "ALTER SEQUENCE public.s RENAME TO s9",
        ],
    );
    answers(
        &mut s,
        &[
            ("INSERT INTO p (v) VALUES (1) RETURNING a", "4"),
            ("INSERT INTO p2 (v) VALUES (1) RETURNING a", "5"),
            ("INSERT INTO tp (v) VALUES (1) RETURNING a, b", "2|6"),
        ],
    );
    // another session's temporary table follows the permanent one, not
    // this session's temporary one
    let mut o = connect(&addr);
    run(
        &mut o,
        &[
            "CREATE TEMP SEQUENCE s START 500",
            "ALTER SEQUENCE s RENAME TO z",
            "ALTER SEQUENCE s9 RENAME TO s10",
            "ALTER SEQUENCE s10 RESTART WITH 70",
        ],
    );
    assert_eq!(
        one(&mut s, "INSERT INTO tp (v) VALUES (1) RETURNING a, b"),
        "3|70"
    );
    // nor one of the name in another database
    ok(&mut s, "CREATE DATABASE made");
    let mut m = login(&addr, Some("made")).unwrap();
    run(
        &mut m,
        &["CREATE SEQUENCE s10", "ALTER SEQUENCE s10 RENAME TO s11"],
    );
    ok(&mut s, "ALTER SEQUENCE s10 RESTART WITH 90");
    answers(
        &mut s,
        &[
            ("INSERT INTO p (v) VALUES (1) RETURNING a", "90"),
            ("INSERT INTO tp (v) VALUES (1) RETURNING a, b", "4|91"),
        ],
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn an_identity_column_keeps_its_sequence_among_those_it_owns() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let insert = "INSERT INTO t (v) VALUES (1) RETURNING id";
    run(
        &mut s,
        &[
            "CREATE TABLE t (id int GENERATED ALWAYS AS IDENTITY, v int)",
            "CREATE SEQUENCE a_q START 500 OWNED BY t.id",
        ],
    );
    assert_eq!(one(&mut s, insert), "1");
    run(
        &mut s,
        &[
            "ALTER SEQUENCE t_id_seq RENAME TO zz",
            // the name the column's sequence would have
            "CREATE SEQUENCE t_id_seq START 700 OWNED BY t.id",
        ],
    );
    let mut child = across_restarts(&dir, child, |s| {
        ok(s, "ALTER SEQUENCE zz RESTART WITH 2");
        answers(
            s,
            &[
                (insert, "2"),
                ("SELECT pg_get_serial_sequence('t', 'id')", "public.zz"),
            ],
        );
    });
    let mut s = reconnect(&dir);
    run(
        &mut s,
        &[
            "CREATE TABLE j (id int GENERATED ALWAYS AS IDENTITY, v int)",
            "ALTER TABLE j RENAME TO k",
            "CREATE SEQUENCE k_id_seq START 900 OWNED BY k.id",
        ],
    );
    assert_eq!(
        one(&mut s, "INSERT INTO k (v) VALUES (1) RETURNING id"),
        "1"
    );
    // one made before the column's own
    run(
        &mut s,
        &[
            "CREATE SEQUENCE e1 START 900",
            "CREATE TABLE m (id int GENERATED ALWAYS AS IDENTITY, v int)",
            "ALTER SEQUENCE e1 OWNED BY m.id",
            "CREATE SEQUENCE e2 START 900",
            "CREATE TABLE n (id int NOT NULL, v int)",
            "ALTER TABLE n ALTER id ADD GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME zn START 5)",
            "ALTER SEQUENCE e2 OWNED BY n.id",
        ],
    );
    answers(
        &mut s,
        &[
            ("INSERT INTO m (v) VALUES (1) RETURNING id", "1"),
            ("INSERT INTO n (v) VALUES (1) RETURNING id", "5"),
        ],
    );
    run(
        &mut s,
        &[
            "CREATE TABLE ix (a int)",
            "CREATE INDEX ixi ON ix (a)",
            "CREATE TYPE ct AS (a int)",
            "CREATE TYPE en AS ENUM ('a')",
            "CREATE MATERIALIZED VIEW mv AS SELECT 1 AS a",
            "CREATE SEQUENCE sx",
        ],
    );
    for taken in ["ixi", "ct", "mv"] {
        assert_eq!(
            err(&mut s, &format!("ALTER SEQUENCE sx RENAME TO {taken}")),
            format!("42P07 relation \"{taken}\" already exists")
        );
    }
    ok(&mut s, "ALTER SEQUENCE sx RENAME TO en");
    child.kill().unwrap();
    child.wait().unwrap();
}
