//! 9.2.0 — a database's schemas, functions, aggregates and types are its
//! own across restarts, as on PostgreSQL 18.6: two databases each hold a
//! schema `sa` with a domain, an enum, a function, an aggregate and a
//! table of the same names, and each answers with its own after the log
//! is replayed and after a checkpoint. A trigger on a table outside the
//! datadir's own database fires. Expected values are PostgreSQL's for the
//! same statements.

use crate::e2e_database_listing_900::open;
use crate::e2e_drop_column_920::{across_restarts, err, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const MADE_HERE: [&str; 9] = [
    "CREATE ROLE ro LOGIN",
    "CREATE SCHEMA sa",
    "CREATE DOMAIN sa.pos AS int CHECK (VALUE > 0)",
    "CREATE TYPE sa.mood AS ENUM ('sad', 'ok')",
    "CREATE FUNCTION sa.dbl(int) RETURNS int LANGUAGE sql AS 'select $1 * 2'",
    "CREATE AGGREGATE sa.mysum(int) (sfunc = int4pl, stype = int, initcond = '0')",
    "CREATE SEQUENCE sa.s",
    "CREATE TABLE sa.t (id int DEFAULT nextval('sa.s'), a sa.pos, m sa.mood)",
    "INSERT INTO sa.t (a, m) VALUES (1, 'ok')",
];

const MADE_IN_R: [&str; 17] = [
    "CREATE SCHEMA sa",
    "CREATE DOMAIN sa.pos AS int CHECK (VALUE > 10)",
    "CREATE TYPE sa.mood AS ENUM ('happy', 'glad')",
    "CREATE TYPE sa.pair AS (x int, y text)",
    "CREATE FUNCTION sa.dbl(int) RETURNS int LANGUAGE sql AS 'select $1 * 3'",
    "CREATE AGGREGATE sa.mysum(int) (sfunc = int4pl, stype = int, initcond = '100')",
    "CREATE SEQUENCE sa.s START 50",
    "CREATE TABLE sa.t (id int DEFAULT nextval('sa.s'), a sa.pos, m sa.mood, p sa.pair)",
    "CREATE FUNCTION sa.tg() RETURNS trigger LANGUAGE plpgsql AS $$ begin new.a := new.a + 1; return new; end $$",
    "CREATE TRIGGER t_tg BEFORE INSERT ON sa.t FOR EACH ROW EXECUTE FUNCTION sa.tg()",
    "INSERT INTO sa.t (a, m, p) VALUES (11, 'happy', '(1,x)'), (12, 'glad', '(2,y)')",
    "CREATE VIEW sa.v AS SELECT sa.dbl(a) AS d, m FROM sa.t",
    "GRANT USAGE ON SCHEMA sa TO ro",
    "GRANT SELECT ON sa.t TO ro",
    "COMMENT ON SCHEMA sa IS 'r schema'",
    "COMMENT ON FUNCTION sa.dbl(int) IS 'r dbl'",
    "COMMENT ON TYPE sa.mood IS 'r mood'",
];

#[test]
fn each_database_keeps_its_own_objects_across_restarts() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in MADE_HERE.iter().chain(&["CREATE DATABASE r"]) {
        ok(&mut s, sql);
    }
    // a restarted server listens on another port
    let addr = || std::fs::read_to_string(dir.join("addr")).unwrap();
    let mut r = open(&addr(), "r");
    for sql in MADE_IN_R {
        ok(&mut r, sql);
    }
    let check = |s: &mut std::net::TcpStream| {
        for (sql, want) in [
            ("SELECT id, a, m FROM sa.t ORDER BY id", &["1|1|ok"][..]),
            ("SELECT sa.dbl(2), (SELECT sa.mysum(a) FROM sa.t)", &["4|1"]),
            (
                "SELECT nspname FROM pg_namespace WHERE nspname = 'sa'",
                &["sa"],
            ),
            (
                "SELECT count(*) FROM pg_proc WHERE proname IN ('dbl', 'mysum', 'tg')",
                &["2"],
            ),
            (
                "SELECT typname FROM pg_type WHERE typname IN ('pos', 'mood', 'pair') ORDER BY 1",
                &["mood", "pos"],
            ),
        ] {
            assert_eq!(ok(s, sql), want, "{sql}");
        }
        let mut r = open(&addr(), "r");
        for (sql, want) in [
            (
                "SELECT id, a, m, p FROM sa.t ORDER BY id",
                &["50|12|happy|(1,x)", "51|13|glad|(2,y)"][..],
            ),
            ("SELECT * FROM sa.v ORDER BY d", &["36|happy", "39|glad"]),
            (
                "SELECT sa.dbl(2), (SELECT sa.mysum(a) FROM sa.t)",
                &["6|125"],
            ),
            (
                "SELECT has_schema_privilege('ro', 'sa', 'usage'), has_table_privilege('ro', 'sa.t', 'select')",
                &["t|t"],
            ),
            (
                "SELECT obj_description('sa'::regnamespace, 'pg_namespace'), \
                 obj_description('sa.dbl(int)'::regprocedure, 'pg_proc'), \
                 obj_description('sa.mood'::regtype, 'pg_type')",
                &["r schema|r dbl|r mood"],
            ),
            (
                "SELECT count(*) FROM pg_proc WHERE proname IN ('dbl', 'mysum', 'tg')",
                &["3"],
            ),
            (
                "SELECT typname FROM pg_type WHERE typname IN ('pos', 'mood', 'pair') ORDER BY 1",
                &["mood", "pair", "pos"],
            ),
        ] {
            assert_eq!(ok(&mut r, sql), want, "{sql}");
        }
    };
    let mut child = across_restarts(&dir, child, check);
    let mut r = open(&addr(), "r");
    ok(&mut r, "INSERT INTO sa.t (a, m) VALUES (20, 'glad')");
    assert_eq!(
        err(&mut r, "INSERT INTO sa.t (a, m) VALUES (5, 'glad')"),
        "23514 value for domain sa.pos violates check constraint \"pos_check\""
    );
    assert_eq!(
        ok(&mut r, "SELECT id, a FROM sa.t ORDER BY id"),
        ["50|12", "51|13", "52|21"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
