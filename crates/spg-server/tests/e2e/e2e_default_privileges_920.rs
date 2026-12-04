//! 9.2.0 — `ALTER DEFAULT PRIVILEGES` sets what a role's new objects start
//! with.
//!
//! It was a syntax error; the catalog had a place for defaults and
//! `pg_default_acl`, and no statement wrote them. Expected values are
//! PostgreSQL 18.6's for the same statements, with its role named as this
//! session's.

use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn new_objects_start_with_the_default_privileges() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    // owned by a role made before the others, so role order is the same as
    // where PostgreSQL's bootstrap superuser creates them
    ok(&mut s, "CREATE ROLE dr0 SUPERUSER");
    ok(&mut s, "SET ROLE dr0");
    let me = String::from("dr0");
    for sql in [
        "CREATE ROLE dr1",
        "CREATE ROLE dr2",
        "CREATE SCHEMA ds",
        "ALTER DEFAULT PRIVILEGES GRANT SELECT ON TABLES TO dr1",
        "ALTER DEFAULT PRIVILEGES IN SCHEMA ds GRANT INSERT, UPDATE ON TABLES TO dr2",
        "ALTER DEFAULT PRIVILEGES GRANT USAGE ON SEQUENCES TO dr1",
        "ALTER DEFAULT PRIVILEGES REVOKE EXECUTE ON FUNCTIONS FROM PUBLIC",
        "ALTER DEFAULT PRIVILEGES GRANT CREATE ON SCHEMAS TO dr2",
        "CREATE TABLE t1 (a int)",
        "CREATE TABLE ds.t2 (a int)",
        "CREATE SEQUENCE q1",
        "CREATE FUNCTION f1() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "CREATE SCHEMA ds2",
        "CREATE TABLE t3 (id serial)",
        "CREATE TABLE t4 (a int GENERATED ALWAYS AS IDENTITY)",
        "ALTER TABLE t1 ADD COLUMN b serial",
        "CREATE TABLE p (a int) PARTITION BY RANGE (a)",
        "CREATE TABLE p1 PARTITION OF p FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE c1 AS SELECT 1 AS a",
        "CREATE MATERIALIZED VIEW mv AS SELECT 1 AS a",
    ] {
        ok(&mut s, sql);
    }
    let want = |t: &str| t.replace("ME", &me);
    let expected = [
        (
            "SELECT relname, relacl FROM pg_class WHERE relname IN ('t1', 't2', 'q1', 't3_id_seq') ORDER BY 1",
            "q1|{ME=rwU/ME,dr1=U/ME}\nt1|{ME=arwdDxtm/ME,dr1=r/ME}\nt2|{ME=arwdDxtm/ME,dr1=r/ME,dr2=aw/ME}\nt3_id_seq|{ME=rwU/ME,dr1=U/ME}",
        ),
        (
            "SELECT string_agg(relname || '|' || relacl::text, ',' ORDER BY relname) FROM pg_class \
             WHERE relname IN ('p', 'p1', 'c1', 'mv')",
            "c1|{ME=arwdDxtm/ME,dr1=r/ME},mv|{ME=arwdDxtm/ME,dr1=r/ME},p|{ME=arwdDxtm/ME,dr1=r/ME},p1|{ME=arwdDxtm/ME,dr1=r/ME}",
        ),
        (
            "SELECT proacl FROM pg_proc WHERE proname = 'f1'",
            "{ME=X/ME}",
        ),
        (
            "SELECT nspacl FROM pg_namespace WHERE nspname = 'ds2'",
            "{ME=UC/ME,dr2=C/ME}",
        ),
        (
            "SELECT pg_get_userbyid(defaclrole), coalesce(defaclnamespace::regnamespace::text, '-'), \
             defaclobjtype, defaclacl FROM pg_default_acl ORDER BY 2, 3",
            "ME|-|S|{ME=rwU/ME,dr1=U/ME}\nME|-|f|{ME=X/ME}\nME|-|n|{ME=UC/ME,dr2=C/ME}\nME|-|r|{ME=arwdDxtm/ME,dr1=r/ME}\nME|ds|r|{dr2=aw/ME}",
        ),
    ];
    let child = across_restarts(&dir, child, |s| {
        for (sql, w) in &expected {
            assert_eq!(
                crate::e2e_table_locks_920::q(s, sql).unwrap().join("\n"),
                want(w),
                "{sql}"
            );
        }
    });
    let mut s = crate::e2e_drop_column_920::reconnect(&dir);
    ok(&mut s, "SET ROLE dr0");
    for sql in [
        "ALTER DEFAULT PRIVILEGES REVOKE USAGE ON SEQUENCES FROM dr1",
        "ALTER DEFAULT PRIVILEGES REVOKE SELECT ON TABLES FROM dr1",
        "ALTER DEFAULT PRIVILEGES GRANT EXECUTE ON FUNCTIONS TO PUBLIC",
        "ALTER DEFAULT PRIVILEGES GRANT SELECT ON TABLES TO dr1 WITH GRANT OPTION",
        "ALTER DEFAULT PRIVILEGES REVOKE GRANT OPTION FOR SELECT ON TABLES FROM dr1",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(defaclobjtype::text, '') FROM pg_default_acl WHERE defaclnamespace = 0"
        )
        .chars()
        .filter(|c| *c == 'f')
        .count(),
        0,
        "a default back to the built-in one is gone"
    );
    // a sequence keeps what it started with, made by CREATE TABLE or not
    assert_eq!(
        crate::e2e_table_locks_920::q(
            &mut s,
            "SELECT relname, relacl FROM pg_class WHERE relkind = 'S' AND relname <> 'q1' ORDER BY 1"
        )
        .unwrap()
        .join("\n"),
        want("t1_b_seq|{ME=rwU/ME,dr1=U/ME}\nt3_id_seq|{ME=rwU/ME,dr1=U/ME}\nt4_a_seq|{ME=rwU/ME,dr1=U/ME}")
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT defaclacl FROM pg_default_acl WHERE defaclobjtype = 'r' AND defaclnamespace = 0"
        ),
        want("{ME=arwdDxtm/ME,dr1=r/ME}")
    );
    for (sql, code) in [
        (
            "ALTER DEFAULT PRIVILEGES IN SCHEMA nosuch GRANT SELECT ON TABLES TO dr1",
            "3F000",
        ),
        (
            "ALTER DEFAULT PRIVILEGES GRANT SELECT ON TABLES TO nosuchrole",
            "42704",
        ),
        (
            "ALTER DEFAULT PRIVILEGES IN SCHEMA ds GRANT CREATE ON SCHEMAS TO dr1",
            "0LP01",
        ),
    ] {
        let e = err(&mut s, sql);
        assert!(e.starts_with(code), "{sql}: {e}");
    }
    // only a role that could become `dr1` changes its defaults
    ok(&mut s, "SET ROLE dr2");
    let e = err(
        &mut s,
        "ALTER DEFAULT PRIVILEGES FOR ROLE dr1 GRANT SELECT ON TABLES TO dr2",
    );
    assert!(e.starts_with("42501"), "{e}");
    ok(
        &mut s,
        "ALTER DEFAULT PRIVILEGES GRANT SELECT ON TABLES TO dr1",
    );
    ok(&mut s, "SET ROLE dr0");
    assert_eq!(
        one(
            &mut s,
            "SELECT defaclacl FROM pg_default_acl WHERE defaclrole = 'dr2'::regrole"
        ),
        "{dr1=r/dr2,dr2=arwdDxtm/dr2}",
        "kept in role order, as PostgreSQL keeps it"
    );
    // a schema's additions merge into role order; a merge that comes out as
    // the built-in default leaves no list at all
    for sql in [
        "CREATE SCHEMA dm",
        "CREATE SCHEMA de",
        "ALTER DEFAULT PRIVILEGES REVOKE SELECT ON TABLES FROM dr1",
        "ALTER DEFAULT PRIVILEGES GRANT SELECT ON TABLES TO dr2",
        "ALTER DEFAULT PRIVILEGES IN SCHEMA dm GRANT SELECT ON TABLES TO dr1",
        "CREATE TABLE dm.t5 (a int)",
        "ALTER DEFAULT PRIVILEGES REVOKE SELECT ON TABLES FROM dr2",
        "ALTER DEFAULT PRIVILEGES IN SCHEMA de GRANT SELECT ON TABLES TO dr0",
        "CREATE TABLE de.t6 (a int)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        crate::e2e_table_locks_920::q(
            &mut s,
            "SELECT relname, relacl FROM pg_class WHERE relname IN ('t5', 't6') ORDER BY 1"
        )
        .unwrap()
        .join("\n"),
        "t5|{dr0=arwdDxtm/dr0,dr1=r/dr0,dr2=r/dr0}\nt6|NULL"
    );
    let mut child = child;
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn dropping_a_schema_drops_the_default_privileges_set_in_it() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE dx1",
        "CREATE SCHEMA adp",
        "ALTER DEFAULT PRIVILEGES IN SCHEMA adp GRANT USAGE ON SEQUENCES TO PUBLIC",
        "ALTER DEFAULT PRIVILEGES IN SCHEMA adp GRANT SELECT ON TABLES TO PUBLIC",
        "ALTER DEFAULT PRIVILEGES IN SCHEMA adp GRANT EXECUTE ON FUNCTIONS TO dx1",
        "ALTER DEFAULT PRIVILEGES IN SCHEMA adp GRANT USAGE ON TYPES TO dx1",
        "ALTER DEFAULT PRIVILEGES GRANT SELECT ON TABLES TO dx1",
        "CREATE SEQUENCE adp.s1",
        "DROP SCHEMA adp CASCADE",
    ] {
        ok(&mut s, sql);
    }
    let left = "SELECT coalesce(defaclnamespace::regnamespace::text, '-') || '|' || defaclobjtype::text \
                FROM pg_default_acl ORDER BY 1";
    assert_eq!(
        one(&mut s, left),
        "-|r",
        "only the one for every schema stays"
    );
    // a schema made again under the name starts with no defaults of its own
    for sql in [
        "CREATE SCHEMA adp",
        "CREATE SEQUENCE adp.s2",
        "CREATE TABLE adp.t (a int)",
        "CREATE FUNCTION adp.f() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "CREATE TYPE adp.e AS ENUM ('a')",
    ] {
        ok(&mut s, sql);
    }
    let me = one(&mut s, "SELECT current_user");
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(one(s, left), "-|r");
        let acls = crate::e2e_table_locks_920::q(
            s,
            "SELECT relname || '|' || coalesce(relacl::text, 'NULL') FROM pg_class \
             WHERE relnamespace = 'adp'::regnamespace \
             UNION ALL SELECT proname || '|' || coalesce(proacl::text, 'NULL') FROM pg_proc \
             WHERE pronamespace = 'adp'::regnamespace \
             UNION ALL SELECT typname || '|' || coalesce(typacl::text, 'NULL') FROM pg_type \
             WHERE typnamespace = 'adp'::regnamespace AND typname = 'e' ORDER BY 1",
        )
        .unwrap()
        .join("\n");
        assert_eq!(
            acls,
            format!("e|NULL\nf|NULL\ns2|NULL\nt|{{{me}=arwdDxtm/{me},dx1=r/{me}}}")
        );
    });
    child.kill().unwrap();
    child.wait().unwrap();
}
