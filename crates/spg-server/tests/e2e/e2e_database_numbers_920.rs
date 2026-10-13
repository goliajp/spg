//! 9.2.0 — `pg_database` as PostgreSQL 18.6 has it. The three databases a
//! cluster is made with are listed (template1 1, template0 4, postgres 5),
//! a database `CREATE DATABASE` made keeps one number whatever is made,
//! dropped or renamed around it and across restarts, where SPG numbered
//! them by their place in the list; and each keeps its own privileges,
//! where one list stood for every database. Expected values are
//! PostgreSQL 18.6's.

use std::net::TcpStream;

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::{across_restarts, err, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

fn number(s: &mut TcpStream, db: &str) -> String {
    rows(
        s,
        &format!("SELECT oid FROM pg_database WHERE datname = '{db}'"),
    )
}

#[test]
fn a_database_keeps_its_number_and_its_privileges() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    assert_eq!(
        rows(
            &mut s,
            "SELECT oid, datname, datistemplate, datallowconn FROM pg_database \
             WHERE oid < 16384 ORDER BY oid"
        ),
        "1|template1|t|t\n4|template0|t|f\n5|postgres|f|t\n"
    );
    assert_eq!(
        rows(
            &mut s,
            "SELECT shobj_description(1, 'pg_database'), shobj_description(4, 'pg_database')"
        ),
        "default template for new databases|unmodifiable empty database\n"
    );
    for sql in ["CREATE DATABASE d1", "CREATE DATABASE d2", "CREATE ROLE dr"] {
        ok(&mut s, sql);
    }
    let d2 = number(&mut s, "d2");
    for sql in [
        "DROP DATABASE d1",
        "ALTER DATABASE d2 RENAME TO d3",
        "CREATE DATABASE d4",
        "REVOKE CONNECT ON DATABASE d4 FROM PUBLIC",
        "GRANT CREATE ON DATABASE d3 TO dr",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(number(&mut s, "d3"), d2);
    let boot = rows(&mut s, "SELECT current_user");
    let boot = boot.trim_end().to_string();
    let msgs = query(&mut s, "DROP ROLE dr");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("DROP ROLE dr");
    assert_eq!(
        field(&e.body, b'D').as_deref(),
        Some("privileges for database d3")
    );
    let e = err(
        &mut s,
        "SELECT has_database_privilege('dr', 'nosuchdb', 'CONNECT')",
    );
    assert!(e.contains("database \"nosuchdb\" does not exist"), "{e}");
    let child = across_restarts(&dir, child, |s| {
        assert_eq!(number(s, "d3"), d2);
        assert_eq!(
            rows(
                s,
                "SELECT has_database_privilege('dr', 'd3', 'CREATE'), \
                 has_database_privilege('dr', 'd4', 'CREATE'), \
                 has_database_privilege('dr', 'd4', 'CONNECT'), \
                 has_database_privilege('dr', current_database(), 'CREATE')"
            ),
            "t|f|f|f\n"
        );
        assert_eq!(
            rows(
                s,
                "SELECT string_agg(datname || '=' || coalesce(datacl::text, ''), ' ' ORDER BY datname) \
                 FROM pg_database WHERE datname IN ('d3', 'd4')"
            ),
            format!(
                "d3={{=Tc/{boot},{boot}=CTc/{boot},dr=C/{boot}}} d4={{=T/{boot},{boot}=CTc/{boot}}}\n"
            )
        );
    });
    // the owner the list names follows the database's
    let (mut child, mut s) = (child, crate::e2e_drop_column_920::reconnect(&dir));
    ok(&mut s, "ALTER DATABASE d4 OWNER TO dr");
    assert_eq!(
        rows(
            &mut s,
            "SELECT datacl FROM pg_database WHERE datname = 'd4'"
        ),
        "{=T/dr,dr=CTc/dr}\n"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
