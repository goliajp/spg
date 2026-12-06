//! 9.2.0 — `ALTER SCHEMA s RENAME TO s2` renames a schema that holds
//! objects, and everything in it goes along, as on PostgreSQL.
//!
//! A schema holding a relation, function or type was refused outright.
//! Tables, sequences, views, types, functions, triggers, indexes,
//! statistics objects, inheritance, comments, grants and constraints now
//! follow the name, and so do the defaults, views and columns elsewhere
//! that name them. A function's body is text and keeps naming the old
//! schema, as on PostgreSQL. Expected values are PostgreSQL 18.6's for the
//! same statements.

use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_renamed_schema_takes_its_objects_along() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE TABLE s.p (id serial PRIMARY KEY, v int CHECK (v > 0))",
        "CREATE TABLE s.c (pid int REFERENCES s.p, n int)",
        "CREATE SEQUENCE s.q",
        "ALTER TABLE s.c ALTER n SET DEFAULT nextval('s.q')",
        "CREATE VIEW s.v AS SELECT pp.id, cc.n FROM s.p pp JOIN s.c cc ON cc.pid = pp.id",
        "CREATE TYPE s.mood AS ENUM ('a', 'b')",
        "CREATE TABLE public.u (m s.mood)",
        "CREATE FUNCTION s.f(int) RETURNS int LANGUAGE sql AS 'SELECT $1 + 1'",
        "CREATE FUNCTION s.tf() RETURNS trigger LANGUAGE plpgsql AS \
         $$BEGIN NEW.n := NEW.n * 10; RETURN NEW; END$$",
        "CREATE TRIGGER tg BEFORE INSERT ON s.c FOR EACH ROW EXECUTE FUNCTION s.tf()",
        "CREATE INDEX ci ON s.c (n)",
        "CREATE STATISTICS s.sx ON pid, n FROM s.c",
        "CREATE TABLE s.kid (x int) INHERITS (s.p)",
        "COMMENT ON TABLE s.p IS 'parent'",
        "GRANT USAGE ON SCHEMA s TO PUBLIC",
        "ALTER SCHEMA s RENAME TO s2",
        "INSERT INTO s2.p (v) VALUES (1)",
        "INSERT INTO s2.c (pid) VALUES (1)",
    ] {
        ok(&mut s, sql);
    }
    let check = |s: &mut std::net::TcpStream| {
        assert_eq!(ok(s, "SELECT pid, n FROM s2.c"), ["1|10"]);
        assert_eq!(ok(s, "SELECT id, n FROM s2.v"), ["1|10"]);
        assert_eq!(
            ok(
                s,
                "SELECT table_name, column_name, column_default FROM information_schema.columns \
                 WHERE table_schema = 's2' AND table_name IN ('p', 'c') ORDER BY 1, 2"
            ),
            [
                "c|n|nextval('s2.q'::regclass)",
                "c|pid|NULL",
                "p|id|nextval('s2.p_id_seq'::regclass)",
                "p|v|NULL",
            ]
        );
        assert_eq!(
            one(s, "SELECT pg_get_serial_sequence('s2.p', 'id')"),
            "s2.p_id_seq"
        );
        assert_eq!(
            one(
                s,
                "SELECT 'a'::s2.mood || '|' || format_type(atttypid, NULL) FROM pg_attribute \
                 WHERE attrelid = 'u'::regclass AND attname = 'm'"
            ),
            "a|s2.mood"
        );
        assert_eq!(one(s, "SELECT s2.f(1)"), "2");
        assert_eq!(
            ok(
                s,
                "SELECT tgrelid::regclass, tgfoid::regproc FROM pg_trigger WHERE tgname = 'tg'"
            ),
            ["s2.c|s2.tf"]
        );
        assert_eq!(
            one(
                s,
                "SELECT indexrelid::regclass FROM pg_index WHERE indrelid = 's2.c'::regclass"
            ),
            "s2.ci"
        );
        assert_eq!(
            ok(
                s,
                "SELECT stxname, stxnamespace::regnamespace FROM pg_statistic_ext"
            ),
            ["sx|s2"]
        );
        assert_eq!(
            ok(
                s,
                "SELECT inhrelid::regclass, inhparent::regclass FROM pg_inherits"
            ),
            ["s2.kid|s2.p"]
        );
        assert_eq!(one(s, "SELECT obj_description('s2.p'::regclass)"), "parent");
        assert_eq!(
            ok(
                s,
                "SELECT nspname, nspacl::text LIKE '%,=U/%' FROM pg_namespace \
                 WHERE nspname LIKE 's%' ORDER BY 1"
            ),
            ["s2|t"]
        );
        assert_eq!(
            ok(
                s,
                "SELECT conname, conrelid::regclass, confrelid::regclass FROM pg_constraint \
                 WHERE connamespace = 's2'::regnamespace ORDER BY 1, 2"
            ),
            [
                "c_pid_fkey|s2.c|s2.p",
                "p_id_not_null|s2.p|-",
                "p_id_not_null|s2.kid|-",
                "p_pkey|s2.p|-",
                "p_v_check|s2.p|-",
                "p_v_check|s2.kid|-",
            ]
        );
        assert_eq!(
            one(
                s,
                "SELECT count(*) FROM pg_class WHERE relnamespace = 's2'::regnamespace"
            ),
            "8"
        );
    };
    let mut child = across_restarts(&dir, child, check);
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A rename rolls back with its transaction, the old name is free for a new
/// schema afterwards, and the refusals are PostgreSQL's.
#[test]
fn a_schema_rename_is_transactional_and_checked() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE TABLE s.p (id serial, v int)",
        "CREATE SEQUENCE s.q",
        "CREATE TABLE s.c (n int DEFAULT nextval('s.q'))",
        "CREATE FUNCTION s.f(int) RETURNS int LANGUAGE sql AS 'SELECT $1'",
        "CREATE TYPE s.mood AS ENUM ('a')",
        "BEGIN",
        "ALTER SCHEMA s RENAME TO s2",
        "ROLLBACK",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "SELECT nspname FROM pg_namespace WHERE nspname IN ('s', 's2')"
        ),
        ["s"]
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT column_default FROM information_schema.columns WHERE table_name = 'c'"
        ),
        "nextval('s.q'::regclass)"
    );
    assert_eq!(ok(&mut s, "SELECT s.f(1), 'a'::s.mood"), ["1|a"]);
    for sql in [
        "INSERT INTO s.p (v) VALUES (1)",
        "ALTER SCHEMA s RENAME TO s2",
        "INSERT INTO s2.p (v) VALUES (2)",
        "INSERT INTO s2.c DEFAULT VALUES",
        "CREATE SCHEMA s",
        "CREATE TABLE s.p (z int)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(&mut s, "SELECT id, v FROM s2.p ORDER BY v"),
        ["1|1", "2|2"]
    );
    assert_eq!(one(&mut s, "SELECT n FROM s2.c"), "1");
    assert_eq!(one(&mut s, "SELECT count(*) FROM s.p"), "0");
    for (sql, want) in [
        (
            "ALTER SCHEMA s2 RENAME TO s",
            "42P06 schema \"s\" already exists",
        ),
        (
            "ALTER SCHEMA nosuch RENAME TO x",
            "3F000 schema \"nosuch\" does not exist",
        ),
        (
            "ALTER SCHEMA s2 RENAME TO pg_x",
            "42939 unacceptable schema name \"pg_x\"",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

/// Default privileges, a materialized view, an aggregate, a collation and a
/// text search configuration go along too.
#[test]
fn a_renamed_schema_takes_its_other_objects_along() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE TABLE s.t (a int)",
        "INSERT INTO s.t VALUES (1), (2)",
        "ALTER DEFAULT PRIVILEGES IN SCHEMA s GRANT SELECT ON TABLES TO PUBLIC",
        "CREATE MATERIALIZED VIEW s.mv AS SELECT a FROM s.t",
        "CREATE FUNCTION s.acc(int, int) RETURNS int LANGUAGE sql AS 'SELECT $1 + $2'",
        "CREATE AGGREGATE s.mysum(int) (sfunc = s.acc, stype = int, initcond = '0')",
        "CREATE COLLATION s.c1 (provider = icu, locale = 'und')",
        "CREATE TEXT SEARCH CONFIGURATION s.cfg (COPY = english)",
        "ALTER SCHEMA s RENAME TO s2",
        "REFRESH MATERIALIZED VIEW s2.mv",
    ] {
        ok(&mut s, sql);
    }
    let check = |s: &mut std::net::TcpStream| {
        assert_eq!(
            ok(
                s,
                "SELECT defaclnamespace::regnamespace, defaclobjtype FROM pg_default_acl"
            ),
            ["s2|r"]
        );
        assert_eq!(one(s, "SELECT count(*) FROM s2.mv"), "2");
        assert_eq!(
            one(s, "SELECT s2.mysum(x) FROM generate_series(1, 2) x"),
            "3"
        );
        assert_eq!(
            ok(
                s,
                "SELECT collname, collnamespace::regnamespace FROM pg_collation WHERE collname = 'c1'"
            ),
            ["c1|s2"]
        );
        assert_eq!(
            ok(
                s,
                "SELECT cfgname, cfgnamespace::regnamespace FROM pg_ts_config WHERE cfgname = 'cfg'"
            ),
            ["cfg|s2"]
        );
        assert_eq!(
            ok(
                s,
                "SELECT relname, relkind FROM pg_class WHERE relnamespace = 's2'::regnamespace \
                 AND relkind IN ('r', 'm') ORDER BY 1"
            ),
            ["mv|m", "t|r"]
        );
    };
    let mut child = across_restarts(&dir, child, check);
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A renamed schema's tables keep their statistics, and a default naming a
/// sequence in another schema keeps naming it.
#[test]
fn a_renamed_schema_leaves_other_schemas_alone() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE SCHEMA x",
        "CREATE SEQUENCE pq",
        "CREATE SEQUENCE x.xq",
        "CREATE TABLE s.p (id int, a int DEFAULT nextval('pq'), b int DEFAULT nextval('x.xq'))",
        "INSERT INTO s.p (id) VALUES (1), (2)",
        "ALTER SCHEMA s RENAME TO s2",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "SELECT relname, n_tup_ins FROM pg_stat_user_tables WHERE schemaname = 's2'"
        ),
        ["p|2"]
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT column_name, column_default FROM information_schema.columns \
             WHERE table_name = 'p' ORDER BY 1"
        ),
        [
            "a|nextval('pq'::regclass)",
            "b|nextval('x.xq'::regclass)",
            "id|NULL",
        ]
    );
    ok(&mut s, "INSERT INTO s2.p (id) VALUES (3)");
    assert_eq!(
        ok(&mut s, "SELECT id, a, b FROM s2.p ORDER BY id"),
        ["1|1|1", "2|2|2", "3|3|3"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
#[test]
fn views_in_a_created_database_follow_a_renamed_schema_and_table() {
    let dir = unique_dir();
    let (child, mut bootstrap) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut bootstrap, "CREATE DATABASE renamed_views");
    let addr = std::fs::read_to_string(dir.join("addr")).unwrap();
    let mut session = crate::e2e_database_listing_900::open(&addr, "renamed_views");
    for sql in [
        "CREATE SCHEMA before_move",
        "CREATE TABLE before_move.t(id int, v int)",
        "INSERT INTO before_move.t VALUES (1,1)",
        "CREATE FUNCTION before_move.f(int) RETURNS int LANGUAGE sql AS 'SELECT $1 + 1'",
        "CREATE VIEW before_move.v1 AS SELECT id FROM before_move.t",
        "CREATE VIEW before_move.v2 AS SELECT t.id FROM before_move.t",
        "CREATE VIEW before_move.v3 AS SELECT before_move.f(v) AS fv FROM before_move.t",
        "CREATE VIEW public.v4 AS SELECT id FROM before_move.t",
        "CREATE VIEW before_move.v5 AS SELECT x.id FROM before_move.t x WHERE EXISTS          (SELECT before_move.f(y.v) FROM before_move.t y WHERE y.id = x.id)",
        "ALTER SCHEMA before_move RENAME TO after_move",
        "ALTER TABLE after_move.t RENAME TO renamed",
        "CREATE SCHEMA destination",
        "ALTER TABLE after_move.renamed SET SCHEMA destination",
    ] {
        ok(&mut session, sql);
    }
    assert_eq!(one(&mut session, "SELECT * FROM after_move.v1"), "1");
    assert_eq!(one(&mut session, "SELECT * FROM after_move.v2"), "1");
    assert_eq!(one(&mut session, "SELECT * FROM after_move.v3"), "2");
    assert_eq!(one(&mut session, "SELECT * FROM public.v4"), "1");
    assert_eq!(one(&mut session, "SELECT * FROM after_move.v5"), "1");
    assert_eq!(
        one(
            &mut session,
            "SELECT count(*) FROM pg_views WHERE viewname IN              ('v1','v2','v3','v4','v5') AND definition LIKE '%destination.renamed%'"
        ),
        "5"
    );
}
