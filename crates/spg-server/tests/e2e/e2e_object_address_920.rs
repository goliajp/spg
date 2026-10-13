//! 9.2.0 — `pg_describe_object`, `pg_identify_object`,
//! `pg_identify_object_as_address` and `pg_get_object_address` answer for
//! the objects SPG keeps: relations and their columns, routines, types,
//! schemas, constraints, triggers, column defaults, rules, roles,
//! databases, extensions, languages, access methods and collations. SPG
//! answered NULL to every one, so a tool reading `pg_depend` could name
//! nothing it found. Expected values are PostgreSQL 18.6's.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn an_address_names_its_object() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s",
        "CREATE TABLE s.t (a int PRIMARY KEY CHECK (a > 0), b text DEFAULT 'x')",
        "CREATE TABLE u (k int REFERENCES s.t (a))",
        "CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$",
        "CREATE TRIGGER tg BEFORE INSERT ON s.t FOR EACH ROW EXECUTE FUNCTION tf()",
        "CREATE PROCEDURE pr(x int) LANGUAGE sql AS 'SELECT 1'",
        "CREATE AGGREGATE ag(int) (sfunc = int4pl, stype = int)",
        "CREATE ROLE rr",
        "CREATE RULE rl AS ON UPDATE TO s.t DO INSTEAD NOTHING",
        "CREATE VIEW vw AS SELECT 1 AS x",
        "CREATE TYPE cmp AS (q int)",
        "CREATE DOMAIN dd AS int CHECK (VALUE > 0)",
        "CREATE SEQUENCE sq",
        "CREATE FUNCTION f(x int) RETURNS int LANGUAGE sql AS 'SELECT x'",
    ] {
        ok(&mut s, sql);
    }
    let addressed = |what: &str| {
        format!(
            "WITH o(c, i, n) AS ({what}) SELECT pg_describe_object(c, i, n) || '|' || \
             (pg_identify_object(c, i, n)).type || '|' || coalesce((pg_identify_object(c, i, n)).schema, '') \
             || '|' || coalesce((pg_identify_object(c, i, n)).name, '') || '|' || \
             (pg_identify_object(c, i, n)).identity FROM o"
        )
    };
    for (what, want) in [
        (
            "SELECT 'pg_class'::regclass, 's.t'::regclass::oid, 0",
            "table s.t|table|s|t|s.t",
        ),
        (
            "SELECT 'pg_class'::regclass, 's.t'::regclass::oid, 2",
            "column b of table s.t|table column|s|t|s.t.b",
        ),
        (
            "SELECT 'pg_class'::regclass, 'vw'::regclass::oid, 1",
            "column x of view vw|view column|public|vw|public.vw.x",
        ),
        (
            "SELECT 'pg_class'::regclass, 'sq'::regclass::oid, 0",
            "sequence sq|sequence|public|sq|public.sq",
        ),
        (
            "SELECT 'pg_class'::regclass, 's.t_pkey'::regclass::oid, 0",
            "index s.t_pkey|index|s|t_pkey|s.t_pkey",
        ),
        (
            "SELECT 'pg_class'::regclass, 'cmp'::regclass::oid, 0",
            "composite type cmp|composite type|public|cmp|public.cmp",
        ),
        (
            "SELECT 'pg_proc'::regclass, 'f(int)'::regprocedure::oid, 0",
            "function f(integer)|function|public||public.f(integer)",
        ),
        (
            "SELECT 'pg_proc'::regclass, 'pr(int)'::regprocedure::oid, 0",
            "function pr(integer)|procedure|public||public.pr(integer)",
        ),
        (
            "SELECT 'pg_proc'::regclass, 'ag(int)'::regprocedure::oid, 0",
            "function ag(integer)|aggregate|public||public.ag(integer)",
        ),
        (
            "SELECT 'pg_proc'::regclass, 'lower(text)'::regprocedure::oid, 0",
            "function lower(text)|function|pg_catalog||pg_catalog.lower(pg_catalog.text)",
        ),
        (
            "SELECT 'pg_type'::regclass, 'int4'::regtype::oid, 0",
            "type integer|type|pg_catalog|int4|integer",
        ),
        (
            "SELECT 'pg_type'::regclass, '_int4'::regtype::oid, 0",
            "type integer[]|type|pg_catalog|_int4|integer[]",
        ),
        (
            "SELECT 'pg_type'::regclass, 'dd'::regtype::oid, 0",
            "type dd|type|public|dd|public.dd",
        ),
        (
            "SELECT 'pg_namespace'::regclass, 's'::regnamespace::oid, 0",
            "schema s|schema||s|s",
        ),
        (
            "SELECT 'pg_authid'::regclass, 'rr'::regrole::oid, 0",
            "role rr|role||rr|rr",
        ),
        (
            "SELECT 'pg_constraint'::regclass, oid, 0 FROM pg_constraint WHERE conname = 't_a_check'",
            "constraint t_a_check on table s.t|table constraint|s||t_a_check on s.t",
        ),
        (
            "SELECT 'pg_constraint'::regclass, oid, 0 FROM pg_constraint WHERE conname = 'dd_check'",
            "constraint dd_check|domain constraint|public||dd_check on public.dd",
        ),
        (
            "SELECT 'pg_trigger'::regclass, oid, 0 FROM pg_trigger WHERE tgname = 'tg'",
            "trigger tg on table s.t|trigger|||tg on s.t",
        ),
        (
            "SELECT 'pg_attrdef'::regclass, oid, 0 FROM pg_attrdef WHERE adrelid = 's.t'::regclass",
            "default value for column b of table s.t|default value|||for s.t.b",
        ),
        (
            "SELECT 'pg_rewrite'::regclass, oid, 0 FROM pg_rewrite WHERE rulename = 'rl'",
            "rule rl on table s.t|rule|||rl on s.t",
        ),
        (
            "SELECT 'pg_language'::regclass, oid, 0 FROM pg_language WHERE lanname = 'plpgsql'",
            "language plpgsql|language||plpgsql|plpgsql",
        ),
        (
            "SELECT 'pg_am'::regclass, oid, 0 FROM pg_am WHERE amname = 'btree'",
            "access method btree|access method||btree|btree",
        ),
        (
            "SELECT 'pg_collation'::regclass, oid, 0 FROM pg_collation WHERE collname = 'C'",
            "collation \"C\"|collation|pg_catalog|\"C\"|pg_catalog.\"C\"",
        ),
    ] {
        assert_eq!(
            rows(&mut s, &addressed(what)),
            format!("{want}\n"),
            "{what}"
        );
    }
    for (sql, want) in [
        (
            "SELECT * FROM pg_identify_object_as_address('pg_class'::regclass, 's.t'::regclass, 0)",
            "table|{s,t}|{}\n",
        ),
        (
            "SELECT * FROM pg_identify_object_as_address('pg_proc'::regclass, 'f(int)'::regprocedure, 0)",
            "function|{public,f}|{integer}\n",
        ),
        (
            "SELECT classid::regclass, objid = 's.t'::regclass, objsubid FROM pg_get_object_address('table', '{s,t}', '{}')",
            "pg_class|t|0\n",
        ),
        (
            "SELECT objid = 'f(int)'::regprocedure FROM pg_get_object_address('function', '{public,f}', '{integer}')",
            "t\n",
        ),
        ("SELECT pg_describe_object(0, 0, 0) IS NULL", "t\n"),
        (
            "SELECT pg_describe_object('pg_class'::regclass, 999999, 0) IS NULL",
            "t\n",
        ),
        // nothing at the address: its kind alone
        (
            "SELECT (pg_identify_object(1259, 1, 2)).type, (pg_identify_object_as_address(1255, 1, 0)).type",
            "relation|routine\n",
        ),
        (
            "SELECT count(pg_identify_object(1255, 1, NULL)), count(pg_identify_object(1255, 1, 0))",
            "0|1\n",
        ),
        // the relations the server provides
        (
            "SELECT pg_describe_object(1259, 'pg_class'::regclass, 2), (pg_identify_object(1259, 'pg_class'::regclass, 2)).identity",
            "column relname of table pg_class|pg_catalog.pg_class.relname\n",
        ),
        (
            "SELECT pg_describe_object(1259, 'information_schema.tables'::regclass, 0), (pg_identify_object(1259, 'pg_tables'::regclass, 1)).type",
            "view information_schema.tables|view column\n",
        ),
        (
            "SELECT (pg_identify_object(1259, 'pg_class'::regclass, 99)).type",
            "table column\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    // a refusal the function raises has no position
    for (sql, code) in [
        ("SELECT pg_identify_object(2609, 1, 0)", "XX000"),
        (
            "SELECT pg_get_object_address('table', ARRAY['nosuch'], ARRAY[]::text[])",
            "42P01",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        assert_eq!(field(&e.body, b'P'), None, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
