//! 9.2.0 — what a PL/pgSQL handler knows of the objects an error concerns,
//! as on PostgreSQL 18.6: GET STACKED DIAGNOSTICS reads SCHEMA_NAME,
//! TABLE_NAME, COLUMN_NAME, CONSTRAINT_NAME and PG_DATATYPE_NAME, the same
//! fields the wire sends, and GET DIAGNOSTICS reads PG_ROUTINE_OID. SPG
//! refused each item as not supported, and sent no table for a check
//! violation.

use crate::e2e_copy_903::{ok, rows, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

const HANDLER: &str = "EXCEPTION WHEN others THEN GET STACKED DIAGNOSTICS \
     s = SCHEMA_NAME, t = TABLE_NAME, col = COLUMN_NAME, cn = CONSTRAINT_NAME, dt = PG_DATATYPE_NAME; \
     RAISE NOTICE '[%] [%] [%] [%] [%]', s, t, col, cn, dt; END $$";

#[test]
fn a_handler_reads_what_the_error_concerns() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE p (id int PRIMARY KEY, v int NOT NULL CHECK (v > 0))",
        "CREATE TABLE c (pid int REFERENCES p(id))",
        "INSERT INTO p VALUES (1, 1)",
        "CREATE DOMAIN posint AS int CHECK (VALUE > 0)",
        "CREATE FUNCTION fo() RETURNS boolean LANGUAGE plpgsql AS \
         $$ DECLARE o oid; BEGIN GET DIAGNOSTICS o = PG_ROUTINE_OID; RETURN o = 'fo'::regproc::oid; END $$",
    ] {
        ok(&mut s, sql);
    }
    for (body, want) in [
        (
            "INSERT INTO p VALUES (1, 1);",
            "[public] [p] [] [p_pkey] []",
        ),
        ("INSERT INTO p VALUES (2, NULL);", "[public] [p] [v] [] []"),
        (
            "INSERT INTO p VALUES (3, -1);",
            "[public] [p] [] [p_v_check] []",
        ),
        (
            "INSERT INTO c VALUES (9);",
            "[public] [c] [] [c_pid_fkey] []",
        ),
        ("PERFORM 1/0;", "[] [] [] [] []"),
        (
            "PERFORM (-1)::posint;",
            "[public] [] [] [posint_check] [posint]",
        ),
    ] {
        let sql = format!(
            "DO $$ DECLARE s text; t text; col text; cn text; dt text; BEGIN {body} {HANDLER}"
        );
        let r = run(&mut s, &sql, "");
        assert!(r.error.is_none(), "{sql}: {:?}", r.error);
        assert_eq!(r.notices, [want], "{sql}");
    }
    assert_eq!(rows(&mut s, "SELECT fo()"), "t\n");
    let r = run(
        &mut s,
        "DO $$ DECLARE o oid; BEGIN GET DIAGNOSTICS o = PG_ROUTINE_OID; RAISE NOTICE '%', o; END $$",
        "",
    );
    assert_eq!(r.notices, ["0"]);
    let msgs = query(&mut s, "INSERT INTO p VALUES (3, -1)");
    let e = msgs.iter().find(|m| m.ty == b'E').unwrap();
    assert_eq!(field(&e.body, b's').as_deref(), Some("public"));
    assert_eq!(field(&e.body, b't').as_deref(), Some("p"));
    assert_eq!(field(&e.body, b'n').as_deref(), Some("p_v_check"));
    child.kill().unwrap();
    child.wait().unwrap();
}
