//! 9.2.0 — a superuser may rename a built-in function, move it to another
//! schema or give it to another role, as on PostgreSQL 18.6: it then
//! answers to its new name and place, its old name no longer reaches it,
//! and pg_proc shows the change; back as it shipped, it is the built-in
//! again. Anyone else is refused as no owner of it. SPG said the function
//! did not exist. `CREATE FUNCTION … LANGUAGE internal` is a superuser's,
//! its body naming a built-in.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn a_superuser_renames_moves_and_gives_away_a_builtin() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "ALTER FUNCTION lower(text) RENAME TO lower2",
        "CREATE ROLE fo",
        "ALTER FUNCTION upper(text) OWNER TO fo",
        "CREATE SCHEMA s",
        "ALTER FUNCTION initcap(text) SET SCHEMA s",
        "CREATE FUNCTION myup(text) RETURNS text LANGUAGE internal STRICT AS 'upper'",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(one(s, "SELECT lower2('AbC')"), "abc");
        assert_eq!(
            refused(s, "SELECT lower('AbC')").1,
            "function lower(unknown) is not unique"
        );
        assert_eq!(
            refused(s, "SELECT initcap('ab')").1,
            "function initcap(unknown) does not exist"
        );
        assert_eq!(one(s, "SELECT s.initcap('ab')"), "Ab");
        assert_eq!(one(s, "SELECT myup('ab')"), "AB");
        for (oid, want) in [
            (870, "lower2:pg_catalog:12"),
            (871, "upper:pg_catalog:12"),
            (872, "initcap:s:12"),
        ] {
            let sql = format!(
                "SELECT proname || ':' || pronamespace::regnamespace || ':' || prolang \
                 FROM pg_proc WHERE oid = {oid}"
            );
            assert_eq!(one(s, &sql), want, "{sql}");
        }
        assert_eq!(
            one(s, "SELECT proowner::regrole FROM pg_proc WHERE oid = 871"),
            "fo"
        );
    });
    // as it shipped again, it is the built-in
    for sql in [
        "ALTER FUNCTION lower2(text) RENAME TO lower",
        "ALTER FUNCTION s.initcap(text) SET SCHEMA pg_catalog",
        "ALTER FUNCTION upper(text) OWNER TO CURRENT_USER",
    ] {
        ok(&mut s_of(&dir), sql);
    }
    let mut s = s_of(&dir);
    assert_eq!(
        one(&mut s, "SELECT lower('AbC'), initcap('ab'), upper('ab')"),
        "abc|Ab|AB"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FROM pg_proc WHERE oid IN (870, 871, 872) \
             AND pronamespace = 'pg_catalog'::regnamespace"
        ),
        "3"
    );
    // anyone else is refused
    ok(&mut s, "CREATE ROLE nf");
    ok(&mut s, "GRANT CREATE ON SCHEMA public TO nf");
    ok(&mut s, "SET ROLE nf");
    assert_eq!(
        err_detail(&mut s, "ALTER FUNCTION lower(text) RENAME TO lower3").0,
        "42501 must be owner of function lower"
    );
    assert_eq!(
        err_detail(
            &mut s,
            "CREATE FUNCTION myup2(text) RETURNS text LANGUAGE internal AS 'upper'"
        )
        .0,
        "42501 permission denied for language internal"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

fn s_of(dir: &std::path::Path) -> std::net::TcpStream {
    crate::e2e_drop_column_920::reconnect(dir)
}
