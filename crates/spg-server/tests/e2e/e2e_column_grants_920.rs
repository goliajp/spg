//! 9.2.0 — a table's privileges reach its columns. A REVOKE on the table
//! takes the same privileges from each column, so a role granted
//! `SELECT (a)` lost nothing to `REVOKE SELECT ON t` and still read the
//! column. A role that is not the owner passes on, column by column, what
//! it may on the table or on that column, where SPG refused any column
//! GRANT or REVOKE but the owner's; PostgreSQL 18.6 warns per column,
//! system columns first, where the role could pass on none or not all.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_copy_903::{ok, rows, run};
use crate::e2e_drop_column_920::{err, start};
use crate::e2e_table_locks_920::unique_dir;

const SYSTEM: [&str; 6] = ["tableoid", "cmax", "xmax", "cmin", "xmin", "ctid"];

fn per_column(verdict: &str, columns: &[&str]) -> Vec<String> {
    let mut out = vec![format!("{verdict} for \"nw\"")];
    out.extend(
        SYSTEM
            .iter()
            .chain(columns)
            .map(|c| format!("{verdict} for column \"{c}\" of relation \"nw\"")),
    );
    out
}

#[test]
fn a_table_revoke_reaches_its_columns() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let attacl = "SELECT string_agg(attname || '=' || coalesce(attacl::text, ''), ' ' \
                  ORDER BY attnum) FROM pg_attribute WHERE attrelid = 'nw'::regclass AND attnum > 0";
    for sql in [
        "CREATE ROLE ru1",
        "CREATE ROLE ru2",
        "CREATE ROLE ru3",
        "CREATE TABLE nw (a int, b text)",
        "GRANT SELECT (a), UPDATE (b) ON nw TO ru2",
        "REVOKE SELECT ON nw FROM ru2",
    ] {
        ok(&mut s, sql);
    }
    // the grantor recorded for the owner, the session's role here
    let boot = rows(&mut s, "SELECT current_user");
    let boot = boot.trim_end();
    assert_eq!(rows(&mut s, attacl), format!("a= b={{ru2=w/{boot}}}\n"));
    ok(&mut s, "SET ROLE ru2");
    let e = err(&mut s, "SELECT a FROM nw");
    assert!(e.contains("permission denied for table nw"), "{e}");
    for sql in [
        "RESET ROLE",
        "GRANT SELECT (a) ON nw TO ru2 WITH GRANT OPTION",
        "REVOKE GRANT OPTION FOR SELECT ON nw FROM ru2",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        rows(&mut s, attacl),
        format!("a={{ru2=r/{boot}}} b={{ru2=w/{boot}}}\n")
    );
    ok(&mut s, "REVOKE ALL ON nw FROM ru2");
    assert_eq!(rows(&mut s, attacl), "a= b=\n");
    // a role with no privilege on the column may not touch it
    ok(&mut s, "SET ROLE ru3");
    for (sql, denied) in [
        (
            "GRANT SELECT (a) ON nw TO ru2",
            "permission denied for column \"a\" of relation \"nw\"",
        ),
        (
            "REVOKE SELECT (a) ON nw FROM ru2",
            "permission denied for column \"a\" of relation \"nw\"",
        ),
        (
            "REVOKE SELECT ON nw FROM ru2",
            "permission denied for table nw",
        ),
    ] {
        let e = err(&mut s, sql);
        assert!(e.contains(denied), "{sql}: {e}");
    }
    // SELECT without its grant option: nothing to pass on, warned per column
    for sql in ["RESET ROLE", "GRANT SELECT ON nw TO ru1", "SET ROLE ru1"] {
        ok(&mut s, sql);
    }
    let none = per_column("no privileges could be revoked", &["a", "b"]);
    for sql in ["REVOKE SELECT ON nw FROM ru2", "REVOKE ALL ON nw FROM ru2"] {
        assert_eq!(run(&mut s, sql, "").notices, none, "{sql}");
    }
    let column_a = |v: &str| vec![format!("{v} for column \"a\" of relation \"nw\"")];
    for (sql, notices) in [
        (
            "REVOKE SELECT (a) ON nw FROM ru2",
            column_a("no privileges could be revoked"),
        ),
        (
            "GRANT SELECT ON nw TO ru2",
            vec![String::from("no privileges were granted for \"nw\"")],
        ),
        (
            "GRANT SELECT (a) ON nw TO ru2",
            column_a("no privileges were granted"),
        ),
    ] {
        assert_eq!(run(&mut s, sql, "").notices, notices, "{sql}");
    }
    // a grant option on the table, or on one column, passes that on
    for sql in [
        "RESET ROLE",
        "REVOKE SELECT ON nw FROM ru1",
        "GRANT SELECT ON nw TO ru1 WITH GRANT OPTION",
        "GRANT INSERT (b) ON nw TO ru1 WITH GRANT OPTION",
        "SET ROLE ru1",
        "GRANT SELECT (a) ON nw TO ru2",
        "GRANT INSERT (b) ON nw TO ru2",
    ] {
        ok(&mut s, sql);
    }
    for (sql, notices) in [
        (
            "GRANT UPDATE (a) ON nw TO ru2",
            column_a("no privileges were granted"),
        ),
        (
            "GRANT INSERT (a) ON nw TO ru2",
            column_a("no privileges were granted"),
        ),
        ("REVOKE SELECT (a) ON nw FROM ru2", vec![]),
        (
            "REVOKE UPDATE (b) ON nw FROM ru2",
            vec![String::from(
                "no privileges could be revoked for column \"b\" of relation \"nw\"",
            )],
        ),
        (
            "REVOKE INSERT ON nw FROM ru2",
            per_column("no privileges could be revoked", &["a"]),
        ),
        (
            "REVOKE SELECT, UPDATE ON nw FROM ru2",
            per_column("not all privileges could be revoked", &["a", "b"]),
        ),
    ] {
        assert_eq!(run(&mut s, sql, "").notices, notices, "{sql}");
    }
    // ALL warns only where the role could pass on none of them
    assert_eq!(
        run(&mut s, "REVOKE ALL ON nw FROM ru2", "").notices,
        Vec::<String>::new()
    );
    ok(&mut s, "RESET ROLE");
    assert_eq!(rows(&mut s, attacl), format!("a= b={{ru1=a*/{boot}}}\n"));
    child.kill().unwrap();
    child.wait().unwrap();
}
