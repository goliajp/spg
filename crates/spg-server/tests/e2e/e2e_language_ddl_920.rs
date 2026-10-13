//! 9.2.0 — `CREATE [OR REPLACE] [TRUSTED] [PROCEDURAL] LANGUAGE <l>`
//! without a HANDLER is `CREATE EXTENSION [IF NOT EXISTS] <l>`, as on
//! PostgreSQL 18.6, so the `CREATE OR REPLACE PROCEDURAL LANGUAGE plpgsql`
//! older dumps open with restores; SPG refused it as a syntax error. A
//! language takes a comment, ALTER and DROP name one that exists, and the
//! shipped ones cannot be dropped, with PG's codes.

use crate::e2e_copy_903::{ok, rows, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_language_statement_answers_as_pg_does() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let skipping = "extension \"plpgsql\" already exists, skipping";
    for sql in [
        "CREATE OR REPLACE PROCEDURAL LANGUAGE plpgsql",
        "CREATE OR REPLACE TRUSTED PROCEDURAL LANGUAGE plpgsql",
        "CREATE OR REPLACE LANGUAGE plpgsql",
    ] {
        let r = run(&mut s, sql, "");
        assert_eq!(r.error, None, "{sql}");
        assert_eq!(r.notices, [skipping], "{sql}");
        assert_eq!(r.tag.as_deref(), Some("CREATE EXTENSION"), "{sql}");
    }
    // a quoted name is that name, not plpgsql
    let r = run(&mut s, "CREATE LANGUAGE \"PlPgSql\"", "");
    assert!(!r.error.unwrap_or_default().starts_with("42710"));
    ok(&mut s, "COMMENT ON LANGUAGE plpgsql IS 'pl'");
    let described = "SELECT obj_description(oid, 'pg_language') FROM pg_language \
                     WHERE lanname = 'plpgsql'";
    assert_eq!(rows(&mut s, described), "pl\n");
    let r = run(&mut s, "ALTER LANGUAGE plpgsql OWNER TO CURRENT_USER", "");
    assert_eq!(r.tag.as_deref(), Some("ALTER LANGUAGE"));
    let r = run(&mut s, "DROP LANGUAGE IF EXISTS nosuch", "");
    assert_eq!(r.notices, ["language \"nosuch\" does not exist, skipping"]);
    assert_eq!(r.tag.as_deref(), Some("DROP LANGUAGE"));
    let required =
        |l: &str| format!("cannot drop language {l} because it is required by the database system");
    for (sql, code, message, hint) in [
        (
            "CREATE PROCEDURAL LANGUAGE plpgsql",
            "42710",
            String::from("extension \"plpgsql\" already exists"),
            None,
        ),
        (
            "ALTER LANGUAGE nosuch OWNER TO CURRENT_USER",
            "42704",
            String::from("language \"nosuch\" does not exist"),
            None,
        ),
        (
            "DROP PROCEDURAL LANGUAGE nosuch",
            "42704",
            String::from("language \"nosuch\" does not exist"),
            None,
        ),
        (
            "DROP LANGUAGE plpgsql",
            "2BP01",
            String::from("cannot drop language plpgsql because extension plpgsql requires it"),
            Some("You can drop extension plpgsql instead."),
        ),
        (
            "DROP LANGUAGE internal",
            "2BP01",
            required("internal"),
            None,
        ),
        ("DROP LANGUAGE c", "2BP01", required("c"), None),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        assert_eq!(field(&e.body, b'M'), Some(message), "{sql}");
        assert_eq!(field(&e.body, b'H').as_deref(), hint, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
