//! 9.2.0 — `GRANT … ON ALL <kind> IN SCHEMA a, b` reaches what is in those
//! schemas, and only that.
//!
//! The schema was parsed and thrown away: ALL TABLES granted on every table
//! in every schema and missed the views; ALL SEQUENCES and ALL FUNCTIONS
//! did nothing; a missing schema and a privilege a sequence cannot hold
//! were accepted, and two schemas were a syntax error. Expected values are
//! PostgreSQL 18.6's for the same statements, with its bootstrap role named
//! as this server's.

use std::net::TcpStream;

use crate::e2e_drop_column_920::{err, start};
use crate::e2e_table_locks_920::{ok, q, unique_dir};

fn rows(s: &mut TcpStream, sql: &str) -> String {
    q(s, sql).unwrap().join("\n")
}

const RELS: &str = "SELECT n.nspname || '.' || relname || '=' || coalesce(relacl::text, 'NULL') \
                    FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace ";

#[test]
fn a_grant_on_all_in_a_schema_reaches_that_schema() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let me = crate::e2e_drop_column_920::one(&mut s, "SELECT current_user");
    let mine = |t: &str| t.replace("ME", &me);
    for sql in [
        "CREATE ROLE am1",
        "CREATE SCHEMA ma",
        "CREATE SCHEMA mb",
        "CREATE TABLE ma.t1 (a int)",
        "CREATE TABLE mb.t2 (a int)",
        "CREATE TABLE t3 (a int)",
        "CREATE VIEW ma.v1 AS SELECT 1 AS a",
        "CREATE MATERIALIZED VIEW ma.mv AS SELECT 1 AS a",
        "CREATE SEQUENCE ma.s1",
        "CREATE SEQUENCE mb.s2",
        "CREATE TABLE ma.ser (id serial)",
        "CREATE FUNCTION ma.f1() RETURNS int LANGUAGE sql AS 'select 1'",
        "CREATE FUNCTION mb.f2() RETURNS int LANGUAGE sql AS 'select 1'",
        "GRANT SELECT ON ALL TABLES IN SCHEMA ma TO am1",
    ] {
        ok(&mut s, sql);
    }
    let tables = format!(
        "{RELS}WHERE nspname IN ('ma','mb','public') \
         AND relname IN ('t1','t2','t3','v1','mv','s1','s2','ser','ser_id_seq') ORDER BY 1"
    );
    assert_eq!(
        rows(&mut s, &tables),
        mine(
            "ma.mv={ME=arwdDxtm/ME,am1=r/ME}\nma.s1=NULL\nma.ser={ME=arwdDxtm/ME,am1=r/ME}\n\
             ma.ser_id_seq=NULL\nma.t1={ME=arwdDxtm/ME,am1=r/ME}\nma.v1={ME=arwdDxtm/ME,am1=r/ME}\n\
             mb.s2=NULL\nmb.t2=NULL\npublic.t3=NULL"
        )
    );
    for sql in [
        "GRANT USAGE ON ALL SEQUENCES IN SCHEMA ma TO am1",
        "GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA ma TO am1",
        "REVOKE EXECUTE ON ALL ROUTINES IN SCHEMA ma FROM PUBLIC",
        "GRANT EXECUTE ON ALL PROCEDURES IN SCHEMA mb TO am1",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        rows(
            &mut s,
            &format!("{RELS}WHERE nspname IN ('ma','mb') AND relkind = 'S' ORDER BY 1")
        ),
        mine("ma.s1={ME=rwU/ME,am1=U/ME}\nma.ser_id_seq={ME=rwU/ME,am1=U/ME}\nmb.s2=NULL")
    );
    assert_eq!(
        rows(
            &mut s,
            "SELECT n.nspname || '.' || proname || '=' || coalesce(proacl::text, 'NULL') \
             FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
             WHERE nspname IN ('ma','mb') ORDER BY 1"
        ),
        mine("ma.f1={ME=X/ME,am1=X/ME}\nmb.f2=NULL")
    );
    for (sql, code) in [
        (
            "GRANT SELECT ON ALL TABLES IN SCHEMA nosuch TO am1",
            "3F000",
        ),
        ("GRANT INSERT ON ALL SEQUENCES IN SCHEMA ma TO am1", "0LP01"),
    ] {
        let e = err(&mut s, sql);
        assert!(e.starts_with(code), "{sql}: {e}");
    }
    ok(&mut s, "GRANT SELECT ON ALL TABLES IN SCHEMA ma, mb TO am1");
    assert_eq!(
        rows(
            &mut s,
            &format!("{RELS}WHERE nspname = 'mb' AND relname = 't2'")
        ),
        mine("mb.t2={ME=arwdDxtm/ME,am1=r/ME}")
    );
    // a role that owns only some of the schema's tables is refused on the rest
    for sql in [
        "CREATE ROLE am2",
        "CREATE SCHEMA mc",
        "CREATE TABLE mc.mine (a int)",
        "ALTER TABLE mc.mine OWNER TO am2",
        "GRANT USAGE ON SCHEMA mc TO am2",
        "SET ROLE am2",
        "GRANT SELECT ON ALL TABLES IN SCHEMA mc TO am1",
        "RESET ROLE",
        "CREATE TABLE mc.theirs (a int)",
        "SET ROLE am2",
    ] {
        ok(&mut s, sql);
    }
    let e = err(&mut s, "GRANT SELECT ON ALL TABLES IN SCHEMA mc TO am1");
    assert!(
        e.starts_with("42501") && e.ends_with("permission denied for table theirs"),
        "{e}"
    );
    ok(&mut s, "RESET ROLE");
    assert_eq!(
        rows(
            &mut s,
            "SELECT relname || '=' || coalesce(relacl::text, 'NULL') FROM pg_class \
             WHERE relname IN ('mine', 'theirs') ORDER BY 1"
        ),
        "mine={am2=arwdDxtm/am2,am1=r/am2}\ntheirs=NULL"
    );
    ok(&mut s, "REVOKE SELECT ON ALL TABLES IN SCHEMA ma FROM am1");
    assert_eq!(
        rows(
            &mut s,
            "SELECT relname || '=' || coalesce(relacl::text, 'NULL') FROM pg_class \
             WHERE relname IN ('t1', 'v1', 'mv') ORDER BY 1"
        ),
        mine("mv={ME=arwdDxtm/ME}\nt1={ME=arwdDxtm/ME}\nv1={ME=arwdDxtm/ME}")
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
