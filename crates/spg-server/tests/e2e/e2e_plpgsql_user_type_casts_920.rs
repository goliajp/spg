//! 9.2.0 — a PL/pgSQL expression may cast to a user type, as on
//! PostgreSQL 18.6: a composite, an enum or a domain, whose checks apply.
//! The body's expressions are evaluated without the catalog, so SPG
//! answered `type "pr" does not exist` for every one of them.

use crate::e2e_copy_903::{ok, rows, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_body_casts_to_a_user_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE pr AS (k int, v text)",
        "CREATE TYPE mood AS ENUM ('sad', 'ok')",
        "CREATE DOMAIN posint AS int CHECK (VALUE > 0)",
        "CREATE FUNCTION fm() RETURNS text LANGUAGE plpgsql \
         AS $$ DECLARE x int := 1; BEGIN RETURN ('ok'::mood)::text; END $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "DO $$ BEGIN RAISE NOTICE '%', ROW(1,'x')::pr; END $$",
            "(1,x)",
        ),
        ("DO $$ BEGIN RAISE NOTICE '%', 'ok'::mood; END $$", "ok"),
        (
            "DO $$ DECLARE r pr; BEGIN FOREACH r IN ARRAY ARRAY[ROW(3,'z')::pr] LOOP \
             RAISE NOTICE '% %', r.k, r; END LOOP; END $$",
            "3 (3,z)",
        ),
    ] {
        let r = run(&mut s, sql, "");
        assert!(r.error.is_none(), "{sql}: {:?}", r.error);
        assert_eq!(r.notices, [want], "{sql}");
    }
    assert_eq!(rows(&mut s, "SELECT fm()"), "ok\n");
    let sql = "DO $$ BEGIN RAISE NOTICE '%', (-1)::posint; END $$";
    let msgs = query(&mut s, sql);
    let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
    assert_eq!(field(&e.body, b'C').as_deref(), Some("23514"));
    assert_eq!(
        field(&e.body, b'M').as_deref(),
        Some("value for domain posint violates check constraint \"posint_check\"")
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
